//! Self-hosted update notice for `mailx-server`.
//!
//! The server process checks the same release manifest as the desktop host,
//! compares it with its own crate version, and exposes a notify-only snapshot
//! (`canInstall: false`) over RPC. It never downloads or installs anything.
//! Only the two fixed release hosts (and their release-asset redirect targets)
//! are contacted; account credentials and account proxies are never used.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bytes::Bytes;
use chrono::DateTime;
use http::{Method, Request, Uri, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_rustls::HttpsConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::ClientConfig;
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::sync::watch;

use mailx_core::UpdateSource;
use mailx_core::updater::{
    CHECK_ATTEMPT_TIMEOUT, CHECK_TIMEOUT, FailureStage, Manifest, ReleaseDetails, Snapshot,
    UpdateState, cap_notes, check_endpoints, is_newer, parse_manifest,
};

/// Wait a little after startup so the process is serving before any outbound check.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(5);
/// Background cadence while the server runs. Failed checks stay silent until then.
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// The manifest is a few kilobytes; anything larger is not a release manifest.
const MAX_MANIFEST_BYTES: usize = 256 * 1024;
const MAX_REDIRECTS: usize = 5;
const USER_AGENT: &str = concat!("mailx-server/", env!("CARGO_PKG_VERSION"));

/// Release hosts the check may contact, including the release-asset CDN targets
/// GitHub and CNB redirect to. Nothing else is ever requested.
const ALLOWED_RELEASE_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
    "cnb.cool",
    "asset.cnb.cool",
];

type HttpClient = Client<HttpsConnector<UpdaterConnector>, Full<Bytes>>;

/// Resolves through the hosted outbound policy (public addresses only) and
/// never through an account route or proxy.
#[derive(Clone)]
struct UpdaterConnector;

impl tower::Service<Uri> for UpdaterConnector {
    type Response = TokioIo<tokio::net::TcpStream>;
    type Error = std::io::Error;
    type Future = Pin<Box<dyn Future<Output = std::io::Result<Self::Response>> + Send>>;

    fn poll_ready(
        &mut self,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn call(&mut self, uri: Uri) -> Self::Future {
        Box::pin(async move {
            let host = uri.host().ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "update URL is missing a host",
                )
            })?;
            let port = uri.port_u16().unwrap_or(443);
            mailx_core::connect_outbound_tcp(host, port)
                .await
                .map(TokioIo::new)
        })
    }
}

