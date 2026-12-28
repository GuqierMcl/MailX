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

struct InFlight {
    task: tokio::task::JoinHandle<()>,
    result: watch::Receiver<UpdateState>,
    manual_requested: bool,
}

struct Inner {
    /// A recheck keeps the last available release visible.
    state: UpdateState,
    in_flight: Option<InFlight>,
    scheduler_running: bool,
}

/// One process-wide update notice shared by all owner sessions.
pub struct Updater {
    enabled: watch::Sender<bool>,
    current_version: String,
    fetch: Arc<ManifestFetch>,
    source: UpdateSource,
    inner: Mutex<Inner>,
}

/// Main may abort the scheduler immediately after signalling shutdown.
struct Scheduler {
    updater: Arc<Updater>,
    shutdown: watch::Receiver<bool>,
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        if *self.shutdown.borrow() || self.shutdown.has_changed().is_err() {
            self.updater.set_enabled(false);
        }
        self.updater.lock().scheduler_running = false;
    }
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
            enabled: watch::Sender::new(enabled),
            current_version: current_version.into(),
            fetch,
            source,
            inner: Mutex::new(Inner {
                state: UpdateState::Idle,
                in_flight: None,
                scheduler_running: false,
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn enabled(&self) -> bool {
        *self.enabled.borrow()
    }

    pub(crate) fn set_enabled(&self, enabled: bool) {
        let mut inner = self.lock();
        if self.enabled() == enabled {
            return;
        }
        if !enabled {
            if let Some(check) = inner.in_flight.take() {
                check.task.abort();
            }
            inner.state = UpdateState::Idle;
        }
        // Even a rapid off/on pair invalidates the previous timer and its waiters.
        self.enabled.send_replace(enabled);
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot_for(self.current_state())
    }

    pub fn current_state(&self) -> UpdateState {
        let inner = self.lock();
        if inner.in_flight.is_some() && matches!(inner.state, UpdateState::Idle) {
            UpdateState::Checking
        } else {
            inner.state.clone()
        }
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
        self.snapshot_for(self.check_state(manual, self.enabled.subscribe()).await)
    }

    async fn check_state(
        self: &Arc<Self>,
        manual: bool,
        mut enabled: watch::Receiver<bool>,
    ) -> UpdateState {
        let mut result = {
            let mut inner = self.lock();
            if !self.enabled() || enabled.has_changed().unwrap_or(true) {
                return UpdateState::Idle;
            }
            if let Some(check) = &mut inner.in_flight {
                check.manual_requested |= manual;
                check.result.clone()
            } else {
                let (tx, rx) = watch::channel(UpdateState::Idle);
                let task = Arc::clone(self).finish_check(tx, enabled.clone());
                inner.in_flight = Some(InFlight {
                    task: tokio::spawn(task),
                    result: rx.clone(),
                    manual_requested: manual,
                });
                rx
            }
        };

        tokio::select! {
            biased;
            _ = enabled.changed() => UpdateState::Idle,
            ready = result.changed() => {
                if ready.is_err() {
                    // A worker that exits without publishing must allow another check.
                    let mut inner = self.lock();
                    if inner.in_flight.as_ref().is_some_and(|check| check.result.has_changed().is_err()) {
                        inner.in_flight = None;
                    }
                    return UpdateState::Idle;
                }
                result.borrow().clone()
            }
        }
    }

    async fn finish_check(
        self: Arc<Self>,
        tx: watch::Sender<UpdateState>,
        enabled: watch::Receiver<bool>,
    ) {
        let manifest = self.run_check(&enabled).await;
        let mut inner = self.lock();
        if enabled.has_changed().unwrap_or(true) {
            return;
        }
        let Some(check) = inner.in_flight.take() else {
            return;
        };
        let reply = match manifest {
            Some(manifest) if is_newer(&self.current_version, &manifest.version) => {
                inner.state = UpdateState::Available {
                    version: manifest.version,
                    details: ReleaseDetails {
                        current: self.current_version.clone(),
                        notes: cap_notes(manifest.notes),
                        date: manifest.pub_date.as_deref().and_then(parse_pub_date),
                    },
                };
                inner.state.clone()
            }
            Some(_) => {
                inner.state = UpdateState::Idle;
                UpdateState::Idle
            }
            // A failed manual check is reported to its caller only.
            None if check.manual_requested => UpdateState::Failed {
                stage: FailureStage::Check,
                version: None,
                details: None,
            },
            None => inner.state.clone(),
        };
        tx.send_replace(reply);
    }

    /// Tries the primary source, then the mirror, within one total budget.
    async fn run_check(&self, enabled: &watch::Receiver<bool>) -> Option<Manifest> {
        tokio::time::timeout(CHECK_TIMEOUT, async {
            for endpoint in check_endpoints(self.source) {
                let request = {
                    // Serialize starting each attempt with the switch, including fallback.
                    // Only construct the future here. Network I/O runs outside the lock.
                    let _inner = self.lock();
                    if enabled.has_changed().unwrap_or(true) {
                        return None;
                    }
                    (self.fetch)(endpoint)
                };
                let attempt = tokio::time::timeout(CHECK_ATTEMPT_TIMEOUT, request).await;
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

    /// One scheduler waits for enablement across configuration reloads.
    pub fn spawn_scheduler(
        self: &Arc<Self>,
        shutdown: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        self.spawn_scheduler_with(shutdown, tokio::time::sleep)
    }

    fn spawn_scheduler_with<F, Wait>(
        self: &Arc<Self>,
        shutdown: watch::Receiver<bool>,
        sleep: F,
    ) -> tokio::task::JoinHandle<()>
    where
        F: Fn(Duration) -> Wait + Send + Sync + 'static,
        Wait: Future<Output = ()> + Send,
    {
        {
            let mut inner = self.lock();
            if inner.scheduler_running {
                return tokio::spawn(async {});
            }
            inner.scheduler_running = true;
        }
        let mut scheduler = Scheduler {
            updater: Arc::clone(self),
            shutdown,
        };
        let mut enabled = self.enabled.subscribe();
        tokio::spawn(async move {
            let mut delay = FIRST_CHECK_DELAY;
            while !*scheduler.shutdown.borrow() {
                let active = *enabled.borrow();
                let control = enabled.clone();
                tokio::select! {
                    biased;
                    changed = scheduler.shutdown.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                    _ = enabled.changed() => delay = FIRST_CHECK_DELAY,
                    _ = async {
                        sleep(delay).await;
                        scheduler.updater.check_state(false, control).await;
                    }, if active => delay = CHECK_INTERVAL,
                }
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
    use tokio::sync::{mpsc, oneshot};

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

    async fn promptly<T>(future: impl Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(1), future)
            .await
            .expect("updater stalled")
    }

    fn poll_pending(future: Pin<&mut impl Future>) {
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(future.poll(&mut context).is_pending());
    }

    fn controlled_updater(
        enabled: bool,
    ) -> (
        Arc<Updater>,
        mpsc::UnboundedReceiver<oneshot::Sender<Option<Manifest>>>,
    ) {
        let (requests, received) = mpsc::unbounded_channel();
        let fetch: Arc<ManifestFetch> = Arc::new(move |_| {
            let (reply, result) = oneshot::channel();
            requests.send(reply).unwrap();
            Box::pin(async move { result.await.unwrap() })
        });
        (
            Updater::with_fetcher(enabled, "0.9.7", fetch, UpdateSource::Github),
            received,
        )
    }

    #[tokio::test]
    async fn manual_and_background_checks_share_one_request_across_unchanged_settings() {
        let (updater, mut requests) = controlled_updater(true);
        let mut background = std::pin::pin!(updater.check(false));
        poll_pending(background.as_mut());
        let request = promptly(requests.recv()).await.unwrap();
        updater.set_enabled(true);
        let mut manual = std::pin::pin!(updater.check(true));
        poll_pending(manual.as_mut());
        request.send(Some(manifest("0.10.0", None, None))).unwrap();
        let first = promptly(background).await;
        assert_eq!(first, promptly(manual).await);
        assert!(matches!(first.state, UpdateState::Available { .. }));
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn rechecks_keep_the_notice_until_disabled_and_cancel_all_waiters() {
        let (updater, mut requests) = controlled_updater(true);
        let mut initial = std::pin::pin!(updater.check(false));
        poll_pending(initial.as_mut());
        promptly(requests.recv())
            .await
            .unwrap()
            .send(Some(manifest("0.10.0", None, None)))
            .unwrap();
        let available = promptly(initial).await;
        assert!(matches!(available.state, UpdateState::Available { .. }));

        let mut background = std::pin::pin!(updater.check(false));
        poll_pending(background.as_mut());
        let mut request = promptly(requests.recv()).await.unwrap();
        let mut manual = std::pin::pin!(updater.check(true));
        poll_pending(manual.as_mut());
        assert_eq!(updater.snapshot(), available);
        updater.set_enabled(false);
        assert!(!updater.enabled());
        assert_eq!(updater.current_state(), UpdateState::Idle);
        assert_eq!(updater.check(true).await.state, UpdateState::Idle);
        assert_eq!(updater.check(false).await.state, UpdateState::Idle);
        updater.set_enabled(true);
        assert_eq!(updater.current_state(), UpdateState::Idle);

        let mut next = std::pin::pin!(updater.check(true));
        poll_pending(next.as_mut());
        promptly(request.closed()).await;
        assert_eq!(promptly(background).await.state, UpdateState::Idle);
        assert_eq!(promptly(manual).await.state, UpdateState::Idle);
        assert_eq!(updater.current_state(), UpdateState::Checking);
        promptly(requests.recv())
            .await
            .unwrap()
            .send(Some(manifest("0.11.0", None, None)))
            .unwrap();
        assert!(
            matches!(promptly(next).await.state, UpdateState::Available { version, .. } if version == "0.11.0")
        );
        assert!(requests.try_recv().is_err());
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
        let (updater, mut requests) = controlled_updater(true);
        let mut background = std::pin::pin!(updater.check(false));
        poll_pending(background.as_mut());
        let primary = promptly(requests.recv()).await.unwrap();
        let mut manual = std::pin::pin!(updater.check(true));
        poll_pending(manual.as_mut());
        primary.send(None).unwrap();
        promptly(requests.recv()).await.unwrap().send(None).unwrap();
        let manual = promptly(manual).await;
        assert_eq!(promptly(background).await, manual);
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
    async fn one_scheduler_pauses_restarts_and_keeps_the_hourly_cadence() {
        let (updater, mut requests) = controlled_updater(false);
        let (shutdown, rx) = watch::channel(false);
        let (timers, mut waits) = mpsc::unbounded_channel();
        let scheduler = updater.spawn_scheduler_with(rx.clone(), move |delay| {
            let (tick, wait) = oneshot::channel();
            timers.send((delay, tick)).unwrap();
            async move { wait.await.unwrap() }
        });
        promptly(updater.spawn_scheduler(rx)).await.unwrap();
        assert!(waits.try_recv().is_err());
        assert!(requests.try_recv().is_err());

        updater.set_enabled(true);
        let (delay, first) = promptly(waits.recv()).await.unwrap();
        assert_eq!(delay, FIRST_CHECK_DELAY);
        updater.set_enabled(true);
        first.send(()).unwrap();
        let request = promptly(requests.recv()).await.unwrap();
        request.send(Some(manifest("0.10.0", None, None))).unwrap();
        let (delay, mut hourly) = promptly(waits.recv()).await.unwrap();
        assert_eq!(delay, CHECK_INTERVAL);
        updater.set_enabled(false);
        promptly(hourly.closed()).await;
        assert_eq!(updater.snapshot().state, UpdateState::Idle);
        assert!(waits.try_recv().is_err());
        assert!(requests.try_recv().is_err());

        updater.set_enabled(true);
        let (delay, mut old) = promptly(waits.recv()).await.unwrap();
        assert_eq!(delay, FIRST_CHECK_DELAY);
        updater.set_enabled(false);
        updater.set_enabled(true);
        promptly(old.closed()).await;
        let (delay, tick) = promptly(waits.recv()).await.unwrap();
        assert_eq!(delay, FIRST_CHECK_DELAY);
        tick.send(()).unwrap();
        let mut request = promptly(requests.recv()).await.unwrap();
        let mut manual = std::pin::pin!(updater.check(true));
        poll_pending(manual.as_mut());
        shutdown.send(true).unwrap();
        promptly(scheduler).await.unwrap();
        promptly(request.closed()).await;
        assert_eq!(promptly(manual).await.state, UpdateState::Idle);
        assert!(requests.try_recv().is_err());
    }

    #[tokio::test]
    async fn shutdown_stops_a_disabled_or_sleeping_scheduler() {
        for enabled in [false, true] {
            let (updater, mut requests) = controlled_updater(enabled);
            let (shutdown, rx) = watch::channel(false);
            let task = updater.spawn_scheduler(rx);
            shutdown.send(true).unwrap();
            promptly(task).await.unwrap();
            assert!(!updater.enabled());
            assert!(requests.try_recv().is_err());
        }
    }

    #[tokio::test]
    async fn abort_on_shutdown_cancels_a_manual_check_before_the_first_tick() {
        let (updater, mut requests) = controlled_updater(true);
        let (shutdown, rx) = watch::channel(false);
        let task = updater.spawn_scheduler(rx);
        let mut manual = std::pin::pin!(updater.check(true));
        poll_pending(manual.as_mut());
        let mut request = promptly(requests.recv()).await.unwrap();
        shutdown.send(true).unwrap();
        task.abort();
        let _ = promptly(task).await;
        promptly(request.closed()).await;
        assert_eq!(promptly(manual).await.state, UpdateState::Idle);
        assert_eq!(updater.current_state(), UpdateState::Idle);
    }
}