/// Fetches one release manifest. Injected so tests never touch the network.
pub type ManifestFetch =
    dyn Fn(&'static str) -> Pin<Box<dyn Future<Output = Option<Manifest>> + Send>> + Send + Sync;

struct Inner {
    state: Option<UpdateState>,
    /// The check in progress, if any, keyed by its generation. Joining callers
    /// await the same result; `None` inside the channel means still running.
    in_flight: Option<(u64, watch::Receiver<Option<UpdateState>>)>,
    generation: u64,
    /// Whether a manual caller is waiting on the in-flight check, so its
    /// failure is reported instead of staying silent.
    manual_requested: bool,
    /// State before the in-flight check started, restored on a silent failure.
    previous: Option<UpdateState>,
    source: UpdateSource,
}

impl Inner {
    fn state(&self) -> UpdateState {
        self.state.clone().unwrap_or(UpdateState::Idle)
    }
}

/// Process-wide update notice state. One instance lives in `AppState`; every
/// signed-in user reads the same snapshot.
pub struct Updater {
    enabled: bool,
    current_version: String,
    fetch: Arc<ManifestFetch>,
    inner: Mutex<Inner>,
}

impl Updater {
    pub fn new(enabled: bool) -> Arc<Self> {
        Self::with_fetcher(
            enabled,
            env!("CARGO_PKG_VERSION"),
            real_fetcher(),
            UpdateSource::Github,
        )
    }

    /// Builds an updater with an injected manifest source (tests) and source order.
    pub fn with_fetcher(
        enabled: bool,
        current_version: impl Into<String>,
        fetch: Arc<ManifestFetch>,
        source: UpdateSource,
    ) -> Arc<Self> {
        Arc::new(Self {
            enabled,
            current_version: current_version.into(),
            fetch,
            inner: Mutex::new(Inner {
                state: None,
                in_flight: None,
                generation: 0,
                manual_requested: false,
                previous: None,
                source,
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot_for(self.lock().state())
    }

    pub fn current_state(&self) -> UpdateState {
        self.lock().state()
    }

    /// What the frontend reads: this edition only announces, never installs.
    fn snapshot_for(&self, state: UpdateState) -> Snapshot {
        Snapshot {
            can_install: false,
            install_on_quit: false,
            installed_update_version: None,
            installed_update: None,
            state,
        }
    }

    /// Starts a check immediately and returns the finished snapshot. A check
    /// already in progress is reused; `manual` failures are reported while
    /// background failures stay quiet.
    pub async fn check(self: &Arc<Self>, manual: bool) -> Snapshot {
        self.snapshot_for(self.check_state(manual).await)
    }

    async fn check_state(self: &Arc<Self>, manual: bool) -> UpdateState {
        if !self.enabled {
            return self.current_state();
        }
        let (generation, rx) = {
            let mut inner = self.lock();
            if let Some((generation, rx)) = inner.in_flight.clone() {
                inner.manual_requested |= manual;
                (generation, rx)
            } else {
                let (tx, rx) = watch::channel(None);
                let previous = match inner.state() {
                    UpdateState::Checking => UpdateState::Idle,
                    state => state,
                };
                // A recheck keeps an already-announced release visible instead
                // of blinking the title-bar icon off while it runs.
                let show_checking = matches!(
                    previous,
                    UpdateState::Idle
                        | UpdateState::Failed {
                            stage: FailureStage::Check,
                            ..
                        }
                );
                inner.generation = inner.generation.wrapping_add(1);
                let generation = inner.generation;
                inner.in_flight = Some((generation, rx.clone()));
                inner.manual_requested = manual;
                inner.previous = Some(previous);
                if show_checking {
                    inner.state = Some(UpdateState::Checking);
                }
                let this = Arc::clone(self);
                tokio::spawn(async move {
                    this.finish_check(tx, generation).await;
                });
                (generation, rx)
            }
        };
        self.wait_for_result(generation, rx).await
    }

    async fn wait_for_result(
        &self,
        generation: u64,
        mut rx: watch::Receiver<Option<UpdateState>>,
    ) -> UpdateState {
        loop {
            if let Some(state) = rx.borrow_and_update().clone() {
                return state;
            }
            if rx.changed().await.is_err() {
                // The check task ended without a result (e.g. cancelled).
                let mut inner = self.lock();
                if inner
                    .in_flight
                    .as_ref()
                    .is_some_and(|(current, _)| *current == generation)
                {
                    inner.in_flight = None;
                    inner.manual_requested = false;
                    if matches!(inner.state(), UpdateState::Checking) {
                        let previous = inner.previous.clone().unwrap_or(UpdateState::Idle);
                        inner.state = Some(previous);
                    }
                    inner.previous = None;
                }
                return inner.state();
            }
        }
    }

    async fn finish_check(
        self: Arc<Self>,
        tx: watch::Sender<Option<UpdateState>>,
        generation: u64,
    ) {
        let manifest = self.run_check().await;
        let reply = {
            let mut inner = self.lock();
            if inner.generation != generation {
                return;
            }
            let manual = inner.manual_requested;
            inner.manual_requested = false;
            inner.in_flight = None;
            let previous = inner.previous.take();
            let (stored, reply) = match manifest {
                Some(manifest) if is_newer(&self.current_version, &manifest.version) => {
                    let state = UpdateState::Available {
                        version: manifest.version,
                        details: ReleaseDetails {
                            current: self.current_version.clone(),
                            notes: cap_notes(manifest.notes),
                            date: manifest.pub_date.as_deref().and_then(parse_pub_date),
                        },
                    };
                    (state.clone(), state)
                }
                Some(_) => (UpdateState::Idle, UpdateState::Idle),
                None => {
                    // A failed manual check is reported to its caller, but it
                    // never discards an already-announced release for everyone.
                    let stored = match previous {
                        Some(previous @ UpdateState::Available { .. }) => previous,
                        _ => UpdateState::Idle,
                    };
                    let reply = if manual {
                        UpdateState::Failed {
                            stage: FailureStage::Check,
                            version: None,
                            details: None,
                        }
                    } else {
                        stored.clone()
                    };
                    (stored, reply)
                }
            };
            inner.previous = None;
            inner.state = Some(stored);
            reply
        };
        let _ = tx.send(Some(reply));
    }

    /// Tries the primary source, then the mirror, within one total budget.
    async fn run_check(&self) -> Option<Manifest> {
        let source = self.lock().source;
        tokio::time::timeout(CHECK_TIMEOUT, async {
            for endpoint in check_endpoints(source) {
                let attempt =
                    tokio::time::timeout(CHECK_ATTEMPT_TIMEOUT, (self.fetch)(endpoint)).await;
                if let Ok(Some(manifest)) = attempt {
                    return Some(manifest);
                }
            }
            None
        })
        .await
        .ok()
        .flatten()
    }

    /// Runs the background schedule: one check shortly after startup, then
    /// hourly. Disabled checks do not spawn a task at all.
    pub fn spawn_scheduler(
        self: &Arc<Self>,
        mut shutdown: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        let this = Arc::clone(self);
        tokio::spawn(async move {
            if !this.enabled {
                return;
            }
            let mut delay = FIRST_CHECK_DELAY;
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {}
                    _ = shutdown.changed() => break,
                }
                if *shutdown.borrow() {
                    break;
                }
                this.check(false).await;
                delay = CHECK_INTERVAL;
            }
        })
    }
}

fn parse_pub_date(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw.trim())
        .ok()
        .map(|date| date.timestamp())
}

fn host_allowed(host: &str) -> bool {
    ALLOWED_RELEASE_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

fn allowed_manifest_url(url: &url::Url) -> bool {
    url.scheme() == "https" && url.host_str().is_some_and(host_allowed)
}

fn next_manifest_url(current: &url::Url, location: &str) -> Option<url::Url> {
    let next = current.join(location).ok()?;
    allowed_manifest_url(&next).then_some(next)
}

fn build_http_client() -> Option<HttpClient> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let tls_config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .ok()?
        .with_platform_verifier()
        .ok()?
        .with_no_client_auth();
    let connector = hyper_rustls::HttpsConnectorBuilder::new()
        .with_tls_config(tls_config)
        .https_only()
        .enable_http1()
        .wrap_connector(UpdaterConnector);
    Some(Client::builder(TokioExecutor::new()).build(connector))
}

fn real_fetcher() -> Arc<ManifestFetch> {
    let Some(http) = build_http_client() else {
        return Arc::new(|_| Box::pin(async { None }));
    };
    Arc::new(move |endpoint| {
        let http = http.clone();
        Box::pin(async move { fetch_manifest(&http, endpoint).await })
    })
}

async fn fetch_manifest(http: &HttpClient, endpoint: &'static str) -> Option<Manifest> {
    let mut url = url::Url::parse(endpoint).ok()?;
    for _ in 0..=MAX_REDIRECTS {
        if !allowed_manifest_url(&url) {
            return None;
        }
        let uri: Uri = url.as_str().parse().ok()?;
        let request = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .header(header::USER_AGENT, USER_AGENT)
            .header(header::ACCEPT, "application/json")
            .body(Full::new(Bytes::new()))
            .ok()?;
        let response = http.request(request).await.ok()?;
        if response.status().is_redirection() {
            let location = response.headers().get(header::LOCATION)?.to_str().ok()?;
            url = next_manifest_url(&url, location)?;
            continue;
        }
        if !response.status().is_success() {
            return None;
        }
        let body = Limited::new(response.into_body(), MAX_MANIFEST_BYTES)
            .collect()
            .await
            .ok()?
            .to_bytes();
        let text = std::str::from_utf8(&body).ok()?;
        return parse_manifest(text);
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

    use super::*;

    fn manifest(version: &str, notes: Option<&str>, pub_date: Option<&str>) -> Manifest {
        Manifest {
            version: version.to_owned(),
            notes: notes.map(str::to_owned),
            pub_date: pub_date.map(str::to_owned),
        }
    }

    fn available_json(version: &str) -> serde_json::Value {
        serde_json::json!({
            "canInstall": false,
            "installOnQuit": false,
            "phase": "available",
            "version": version,
            "current": "0.9.7",
            "notes": "- Faster sync",
            "date": 1767254400i64,
        })
    }

    #[test]
    fn snapshots_match_the_frontend_wire_shape() {
        let snapshot = Snapshot {
            can_install: false,
            install_on_quit: false,
            installed_update_version: None,
            installed_update: None,
            state: UpdateState::Available {
                version: "0.10.0".into(),
                details: ReleaseDetails {
                    current: "0.9.7".into(),
                    notes: Some("- Faster sync".into()),
                    date: Some(1767254400),
                },
            },
        };
        let json = serde_json::to_value(snapshot).unwrap();
        assert_eq!(json, available_json("0.10.0"));

        assert_eq!(
            serde_json::to_value(Snapshot {
                can_install: false,
                install_on_quit: false,
                installed_update_version: None,
                installed_update: None,
                state: UpdateState::Idle,
            })
            .unwrap(),
            serde_json::json!({"canInstall": false, "installOnQuit": false, "phase": "idle"})
        );
        assert_eq!(
            serde_json::to_value(Snapshot {
                can_install: false,
                install_on_quit: false,
                installed_update_version: None,
                installed_update: None,
                state: UpdateState::Checking,
            })
            .unwrap(),
            serde_json::json!({"canInstall": false, "installOnQuit": false, "phase": "checking"})
        );
        assert_eq!(
            serde_json::to_value(Snapshot {
                can_install: false,
                install_on_quit: false,
                installed_update_version: None,
                installed_update: None,
                state: UpdateState::Failed {
                    stage: FailureStage::Check,
                    version: None,
                    details: None,
                },
            })
            .unwrap(),
            serde_json::json!({
                "canInstall": false,
                "installOnQuit": false,
                "phase": "failed",
                "stage": "check",
                "version": null,
            })
        );
    }

    #[test]
    fn missing_notes_and_date_stay_null() {
        let json = serde_json::to_value(Snapshot {
            can_install: false,
            install_on_quit: false,
            installed_update_version: None,
            installed_update: None,
            state: UpdateState::Available {
                version: "0.10.0".into(),
                details: ReleaseDetails {
                    current: "0.9.7".into(),
                    notes: None,
                    date: None,
                },
            },
        })
        .unwrap();
        assert_eq!(json["notes"], serde_json::Value::Null);
        assert_eq!(json["date"], serde_json::Value::Null);
        assert!(json.get("details").is_none());
    }

    #[test]
    fn only_allowed_release_hosts_are_contacted() {
        for host in ALLOWED_RELEASE_HOSTS {
            assert!(host_allowed(host), "{host}");
            assert!(host_allowed(&host.to_ascii_uppercase()), "{host}");
        }
        for host in [
            "evil.example",
            "github.com.evil.example",
            "cnb.cool.evil.example",
        ] {
            assert!(!host_allowed(host), "{host}");
        }
    }

    #[test]
    fn publication_dates_parse_to_unix_seconds() {
        assert_eq!(parse_pub_date("2026-11-01T08:00:00Z"), Some(1793520000));
        assert_eq!(parse_pub_date(" 2026-11-01T08:00:00Z "), Some(1793520000));
        assert_eq!(parse_pub_date("soon"), None);
    }

    #[tokio::test]
    async fn a_newer_release_is_announced_with_notes_and_date() {
        let fetch: Arc<ManifestFetch> = Arc::new(|endpoint| {
            assert_eq!(endpoint, mailx_core::updater::GITHUB_MANIFEST_URL);
            Box::pin(async {
                Some(manifest(
                    "0.10.0",
                    Some("  - Faster sync  "),
                    Some("2026-01-01T00:00:00Z"),
                ))
            })
        });
        let updater = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        let snapshot = updater.check(false).await;
        assert_eq!(
            serde_json::to_value(&snapshot).unwrap(),
            serde_json::json!({
                "canInstall": false,
                "installOnQuit": false,
                "phase": "available",
                "version": "0.10.0",
                "current": "0.9.7",
                "notes": "- Faster sync",
                "date": 1767225600i64,
            })
        );
        assert_eq!(updater.snapshot(), snapshot);
    }

    #[tokio::test]
    async fn semver_comparison_ignores_equal_and_older_releases_and_handles_prereleases() {
        for (current, candidate, newer) in [
            ("0.9.7", "0.9.7", false),
            ("0.9.7", "0.9.6", false),
            ("0.9.7", "0.10.0", true),
            // A release outranks its own pre-release; an rc of a newer core is newer.
            ("0.10.0-rc.1", "0.10.0", true),
            ("0.9.7", "0.10.0-rc.1", true),
            ("0.10.0", "0.10.0-rc.1", false),
            ("0.9.7", "soon", false),
        ] {
            let fetch: Arc<ManifestFetch> =
                Arc::new(move |_| Box::pin(async move { Some(manifest(candidate, None, None)) }));
            let updater = Updater::with_fetcher(true, current, fetch, UpdateSource::Github);
            let state = updater.check(false).await.state;
            if newer {
                assert!(
                    matches!(state, UpdateState::Available { ref version, .. } if version == candidate),
                    "{current} -> {candidate}: {state:?}"
                );
            } else {
                assert_eq!(state, UpdateState::Idle, "{current} -> {candidate}");
            }
        }
    }

    #[tokio::test]
    async fn primary_failure_falls_back_to_the_mirror_and_stops_on_success() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let fetch: Arc<ManifestFetch> = {
            let seen = Arc::clone(&seen);
            Arc::new(move |endpoint| {
                let seen = Arc::clone(&seen);
                Box::pin(async move {
                    seen.lock().unwrap().push(endpoint);
                    if endpoint == mailx_core::updater::CNB_MANIFEST_URL {
                        Some(manifest("0.10.0", None, None))
                    } else {
                        None
                    }
                })
            })
        };
        let updater = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        let snapshot = updater.check(false).await;
        assert!(matches!(snapshot.state, UpdateState::Available { .. }));
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                mailx_core::updater::GITHUB_MANIFEST_URL,
                mailx_core::updater::CNB_MANIFEST_URL,
            ]
        );

        let seen = Arc::new(Mutex::new(Vec::new()));
        let fetch: Arc<ManifestFetch> = {
            let seen = Arc::clone(&seen);
            Arc::new(move |endpoint| {
                let seen = Arc::clone(&seen);
                Box::pin(async move {
                    seen.lock().unwrap().push(endpoint);
                    Some(manifest("0.10.0", None, None))
                })
            })
        };
        let updater = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        updater.check(false).await;
        assert_eq!(
            *seen.lock().unwrap(),
            vec![mailx_core::updater::GITHUB_MANIFEST_URL]
        );
    }

    #[tokio::test]
    async fn background_failures_stay_quiet_while_manual_failures_are_reported() {
        let failing: Arc<ManifestFetch> = Arc::new(|_| Box::pin(async { None }));
        let updater = Updater::with_fetcher(true, "0.9.7", failing, UpdateSource::Github);
        assert_eq!(updater.check(false).await.state, UpdateState::Idle);
        assert_eq!(
            updater.check(true).await.state,
            UpdateState::Failed {
                stage: FailureStage::Check,
                version: None,
                details: None,
            }
        );
    }

    #[tokio::test]
    async fn a_background_failure_keeps_a_previously_found_release() {
        // The first round finds a release; the next round fails silently and
        // the announced release stays visible until a later round resolves it.
        let round = Arc::new(AtomicUsize::new(0));
        let fetch: Arc<ManifestFetch> = {
            let round = Arc::clone(&round);
            Arc::new(move |_| {
                let call = round.fetch_add(1, AtomicOrdering::SeqCst);
                Box::pin(
                    async move { (call == 0).then(|| manifest("0.10.0", Some("- New"), None)) },
                )
            })
        };
        let updater = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        let first = updater.check(false).await;
        assert!(matches!(first.state, UpdateState::Available { .. }));
        assert_eq!(updater.check(false).await.state, first.state);
        assert_eq!(updater.snapshot().state, first.state);
        assert!(!updater.snapshot().can_install);
    }

    #[tokio::test]
    async fn disabled_checks_never_contact_the_manifest() {
        let calls = Arc::new(AtomicUsize::new(0));
        let fetch: Arc<ManifestFetch> = {
            let calls = Arc::clone(&calls);
            Arc::new(move |_| {
                calls.fetch_add(1, AtomicOrdering::SeqCst);
                Box::pin(async { Some(manifest("0.10.0", None, None)) })
            })
        };
        let updater = Updater::with_fetcher(false, "0.9.7", fetch, UpdateSource::Github);
        assert_eq!(updater.check(false).await.state, UpdateState::Idle);
        assert_eq!(updater.check(true).await.state, UpdateState::Idle);
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(updater.snapshot().state, UpdateState::Idle);
    }

    #[tokio::test]
    async fn a_check_in_progress_is_reused_instead_of_started_twice() {
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let fetch: Arc<ManifestFetch> = {
            let calls = Arc::clone(&calls);
            let gate = Arc::clone(&gate);
            Arc::new(move |_| {
                calls.fetch_add(1, AtomicOrdering::SeqCst);
                let gate = Arc::clone(&gate);
                Box::pin(async move {
                    gate.notified().await;
                    Some(manifest("0.10.0", None, None))
                })
            })
        };
        let updater = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        let first = {
            let updater = Arc::clone(&updater);
            tokio::spawn(async move { updater.check(false).await })
        };
        tokio::task::yield_now().await;
        let second = {
            let updater = Arc::clone(&updater);
            tokio::spawn(async move { updater.check(true).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        gate.notify_waiters();
        let (first, second) = (first.await.unwrap(), second.await.unwrap());
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(first, second);
        assert!(matches!(first.state, UpdateState::Available { .. }));
    }

    #[tokio::test]
    async fn background_rechecks_keep_an_available_release_visible() {
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let fetch: Arc<ManifestFetch> = {
            let calls = Arc::clone(&calls);
            let gate = Arc::clone(&gate);
            Arc::new(move |_| {
                let call = calls.fetch_add(1, AtomicOrdering::SeqCst);
                let gate = Arc::clone(&gate);
                Box::pin(async move {
                    if call > 0 {
                        gate.notified().await;
                    }
                    Some(manifest("0.10.0", None, None))
                })
            })
        };
        let updater = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        assert!(matches!(
            updater.check(false).await.state,
            UpdateState::Available { .. }
        ));
        let recheck = {
            let updater = Arc::clone(&updater);
            tokio::spawn(async move { updater.check(false).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(matches!(
            updater.snapshot().state,
            UpdateState::Available { .. }
        ));
        gate.notify_waiters();
        assert!(matches!(
            recheck.await.unwrap().state,
            UpdateState::Available { .. }
        ));
    }

    #[tokio::test]
    async fn a_manual_failure_keeps_the_shared_release_and_reports_the_failure() {
        let round = Arc::new(AtomicUsize::new(0));
        let fetch: Arc<ManifestFetch> = {
            let round = Arc::clone(&round);
            Arc::new(move |_| {
                let call = round.fetch_add(1, AtomicOrdering::SeqCst);
                Box::pin(
                    async move { (call == 0).then(|| manifest("0.10.0", Some("- New"), None)) },
                )
            })
        };
        let updater = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        assert!(matches!(
            updater.check(false).await.state,
            UpdateState::Available { .. }
        ));
        let manual = updater.check(true).await;
        assert_eq!(
            manual.state,
            UpdateState::Failed {
                stage: FailureStage::Check,
                version: None,
                details: None,
            }
        );
        // Other users still see the already-announced release.
        assert!(matches!(
            updater.snapshot().state,
            UpdateState::Available { .. }
        ));
    }

    #[tokio::test]
    async fn a_manual_check_joining_a_failing_background_check_reports_failure() {
        let calls = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(tokio::sync::Notify::new());
        let fetch: Arc<ManifestFetch> = {
            let calls = Arc::clone(&calls);
            let gate = Arc::clone(&gate);
            Arc::new(move |_| {
                let call = calls.fetch_add(1, AtomicOrdering::SeqCst);
                let gate = Arc::clone(&gate);
                Box::pin(async move {
                    if call == 0 {
                        gate.notified().await;
                    }
                    None
                })
            })
        };
        let updater = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        let background = {
            let updater = Arc::clone(&updater);
            tokio::spawn(async move { updater.check(false).await })
        };
        tokio::task::yield_now().await;
        let manual = {
            let updater = Arc::clone(&updater);
            tokio::spawn(async move { updater.check(true).await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        gate.notify_waiters();
        let _ = background.await.unwrap();
        let manual = manual.await.unwrap();
        assert_eq!(
            manual.state,
            UpdateState::Failed {
                stage: FailureStage::Check,
                version: None,
                details: None,
            }
        );
        assert_eq!(updater.snapshot().state, UpdateState::Idle);
    }

    #[test]
    fn manifest_urls_must_be_https_on_allowed_hosts_and_redirects_stay_inside() {
        let base = url::Url::parse(mailx_core::updater::GITHUB_MANIFEST_URL).unwrap();
        assert!(allowed_manifest_url(&base));
        assert!(allowed_manifest_url(
            &url::Url::parse("https://release-assets.githubusercontent.com/a").unwrap()
        ));
        assert!(!allowed_manifest_url(
            &url::Url::parse("http://github.com/x").unwrap()
        ));
        assert!(!allowed_manifest_url(
            &url::Url::parse("https://evil.example/x").unwrap()
        ));

        let next = next_manifest_url(&base, "https://objects.githubusercontent.com/a").unwrap();
        assert_eq!(next.host_str(), Some("objects.githubusercontent.com"));
        let relative = next_manifest_url(
            &base,
            "/GuqierMcl/MailX/releases/download/v0.10.0/latest.json",
        )
        .unwrap();
        assert_eq!(relative.host_str(), Some("github.com"));
        assert!(next_manifest_url(&base, "https://evil.example/x").is_none());
        assert!(next_manifest_url(&base, "http://github.com/x").is_none());
        assert_eq!(MAX_REDIRECTS, 5);
    }

    #[tokio::test]
    async fn the_scheduler_does_nothing_when_disabled_and_stops_on_shutdown() {
        let calls = Arc::new(AtomicUsize::new(0));
        let fetch: Arc<ManifestFetch> = {
            let calls = Arc::clone(&calls);
            Arc::new(move |_| {
                calls.fetch_add(1, AtomicOrdering::SeqCst);
                Box::pin(async { Some(manifest("0.10.0", None, None)) })
            })
        };

        let disabled =
            Updater::with_fetcher(false, "0.9.7", Arc::clone(&fetch), UpdateSource::Github);
        let (_tx, rx) = watch::channel(false);
        tokio::time::timeout(Duration::from_secs(1), disabled.spawn_scheduler(rx))
            .await
            .expect("a disabled scheduler returns immediately")
            .unwrap();
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 0);

        let enabled = Updater::with_fetcher(true, "0.9.7", fetch, UpdateSource::Github);
        let (tx, rx) = watch::channel(false);
        let task = enabled.spawn_scheduler(rx);
        tx.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .expect("shutdown stops the scheduler before the first check")
            .unwrap();
        assert_eq!(calls.load(AtomicOrdering::SeqCst), 0);
    }
}
