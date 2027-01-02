use super::*;
use serde_json::json;
use std::time::Duration;

/// Construct metadata without connecting to a release server or running an installer.
fn update() -> Update {
    let mut context = tauri::test::mock_context(tauri::test::noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".into(),
        json!({ "pubkey": "unused-test-key", "endpoints": ["https://example.invalid/update"] }),
    );
    let app = tauri::test::mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    app.updater_builder()
        .target("transition-test")
        .executable_path("runtime-path/app")
        .version_comparator(|_, _| true)
        .no_proxy()
        .configure_client(|_| panic!("transition tests must not use the network"))
        .build()
        .unwrap()
        .restore_update(json!({
            "version": "2.0.0",
            "notes": "Release notes",
            "platforms": {
                "transition-test": {
                    "url": "https://example.invalid/package",
                    "signature": "unused-test-signature"
                }
            }
        }))
        .unwrap()
        .unwrap()
}

fn available() -> Inner {
    let update = update();
    let mut inner = Inner {
        state: Some(UpdateState::Available {
            version: update.version.clone(),
            details: release_details(&update),
        }),
        update: Some(update),
        ..Default::default()
    };
    assert!(inner.apply_settings(1, true, UpdateSource::Github, Instant::now()));
    inner
}

fn ready(manual: bool) -> Inner {
    let mut inner = available();
    let update = inner.update.as_ref().unwrap();
    inner.state = Some(UpdateState::Ready {
        version: update.version.clone(),
        details: release_details(update),
    });
    inner.package = Some(Arc::new(b"verified package".to_vec()));
    inner.download_manual = manual;
    inner.install_on_quit = true;
    inner
}

#[test]
fn a_switch_change_between_scheduling_and_start_prevents_an_automatic_download() {
    let mut inner = available();
    let now = Instant::now();
    assert!(inner.automatic.may_start("2.0.0", now));

    assert!(inner.apply_settings(2, false, UpdateSource::Github, now));
    assert!(inner.begin_download(false, now).is_none());
    assert!(matches!(inner.state(), UpdateState::Available { .. }));
    assert!(
        inner.state().may_check(),
        "turning off downloads must not stop checks"
    );

    assert!(inner.apply_settings(3, true, UpdateSource::Github, now));
    assert!(inner.automatic.may_start("2.0.0", now));
    inner.automatic.pause("2.0.0");
    assert!(inner.begin_download(false, now).is_none());
    assert!(
        inner.begin_download(true, now).is_some(),
        "explicit retry overrides cancellation"
    );
}

#[test]
fn switching_off_cancels_automatic_work_but_preserves_manual_downloads() {
    let now = Instant::now();
    for manual in [false, true] {
        let mut inner = available();
        let (_, generation, _) = inner.begin_download(manual, now).unwrap();
        assert!(inner.apply_settings(2, false, UpdateSource::Github, now));
        if manual {
            assert_eq!(inner.generation, generation);
            assert!(matches!(inner.state(), UpdateState::Downloading { .. }));
            assert!(inner.download_manual);
        } else {
            assert_ne!(
                inner.generation, generation,
                "late automatic completion is invalidated"
            );
            assert!(matches!(inner.state(), UpdateState::Available { .. }));
            assert!(!inner.install_on_quit);
            assert!(inner.begin_download(false, now).is_none());
        }
    }
}

#[test]
fn disabling_prepared_automatic_updates_keeps_the_package_without_quit_install() {
    for manual in [false, true] {
        let mut inner = ready(manual);
        let package = inner.package.clone().unwrap();
        assert!(inner.apply_settings(2, false, UpdateSource::Github, Instant::now()));
        assert!(inner.state().may_restart());
        assert!(Arc::ptr_eq(inner.package.as_ref().unwrap(), &package));
        assert_eq!(inner.install_on_quit, manual);
        assert!(inner.apply_settings(3, true, UpdateSource::Github, Instant::now()));
        assert!(inner.install_on_quit);
    }
}

#[test]
fn old_or_duplicate_settings_reads_cannot_reenable_downloads_or_installation() {
    let mut inner = ready(false);
    assert!(inner.apply_settings(4, false, UpdateSource::Github, Instant::now()));
    for revision in [1, 3, 4] {
        assert!(!inner.apply_settings(revision, true, UpdateSource::Github, Instant::now()));
        assert!(!inner.automatic.enabled);
        assert!(!inner.install_on_quit);
        assert_eq!(inner.settings_revision, Some(4));
    }
}

#[test]
fn a_due_retry_waits_for_an_inflight_check_without_reusing_an_expired_timer() {
    let mut inner = available();
    let update = inner.update.as_ref().unwrap();
    inner.state = Some(UpdateState::Failed {
        stage: FailureStage::Download,
        version: Some(update.version.clone()),
        details: Some(release_details(update)),
    });
    let now = Instant::now();
    inner.automatic.failed(now - Duration::from_secs(120), true);
    assert!(inner.retry_deadline().unwrap() < now);

    inner.checking = true;
    assert!(inner.retry_deadline().is_none());
    assert!(inner.begin_download(false, now).is_none());

    inner.checking = false;
    assert!(inner.retry_deadline().is_some());
    inner.begin_download(false, now).unwrap();
    assert!(
        inner.retry_deadline().is_none(),
        "an active download must not keep a due retry timer"
    );
    assert!(
        inner.begin_download(false, now).is_none(),
        "only one transfer may start"
    );
}

#[test]
fn a_cancelled_generation_cannot_be_reused_and_manual_retry_gets_a_new_generation() {
    let mut inner = available();
    let now = Instant::now();
    let (_, cancelled_generation, _) = inner.begin_download(false, now).unwrap();
    inner.cancel_download(true);
    assert_ne!(inner.generation, cancelled_generation);
    assert!(inner.automatic.is_paused("2.0.0"));
    assert!(!inner.install_on_quit);
    assert!(
        inner.apply_settings(2, true, UpdateSource::Github, now),
        "an unrelated settings revision arrives"
    );
    assert!(
        inner
            .begin_download(false, now + next_wait(false))
            .is_none()
    );

    let (_, retry_generation, _) = inner.begin_download(true, now).unwrap();
    assert!(retry_generation > cancelled_generation);
    assert!(!inner.automatic.is_paused("2.0.0"));
    assert!(inner.download_manual);
}

#[test]
fn failed_install_targets_require_explicit_retry_even_after_a_check_changes_the_visible_state() {
    for failed_state in [false, true] {
        let mut inner = available();
        inner.install_failure = Some("2.0.0".into());
        if failed_state {
            let update = inner.update.as_ref().unwrap();
            inner.state = Some(UpdateState::Failed {
                stage: FailureStage::Install,
                version: Some(update.version.clone()),
                details: Some(release_details(update)),
            });
        }
        let now = Instant::now();
        assert!(inner.automatic.may_start("2.0.0", now));
        assert!(inner.begin_download(false, now).is_none());
        assert!(inner.begin_download(true, now).is_some());
        assert!(inner.download_manual);
    }
    let mut different_release = available();
    different_release.install_failure = Some("1.5.0".into());
    assert!(
        different_release
            .begin_download(false, Instant::now())
            .is_some()
    );
}

#[test]
fn explicitly_reenabling_updates_resumes_cancelled_or_failed_manual_downloads() {
    for cancelled in [false, true] {
        let mut inner = available();
        let now = Instant::now();
        inner.begin_download(true, now).unwrap();
        if cancelled {
            inner.cancel_download(true);
            assert!(inner.automatic.is_paused("2.0.0"));
            assert!(!inner.download_manual);
            assert!(!inner.pending_manual);
        } else {
            let update = inner.update.as_ref().unwrap();
            inner.state = Some(UpdateState::Failed {
                stage: FailureStage::Download,
                version: Some(update.version.clone()),
                details: Some(release_details(update)),
            });
            assert!(inner.download_manual);
        }
        assert!(
            inner
                .begin_download(false, now + next_wait(false))
                .is_none()
        );
        assert!(inner.apply_settings(2, false, UpdateSource::Github, now));
        assert!(
            inner
                .begin_download(false, now + next_wait(false))
                .is_none()
        );
        assert!(inner.apply_settings(3, true, UpdateSource::Github, now));
        assert!(!inner.automatic.is_paused("2.0.0"));
        inner.begin_download(false, now).unwrap();
        assert!(!inner.download_manual);
        assert!(matches!(inner.state(), UpdateState::Downloading { .. }));
    }
}

#[test]
fn explicit_download_waits_for_the_check_and_cannot_be_consumed_as_automatic_work() {
    let mut inner = available();
    let now = Instant::now();
    inner.checking = true;
    assert!(inner.begin_download(true, now).is_none());
    assert!(inner.pending_manual);
    assert!(matches!(inner.state(), UpdateState::Checking));

    assert!(inner.apply_settings(2, false, UpdateSource::Github, now));
    assert!(
        inner.pending_manual,
        "turning off automatic work preserves the explicit request"
    );
    inner.checking = false;
    let update = inner.update.as_ref().unwrap();
    inner.state = Some(UpdateState::Available {
        version: update.version.clone(),
        details: release_details(update),
    });
    assert!(inner.apply_settings(3, true, UpdateSource::Github, now));
    assert!(inner.automatic.may_start("2.0.0", now));
    assert!(inner.begin_download(false, now).is_none());
    assert!(inner.pending_manual);

    inner.begin_download(true, now).unwrap();
    assert!(inner.download_manual);
    assert!(!inner.pending_manual);
    assert!(matches!(inner.state(), UpdateState::Downloading { .. }));
}

#[test]
fn an_explicit_download_promotes_an_existing_automatic_transfer_without_restarting_it() {
    let mut inner = available();
    let now = Instant::now();
    let (_, generation, _) = inner.begin_download(false, now).unwrap();
    assert!(!inner.download_manual);
    assert!(
        inner.begin_download(true, now).is_none(),
        "the existing transfer is reused"
    );
    assert_eq!(inner.generation, generation);
    assert!(inner.download_manual);
    assert!(!inner.pending_manual);

    assert!(inner.apply_settings(2, false, UpdateSource::Github, now));
    assert_eq!(inner.generation, generation);
    assert!(matches!(inner.state(), UpdateState::Downloading { .. }));
    assert!(inner.download_manual);
}

#[test]
fn restart_preflight_cannot_arm_a_replaced_or_withdrawn_package() {
    let mut replaced = ready(false);
    let preflight_generation = replaced.generation;
    replaced.generation += 1;
    assert!(!replaced.arm_restart(preflight_generation));
    assert!(!replaced.restart_after_install);

    let mut withdrawn = ready(false);
    let preflight_generation = withdrawn.generation;
    withdrawn.state = Some(UpdateState::Idle);
    assert!(!withdrawn.arm_restart(preflight_generation));
    assert!(!withdrawn.restart_after_install);

    let mut current = ready(false);
    assert!(current.arm_restart(current.generation));
    assert!(current.restart_after_install);
}

#[test]
fn force_relaunch_does_not_install_when_quit_install_is_disabled() {
    let mut disabled = ready(false);
    assert!(disabled.apply_settings(2, false, UpdateSource::Github, Instant::now()));
    assert!(!disabled.install_on_quit);
    assert!(!disabled.restart_after_install);
    assert_eq!(disabled.exit_install_plan(false), None);
    assert_eq!(disabled.exit_install_plan(true), None);

    // Explicitly arming restart still authorizes install + relaunch.
    let generation = disabled.generation;
    assert!(disabled.arm_restart(generation));
    assert_eq!(disabled.exit_install_plan(false), Some(true));
    assert_eq!(disabled.exit_install_plan(true), Some(true));

    // When quit-install is enabled, force_relaunch promotes exit install to relaunch.
    let enabled = ready(false);
    assert!(enabled.install_on_quit);
    assert!(!enabled.restart_after_install);
    assert_eq!(enabled.exit_install_plan(false), Some(false));
    assert_eq!(enabled.exit_install_plan(true), Some(true));

    // Non-ready states never install on exit regardless of force_relaunch.
    let not_ready = available();
    assert_eq!(not_ready.exit_install_plan(false), None);
    assert_eq!(not_ready.exit_install_plan(true), None);
}

#[test]
fn schedule_in_inner_retries_failed_startup_once_and_resets_after_manual_success() {
    let start = Instant::now();
    let mut inner = Inner {
        schedule: Some(CheckSchedule::new(start)),
        ..Default::default()
    };
    let schedule = inner.schedule.as_mut().unwrap();
    assert_eq!(schedule.next_at(), start + Duration::from_secs(5));

    let after_launch = start + Duration::from_secs(5);
    schedule.record_check(after_launch, false, false);
    assert_eq!(schedule.next_at(), after_launch + Duration::from_secs(60));

    let after_manual = after_launch + Duration::from_secs(10);
    schedule.record_check(after_manual, true, true);
    assert_eq!(schedule.next_at(), after_manual + Duration::from_secs(3600));
}

#[test]
fn initial_settings_hydration_with_cnb_keeps_startup_schedule() {
    let start = Instant::now();
    let mut inner = Inner {
        schedule: Some(CheckSchedule::new(start)),
        ..Default::default()
    };
    assert!(inner.apply_settings(0, true, UpdateSource::Cnb, start));
    assert_eq!(inner.source, UpdateSource::Cnb);
    assert!(!inner.recheck_requested);
    assert_eq!(
        inner.schedule.as_ref().unwrap().next_at(),
        start + Duration::from_secs(5)
    );
}

#[test]
fn switching_update_source_cancels_active_download_resets_retry_and_rechecks() {
    let start = Instant::now();
    let mut inner = available();
    inner.schedule = Some(CheckSchedule::new(start));
    inner.automatic.failed(start, true);
    let (_, generation, source) = inner.begin_download(true, start).unwrap();
    assert_eq!(source, UpdateSource::Github);
    assert!(matches!(inner.state(), UpdateState::Downloading { .. }));

    let switch_at = start + Duration::from_secs(1);
    assert!(inner.apply_settings(2, true, UpdateSource::Cnb, switch_at));
    assert_eq!(inner.source, UpdateSource::Cnb);
    assert!(inner.generation > generation);
    assert!(!inner.checking);
    assert!(inner.update.is_none());
    assert!(inner.recheck_requested);
    assert_eq!(inner.schedule.as_ref().unwrap().next_at(), switch_at);
    assert!(inner.automatic.may_start("2.0.0", switch_at));
}

#[test]
fn switching_update_source_keeps_an_already_ready_package() {
    let mut inner = ready(false);
    let package = inner.package.clone().unwrap();
    let generation = inner.generation;
    assert!(inner.apply_settings(2, true, UpdateSource::Cnb, Instant::now()));
    assert_eq!(inner.source, UpdateSource::Cnb);
    assert_eq!(inner.generation, generation);
    assert!(!inner.recheck_requested);
    assert!(inner.state().may_restart());
    assert!(Arc::ptr_eq(inner.package.as_ref().unwrap(), &package));
    assert!(inner.install_on_quit);
}

#[test]
fn switching_update_source_during_inflight_check_aborts_check_and_avoids_spurious_idle() {
    let start = Instant::now();
    let mut inner = available();
    inner.schedule = Some(CheckSchedule::new(start));
    inner.checking = true;
    inner.state = Some(UpdateState::Checking);
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    inner.check_cancel = Some(tx);

    let switch_at = start + Duration::from_secs(1);
    assert!(inner.apply_settings(2, true, UpdateSource::Cnb, switch_at));
    assert!(
        rx.try_recv().is_ok(),
        "in-flight check must be cancelled immediately"
    );
    assert!(!inner.checking);
    assert!(inner.recheck_requested);
    assert!(
        matches!(inner.state(), UpdateState::Checking),
        "stay in Checking so manual check toast does not fire spuriously"
    );
}

#[test]
fn switching_update_source_during_install_failure_retry_preserves_install_failure_and_update() {
    let start = Instant::now();
    let mut inner = available();
    inner.install_failure = Some("2.0.0".into());
    let (_, generation, _) = inner.begin_download(true, start).unwrap();
    assert!(matches!(inner.state(), UpdateState::Downloading { .. }));

    assert!(inner.apply_settings(2, true, UpdateSource::Cnb, start + Duration::from_secs(1)));
    assert!(inner.generation > generation);
    assert!(inner.update.is_some());
    assert!(!inner.recheck_requested);
    assert!(matches!(
        inner.state(),
        UpdateState::Failed {
            stage: FailureStage::Install,
            version: Some(ref v),
            details: Some(_),
        } if v == "2.0.0"
    ));
    let (_, _, retry_source) = inner
        .begin_download(true, start + Duration::from_secs(2))
        .unwrap();
    assert_eq!(retry_source, UpdateSource::Cnb);
}

#[tokio::test]
async fn stall_timeout_completes_while_progress_arrives_and_aborts_when_idle() {
    let (tx, rx) = tokio::sync::mpsc::channel::<()>(4);
    let progressing = async move {
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(15)).await;
            let _ = tx.send(()).await;
        }
        Ok::<&str, &str>("done")
    };
    let result = await_with_stall_timeout(progressing, rx, Duration::from_millis(80)).await;
    assert_eq!(result, Some(Ok("done")));

    let (_stalled_tx, stalled_rx) = tokio::sync::mpsc::channel::<()>(4);
    let stalled = std::future::pending::<Result<&str, &str>>();
    let result = await_with_stall_timeout(stalled, stalled_rx, Duration::from_millis(30)).await;
    assert_eq!(result, None);
}

mod proxy_integration {
    use std::net::SocketAddr;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use mailx_core::ProxyKind;
    use mailx_core::secrets::SecretValue;
    use mailx_core::updater::UpdaterProxy;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    // Public throwaway test vector matching `cache.rs`: payload `b"test"`,
    // signed with a trusted version comment for version `2.0.0`.
    const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEE0OUVGNDc0NkZBNkU2RDcKUldUWDVxWnZkUFNlcERHV2cyYno4bjZBclFuQk13Z1FLMWdlVm9zb3JjYkx6Y3VuRCtLSitjWWU=";
    const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVUWDVxWnZkUFNlcFBGMnpzanZQL0wvVFF0QkxSbldSdmFxKzRvbUsxVUV1Z3RRcC9VU3JHaUkxdjc2MnNEeTNpZDNhb3I3YlJDOUVUeWVvdDZsTUhIcldvWjVoalVNMVFjPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzkxNjQ5MDUxCWZpbGU6cGF5bG9hZAl2ZXJzaW9uOjIuMC4wCkREcTJDTE9FbDVjUW1DMmVKUkhsblpQVlZpT1pzdTFDanBQS1FvZWk0QS9YQmZrRHFHTzBCK1FNcmNySGdFUTVxVjNtbmU3NXRkRldoSnBxVVhoOUFBPT0=";
    const PACKAGE_BYTES: &[u8] = b"test";

    fn test_tls_acceptor() -> tokio_rustls::TlsAcceptor {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let cert = rcgen::generate_simple_self_signed(vec![
            "release.mailx.test".into(),
            "cdn.mailx.test".into(),
            "release-assets.mailx.test".into(),
            "localhost".into(),
            "127.0.0.1".into(),
        ])
        .unwrap();
        let cert_der = cert.cert.der().clone();
        let key_der =
            rustls::pki_types::PrivateKeyDer::try_from(cert.signing_key.serialize_der()).unwrap();
        let config = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .unwrap();
        tokio_rustls::TlsAcceptor::from(Arc::new(config))
    }

    async fn read_http_head(stream: &mut (impl AsyncReadExt + Unpin)) -> Option<String> {
        let mut buf = Vec::new();
        while !buf.ends_with(b"\r\n\r\n") {
            let mut byte = [0u8; 1];
            if stream.read(&mut byte).await.ok()? == 0 {
                return None;
            }
            buf.push(byte[0]);
            if buf.len() > 16 * 1024 {
                return None;
            }
        }
        Some(String::from_utf8_lossy(&buf).into_owned())
    }

    struct OriginServer {
        addr: SocketAddr,
        hits: Arc<AtomicUsize>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for OriginServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn spawn_origin(
        manifest_host: &'static str,
        redirect_host: &'static str,
    ) -> OriginServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let port = addr.port();
        let acceptor = test_tls_acceptor();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = hits.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    if let Some(head) = read_http_head(&mut tls).await {
                        let first_line = head.lines().next().unwrap_or_default();
                        let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                        let response = match path {
                            "/latest.json" => {
                                let body = json!({
                                    "version": "2.0.0",
                                    "notes": "Test release",
                                    "platforms": {
                                        "proxy-test": {
                                            "url": format!("https://{manifest_host}:{port}/download/pkg"),
                                            "signature": SIGNATURE
                                        }
                                    }
                                })
                                .to_string();
                                format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                )
                                .into_bytes()
                            }
                            "/download/pkg" => format!(
                                "HTTP/1.1 302 Found\r\nLocation: https://{redirect_host}:{port}/assets/pkg\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            )
                            .into_bytes(),
                            "/assets/pkg" => {
                                let mut out = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    PACKAGE_BYTES.len()
                                )
                                .into_bytes();
                                out.extend_from_slice(PACKAGE_BYTES);
                                out
                            }
                            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                        };
                        let _ = tls.write_all(&response).await;
                    }
                    let _ = tls.shutdown().await;
                });
            }
        });
        OriginServer { addr, hits, task }
    }

    #[derive(Clone, Debug)]
    struct HttpConnectRecord {
        target: String,
        proxy_auth: Option<String>,
    }

    enum HttpProxyMode {
        Accept {
            upstream: SocketAddr,
            expected_auth: Option<(String, String)>,
        },
        Reject407,
    }

    struct HttpProxyServer {
        port: u16,
        records: Arc<Mutex<Vec<HttpConnectRecord>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for HttpProxyServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn spawn_http_connect_proxy(mode: HttpProxyMode) -> HttpProxyServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let records = Arc::new(Mutex::new(Vec::new()));
        let records_clone = records.clone();
        let mode = Arc::new(mode);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut client, _)) = listener.accept().await else {
                    break;
                };
                let records = records_clone.clone();
                let mode = mode.clone();
                tokio::spawn(async move {
                    let Some(head) = read_http_head(&mut client).await else {
                        return;
                    };
                    let mut lines = head.lines();
                    let req_line = lines.next().unwrap_or_default();
                    let mut parts = req_line.split_whitespace();
                    let method = parts.next().unwrap_or_default();
                    let target = parts.next().unwrap_or_default().to_owned();
                    let proxy_auth = lines.find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("proxy-authorization")
                            .then(|| value.trim().to_owned())
                    });
                    records.lock().unwrap().push(HttpConnectRecord {
                        target,
                        proxy_auth: proxy_auth.clone(),
                    });
                    if method != "CONNECT" {
                        let _ = client
                            .write_all(
                                b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n",
                            )
                            .await;
                        return;
                    }
                    match mode.as_ref() {
                        HttpProxyMode::Reject407 => {
                            let _ = client
                                .write_all(
                                    b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"test\"\r\nContent-Length: 0\r\n\r\n",
                                )
                                .await;
                        }
                        HttpProxyMode::Accept {
                            upstream,
                            expected_auth,
                        } => {
                            if let Some((user, pass)) = expected_auth {
                                let expected =
                                    format!("Basic {}", STANDARD.encode(format!("{user}:{pass}")));
                                if proxy_auth.as_deref() != Some(expected.as_str()) {
                                    let _ = client
                                        .write_all(
                                            b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n",
                                        )
                                        .await;
                                    return;
                                }
                            }
                            let Ok(mut server) = TcpStream::connect(*upstream).await else {
                                let _ = client
                                    .write_all(
                                        b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n",
                                    )
                                    .await;
                                return;
                            };
                            if client
                                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                                .await
                                .is_err()
                            {
                                return;
                            }
                            let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                        }
                    }
                });
            }
        });
        HttpProxyServer {
            port,
            records,
            task,
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct SocksConnectRecord {
        atyp: u8,
        host: String,
        port: u16,
        auth: Option<(String, String)>,
    }

    enum SocksProxyMode {
        Accept {
            upstream: SocketAddr,
            expected_auth: Option<(String, String)>,
        },
        NoAuthOnly {
            upstream: SocketAddr,
        },
        RejectAuth,
    }

    struct SocksProxyServer {
        port: u16,
        records: Arc<Mutex<Vec<SocksConnectRecord>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for SocksProxyServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn spawn_socks5_proxy(mode: SocksProxyMode) -> SocksProxyServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let records = Arc::new(Mutex::new(Vec::new()));
        let records_clone = records.clone();
        let mode = Arc::new(mode);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut client, _)) = listener.accept().await else {
                    break;
                };
                let records = records_clone.clone();
                let mode = mode.clone();
                tokio::spawn(async move {
                    let mut greeting = [0u8; 2];
                    if client.read_exact(&mut greeting).await.is_err() || greeting[0] != 0x05 {
                        return;
                    }
                    let mut methods = vec![0u8; usize::from(greeting[1])];
                    if client.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    let needs_auth = match mode.as_ref() {
                        SocksProxyMode::RejectAuth => true,
                        SocksProxyMode::NoAuthOnly { .. } => false,
                        SocksProxyMode::Accept { expected_auth, .. } => expected_auth.is_some(),
                    };
                    let mut auth_seen = None;
                    if needs_auth {
                        if !methods.contains(&0x02) {
                            let _ = client.write_all(&[0x05, 0xff]).await;
                            return;
                        }
                        if client.write_all(&[0x05, 0x02]).await.is_err() {
                            return;
                        }
                        let mut auth_head = [0u8; 2];
                        if client.read_exact(&mut auth_head).await.is_err() || auth_head[0] != 0x01
                        {
                            return;
                        }
                        let mut user = vec![0u8; usize::from(auth_head[1])];
                        if client.read_exact(&mut user).await.is_err() {
                            return;
                        }
                        let Ok(pass_len) = client.read_u8().await else {
                            return;
                        };
                        let mut pass = vec![0u8; usize::from(pass_len)];
                        if client.read_exact(&mut pass).await.is_err() {
                            return;
                        }
                        let user = String::from_utf8_lossy(&user).into_owned();
                        let pass = String::from_utf8_lossy(&pass).into_owned();
                        match mode.as_ref() {
                            SocksProxyMode::RejectAuth => {
                                let _ = client.write_all(&[0x01, 0x01]).await;
                                return;
                            }
                            SocksProxyMode::Accept { expected_auth, .. } => {
                                if expected_auth.as_ref() != Some(&(user.clone(), pass.clone())) {
                                    let _ = client.write_all(&[0x01, 0x01]).await;
                                    return;
                                }
                                auth_seen = Some((user, pass));
                                if client.write_all(&[0x01, 0x00]).await.is_err() {
                                    return;
                                }
                            }
                            SocksProxyMode::NoAuthOnly { .. } => return,
                        }
                    } else if client.write_all(&[0x05, 0x00]).await.is_err() {
                        return;
                    }
                    let mut req_head = [0u8; 4];
                    if client.read_exact(&mut req_head).await.is_err()
                        || req_head[0] != 0x05
                        || req_head[1] != 0x01
                    {
                        return;
                    }
                    let atyp = req_head[3];
                    let host = match atyp {
                        0x03 => {
                            let Ok(len) = client.read_u8().await else {
                                return;
                            };
                            let mut domain = vec![0u8; usize::from(len)];
                            if client.read_exact(&mut domain).await.is_err() {
                                return;
                            }
                            String::from_utf8_lossy(&domain).into_owned()
                        }
                        0x01 => {
                            let mut ip = [0u8; 4];
                            if client.read_exact(&mut ip).await.is_err() {
                                return;
                            }
                            std::net::Ipv4Addr::from(ip).to_string()
                        }
                        0x04 => {
                            let mut ip = [0u8; 16];
                            if client.read_exact(&mut ip).await.is_err() {
                                return;
                            }
                            std::net::Ipv6Addr::from(ip).to_string()
                        }
                        _ => return,
                    };
                    let Ok(dst_port) = client.read_u16().await else {
                        return;
                    };
                    records.lock().unwrap().push(SocksConnectRecord {
                        atyp,
                        host,
                        port: dst_port,
                        auth: auth_seen,
                    });
                    let upstream = match mode.as_ref() {
                        SocksProxyMode::Accept { upstream, .. }
                        | SocksProxyMode::NoAuthOnly { upstream } => *upstream,
                        SocksProxyMode::RejectAuth => return,
                    };
                    let Ok(mut server) = TcpStream::connect(upstream).await else {
                        let _ = client
                            .write_all(&[0x05, 0x05, 0x00, 0x01, 0, 0, 0, 0, 0, 0])
                            .await;
                        return;
                    };
                    if client
                        .write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                });
            }
        });
        SocksProxyServer {
            port,
            records,
            task,
        }
    }

    /// Holds its bound loopback socket open for the entire test and immediately
    /// sends TCP RST on accept so parallel tests can never steal the port.
    struct ResettingProxyServer {
        port: u16,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for ResettingProxyServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    async fn spawn_resetting_proxy() -> ResettingProxyServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let _ = stream.set_nodelay(true);
                drop(stream);
            }
        });
        ResettingProxyServer { port, task }
    }

    fn test_updater(endpoint: &str, route_slot: UpdaterRouteSlot) -> tauri_plugin_updater::Updater {
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".into(),
            json!({
                "pubkey": PUBLIC_KEY,
                "endpoints": [endpoint],
                "dangerousAcceptInvalidCerts": true,
            }),
        );
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        let url = tauri::Url::parse(endpoint).unwrap();
        app.updater_builder()
            .target("proxy-test")
            .executable_path("runtime-path/app")
            .version_comparator(|_, _| true)
            .endpoints(vec![url])
            .unwrap()
            .timeout(Duration::from_secs(10))
            .no_proxy()
            .configure_client(move |client| apply_route_to_client(client, &route_slot))
            .build()
            .unwrap()
    }

    fn custom_route(kind: ProxyKind, port: u16, user: &str, pass: &str) -> UpdaterRoute {
        UpdaterRoute::Custom(UpdaterProxy {
            kind,
            proxy_tls: false,
            host: "127.0.0.1".into(),
            port,
            auth: (!user.is_empty()).then(|| (user.into(), SecretValue::new(pass.into()))),
        })
    }

    #[tokio::test]
    async fn http_connect_proxy_with_special_credentials_checks_redirects_downloads_and_verifies() {
        let user = "alice@corp:dev%1 [ops]|^\"中";
        let pass = "p@ss:word%20 [1]|^\"秘";
        let origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let proxy = spawn_http_connect_proxy(HttpProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: Some((user.into(), pass.into())),
        })
        .await;
        let route_slot =
            UpdaterRouteSlot::new(custom_route(ProxyKind::HttpConnect, proxy.port, user, pass));
        let endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            origin.addr.port()
        );
        let updater = test_updater(&endpoint, route_slot);
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);

        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        cache.store(&update, &bytes, true).unwrap();
        assert_eq!(cache.load(&update).unwrap().unwrap().bytes, PACKAGE_BYTES);

        let expected_auth = format!("Basic {}", STANDARD.encode(format!("{user}:{pass}")));
        let records = proxy.records.lock().unwrap().clone();
        let targets: Vec<&str> = records.iter().map(|r| r.target.as_str()).collect();
        let release_target = format!("release.mailx.test:{}", origin.addr.port());
        let cdn_target = format!("cdn.mailx.test:{}", origin.addr.port());
        assert!(targets.contains(&release_target.as_str()), "{targets:?}");
        assert!(targets.contains(&cdn_target.as_str()), "{targets:?}");
        assert!(
            records
                .iter()
                .all(|r| r.proxy_auth.as_deref() == Some(expected_auth.as_str()))
        );
    }

    #[tokio::test]
    async fn socks5h_proxy_with_special_credentials_sends_domain_atyp_checks_redirects_downloads_and_verifies()
     {
        let user = "alice@corp:dev%1 [ops]|^\"中";
        let pass = "p@ss:word%20 [1]|^\"秘";
        let origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let proxy = spawn_socks5_proxy(SocksProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: Some((user.into(), pass.into())),
        })
        .await;
        let route_slot =
            UpdaterRouteSlot::new(custom_route(ProxyKind::Socks5, proxy.port, user, pass));
        let endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            origin.addr.port()
        );
        let updater = test_updater(&endpoint, route_slot);
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);

        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().into());
        cache.store(&update, &bytes, false).unwrap();
        assert_eq!(cache.load(&update).unwrap().unwrap().bytes, PACKAGE_BYTES);

        let records = proxy.records.lock().unwrap().clone();
        assert!(records.len() >= 2, "{records:?}");
        assert!(
            records.iter().all(|r| r.atyp == 0x03
                && r.port == origin.addr.port()
                && r.auth.as_ref() == Some(&(user.to_owned(), pass.to_owned()))),
            "{records:?}"
        );
        let hosts: Vec<&str> = records.iter().map(|r| r.host.as_str()).collect();
        assert!(hosts.contains(&"release.mailx.test"), "{hosts:?}");
        assert!(hosts.contains(&"cdn.mailx.test"), "{hosts:?}");
    }

    #[tokio::test]
    async fn socks5_bridge_supports_long_rfc1929_credentials_no_auth_server_and_rejects_unauthorized_clients()
     {
        // 200B user + 200B pass + `release-assets.mailx.test` exceeds hyper-util's 262B send_buf bug.
        let long_user = "u".repeat(200);
        let long_pass = "p".repeat(200);
        let origin = spawn_origin("release.mailx.test", "release-assets.mailx.test").await;
        let auth_proxy = spawn_socks5_proxy(SocksProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: Some((long_user.clone(), long_pass.clone())),
        })
        .await;
        let route_slot = UpdaterRouteSlot::new(custom_route(
            ProxyKind::Socks5,
            auth_proxy.port,
            &long_user,
            &long_pass,
        ));
        let endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            origin.addr.port()
        );
        let updater = test_updater(&endpoint, route_slot.clone());
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);
        let records = auth_proxy.records.lock().unwrap().clone();
        assert!(records.len() >= 2, "{records:?}");
        assert!(
            records.iter().all(|r| r.atyp == 0x03
                && r.auth.as_ref() == Some(&(long_user.clone(), long_pass.clone()))),
            "{records:?}"
        );
        let hosts: Vec<&str> = records.iter().map(|r| r.host.as_str()).collect();
        assert!(hosts.contains(&"release.mailx.test"), "{hosts:?}");
        assert!(hosts.contains(&"release-assets.mailx.test"), "{hosts:?}");

        // Unauthorized local connection to the loopback bridge must receive HTTP 407.
        let bridge_port = route_slot
            .active_bridge_port()
            .expect("bridge must be active");
        let mut rogue = TcpStream::connect(("127.0.0.1", bridge_port))
            .await
            .unwrap();
        rogue
            .write_all(
                b"CONNECT release.mailx.test:443 HTTP/1.1\r\nHost: release.mailx.test:443\r\n\r\n",
            )
            .await
            .unwrap();
        let resp = read_http_head(&mut rogue).await.unwrap();
        assert!(
            resp.starts_with("HTTP/1.1 407 "),
            "expected 407, got {resp:?}"
        );

        // Local no-auth SOCKS5 server (`0x00`) must succeed even when MailX has credentials set.
        let no_auth_proxy = spawn_socks5_proxy(SocksProxyMode::NoAuthOnly {
            upstream: origin.addr,
        })
        .await;
        route_slot.set(custom_route(
            ProxyKind::Socks5,
            no_auth_proxy.port,
            "alice",
            "secret",
        ));
        let updater = test_updater(&endpoint, route_slot);
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);
        let no_auth_records = no_auth_proxy.records.lock().unwrap().clone();
        assert!(no_auth_records.len() >= 2, "{no_auth_records:?}");
        assert!(
            no_auth_records
                .iter()
                .all(|r| r.atyp == 0x03 && r.auth.is_none())
        );
    }

    #[tokio::test]
    async fn system_mode_routes_per_redirect_respects_bypass_and_fails_closed_on_unusable_entry() {
        use mailx_core::updater::SystemProxySnapshot;

        // Primary manifest and CDN redirect both flow through the system SOCKS5 snapshot.
        let origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let proxy = spawn_socks5_proxy(SocksProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: Some(("sysu".into(), "sysp".into())),
        })
        .await;
        let snapshot = SystemProxySnapshot::test_snapshot(
            Some(UpdaterProxy {
                kind: ProxyKind::Socks5,
                proxy_tls: false,
                host: "127.0.0.1".into(),
                port: proxy.port,
                auth: Some(("sysu".into(), SecretValue::new("sysp".into()))),
            }),
            None,
            None,
            vec!["cnb.cool".into()],
        );
        let endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            origin.addr.port()
        );
        let updater = test_updater(
            &endpoint,
            UpdaterRouteSlot::new(UpdaterRoute::System(snapshot)),
        );
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);
        let hosts: Vec<String> = proxy
            .records
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.host.clone())
            .collect();
        assert!(hosts.iter().any(|h| h == "release.mailx.test"), "{hosts:?}");
        assert!(hosts.iter().any(|h| h == "cdn.mailx.test"), "{hosts:?}");

        // 302 redirect to bypassed `localhost` connects directly while manifest uses proxy.
        let bypass_origin = spawn_origin("release.mailx.test", "localhost").await;
        let http_proxy = spawn_http_connect_proxy(HttpProxyMode::Accept {
            upstream: bypass_origin.addr,
            expected_auth: None,
        })
        .await;
        let bypass_snapshot = SystemProxySnapshot::test_snapshot(
            None,
            Some(UpdaterProxy {
                kind: ProxyKind::HttpConnect,
                proxy_tls: false,
                host: "127.0.0.1".into(),
                port: http_proxy.port,
                auth: None,
            }),
            None,
            vec!["localhost".into()],
        );
        let bypass_endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            bypass_origin.addr.port()
        );
        let updater = test_updater(
            &bypass_endpoint,
            UpdaterRouteSlot::new(UpdaterRoute::System(bypass_snapshot)),
        );
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);
        let targets: Vec<String> = http_proxy
            .records
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.target.clone())
            .collect();
        assert!(
            targets.iter().all(|t| t.starts_with("release.mailx.test:")),
            "bypassed localhost redirect should not hit proxy: {targets:?}"
        );
        assert!(
            !targets.is_empty(),
            "manifest request must traverse system HTTP proxy"
        );

        // Unusable system entry fails closed with zero proxy hits and zero origin hits.
        let clean_origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let bad_snapshot = SystemProxySnapshot::test_snapshot(
            Some(UpdaterProxy {
                kind: ProxyKind::Socks5,
                proxy_tls: false,
                host: "127.0.0.1".into(),
                port: 0,
                auth: None,
            }),
            None,
            None,
            Vec::new(),
        );
        let clean_endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            clean_origin.addr.port()
        );
        let updater = test_updater(
            &clean_endpoint,
            UpdaterRouteSlot::new(UpdaterRoute::System(bad_snapshot)),
        );
        assert!(updater.check().await.is_err());
        assert_eq!(clean_origin.hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn proxy_failure_auth_rejection_and_blocked_route_fail_closed_with_zero_direct_hits_and_no_secret_leak()
     {
        let secret_user = "secret-user-sentinel";
        let secret_pass = "secret-pass-sentinel";
        let origin = spawn_origin("127.0.0.1", "127.0.0.1").await;
        let endpoint = format!("https://127.0.0.1:{}/latest.json", origin.addr.port());
        let resetting = spawn_resetting_proxy().await;
        let http_407 = spawn_http_connect_proxy(HttpProxyMode::Reject407).await;
        let socks_reject = spawn_socks5_proxy(SocksProxyMode::RejectAuth).await;

        let cases = [
            (
                "reset-http",
                custom_route(
                    ProxyKind::HttpConnect,
                    resetting.port,
                    secret_user,
                    secret_pass,
                ),
            ),
            (
                "reset-socks",
                custom_route(ProxyKind::Socks5, resetting.port, secret_user, secret_pass),
            ),
            (
                "http-407",
                custom_route(
                    ProxyKind::HttpConnect,
                    http_407.port,
                    secret_user,
                    secret_pass,
                ),
            ),
            (
                "socks-auth-rejected",
                custom_route(
                    ProxyKind::Socks5,
                    socks_reject.port,
                    secret_user,
                    secret_pass,
                ),
            ),
            ("blocked-missing-password", UpdaterRoute::Blocked),
        ];

        for (label, route) in cases {
            let route_slot = UpdaterRouteSlot::new(route);
            let updater = test_updater(&endpoint, route_slot);
            let err = updater.check().await.err().expect(label);
            let rendered = format!("{err} {err:?}");
            assert!(
                !rendered.contains(secret_user) && !rendered.contains(secret_pass),
                "{label} leaked credentials: {rendered}"
            );
            if label == "blocked-missing-password" {
                assert!(
                    !retryable(&err),
                    "builder/blocked error must not be retried automatically"
                );
            }
            assert_eq!(
                origin.hits.load(Ordering::SeqCst),
                0,
                "{label} fell back to a direct connection"
            );
        }
    }

    #[tokio::test]
    async fn runtime_route_switch_applies_to_cached_update_retry_without_rechecking() {
        let origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let proxy1 = spawn_http_connect_proxy(HttpProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: Some(("user1".into(), "pass1".into())),
        })
        .await;
        let proxy2 = spawn_socks5_proxy(SocksProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: Some(("user2".into(), "pass2".into())),
        })
        .await;
        let resetting = spawn_resetting_proxy().await;

        let route_slot = UpdaterRouteSlot::new(custom_route(
            ProxyKind::HttpConnect,
            proxy1.port,
            "user1",
            "pass1",
        ));
        let endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            origin.addr.port()
        );
        let updater = test_updater(&endpoint, route_slot.clone());
        let update = updater.check().await.unwrap().unwrap();

        route_slot.set(custom_route(
            ProxyKind::HttpConnect,
            resetting.port,
            "user1",
            "pass1",
        ));
        assert!(update.download(|_, _| {}, || {}).await.is_err());

        route_slot.set(custom_route(
            ProxyKind::Socks5,
            proxy2.port,
            "user2",
            "pass2",
        ));
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);
        let records = proxy2.records.lock().unwrap().clone();
        assert!(records.len() >= 2, "{records:?}");
        assert!(
            records.iter().all(|r| r.atyp == 0x03
                && r.auth.as_ref() == Some(&("user2".to_owned(), "pass2".to_owned()))),
            "{records:?}"
        );
    }

    #[test]
    fn apply_updater_route_cancels_active_transfer_rechecks_and_preserves_ready_package() {
        let start = Instant::now();
        let direct = UpdaterRoute::Direct;
        let proxy = custom_route(ProxyKind::Socks5, 7890, "", "");
        let proxy_other_pw = custom_route(ProxyKind::Socks5, 7890, "alice", "new-pass");

        // Initial hydration does not interrupt startup checks.
        let mut inner = available();
        inner.schedule = Some(CheckSchedule::new(start));
        assert_eq!(
            inner.apply_updater_route(direct.clone(), start),
            RouteChangePlan {
                restart_download: None,
                notify_scheduler: false,
            }
        );
        // Same route is a no-op.
        assert_eq!(
            inner.apply_updater_route(direct.clone(), start),
            RouteChangePlan {
                restart_download: None,
                notify_scheduler: false,
            }
        );

        // Manual download switches route immediately and restarts manually.
        inner.automatic.failed(start, true);
        let (_, generation, _) = inner.begin_download(true, start).unwrap();
        let plan = inner.apply_updater_route(proxy.clone(), start + Duration::from_secs(1));
        assert_eq!(
            plan,
            RouteChangePlan {
                restart_download: Some(true),
                notify_scheduler: true,
            }
        );
        assert!(inner.generation > generation);
        assert!(matches!(inner.state(), UpdateState::Available { .. }));
        assert!(
            inner
                .automatic
                .may_start("2.0.0", start + Duration::from_secs(1))
        );

        // Auto download with auto-update enabled restarts automatically.
        inner
            .begin_download(false, start + Duration::from_secs(1))
            .unwrap();
        let plan =
            inner.apply_updater_route(proxy_other_pw.clone(), start + Duration::from_secs(2));
        assert_eq!(
            plan,
            RouteChangePlan {
                restart_download: Some(false),
                notify_scheduler: true,
            }
        );

        // Auto download with auto-update disabled cancels without auto-restarting.
        inner
            .begin_download(false, start + Duration::from_secs(2))
            .unwrap();
        inner.automatic.set_enabled(false);
        let plan = inner.apply_updater_route(direct.clone(), start + Duration::from_secs(3));
        assert_eq!(
            plan,
            RouteChangePlan {
                restart_download: None,
                notify_scheduler: true,
            }
        );

        // In-flight check is aborted and rescheduled immediately.
        inner.checking = true;
        inner.state = Some(UpdateState::Checking);
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        inner.check_cancel = Some(tx);
        let check_at = start + Duration::from_secs(4);
        let plan = inner.apply_updater_route(proxy.clone(), check_at);
        assert_eq!(
            plan,
            RouteChangePlan {
                restart_download: None,
                notify_scheduler: true,
            }
        );
        assert!(rx.try_recv().is_ok());
        assert!(!inner.checking);
        assert!(inner.recheck_requested);
        assert_eq!(inner.schedule.as_ref().unwrap().next_at(), check_at);

        // Failed check schedules immediate retry on route change.
        inner.recheck_requested = false;
        inner.state = Some(UpdateState::Failed {
            stage: FailureStage::Check,
            version: None,
            details: None,
        });
        let retry_at = start + Duration::from_secs(5);
        inner.apply_updater_route(direct.clone(), retry_at);
        assert!(inner.recheck_requested);
        assert_eq!(inner.schedule.as_ref().unwrap().next_at(), retry_at);

        // Verified ready package is preserved untouched across route changes.
        let mut ready_inner = ready(false);
        let pkg = ready_inner.package.clone().unwrap();
        ready_inner.resolved_route = Some(direct);
        let ready_generation = ready_inner.generation;
        assert_eq!(
            ready_inner.apply_updater_route(proxy, start),
            RouteChangePlan {
                restart_download: None,
                notify_scheduler: false,
            }
        );
        assert_eq!(ready_inner.generation, ready_generation);
        assert!(Arc::ptr_eq(ready_inner.package.as_ref().unwrap(), &pkg));
    }

    #[test]
    fn route_change_during_check_preserves_manual_flag_and_previous_state() {
        let start = Instant::now();
        let direct = UpdaterRoute::Direct;
        let blocked = UpdaterRoute::Blocked;
        let proxy = custom_route(ProxyKind::HttpConnect, 7890, "alice", "pw");

        // Manual check aborted by route switch -> Blocked must report Failed(Check), never Idle.
        let mut inner = Inner {
            schedule: Some(CheckSchedule::new(start)),
            resolved_route: Some(direct.clone()),
            ..Default::default()
        };
        let (gen1, _, mut rx1) = inner.begin_check(true, false, start).unwrap();
        assert!(matches!(inner.state(), UpdateState::Checking));
        inner.apply_updater_route(blocked.clone(), start + Duration::from_secs(1));
        assert!(rx1.try_recv().is_ok());
        assert!(inner.check_manual);
        assert!(inner.recheck_requested);
        // Late completion from the cancelled generation is ignored without clearing check context.
        assert!(!inner.finish_check(
            gen1,
            true,
            Err(()),
            None,
            false,
            start + Duration::from_secs(1)
        ));
        assert!(inner.check_manual);
        assert!(inner.pre_check_state.is_some());
        // Scheduler resumes with manual=false, inheriting check_manual=true.
        let (gen2, _, _rx2) = inner
            .begin_check(false, true, start + Duration::from_secs(2))
            .unwrap();
        assert!(inner.finish_check(
            gen2,
            false,
            Err(()),
            None,
            false,
            start + Duration::from_secs(2)
        ));
        assert!(matches!(
            inner.state(),
            UpdateState::Failed {
                stage: FailureStage::Check,
                version: None,
                details: None,
            }
        ));
        assert!(!inner.check_manual);
        assert!(inner.pre_check_state.is_none());

        // Automatic check over Available aborted by route switch preserves Available on failure.
        let mut avail = available();
        avail.schedule = Some(CheckSchedule::new(start));
        avail.resolved_route = Some(direct);
        let (gen1, _, mut rx1) = avail.begin_check(false, false, start).unwrap();
        assert!(matches!(avail.state(), UpdateState::Available { .. }));
        avail.apply_updater_route(proxy.clone(), start + Duration::from_secs(1));
        assert!(rx1.try_recv().is_ok());
        let (gen2, _, _rx2) = avail
            .begin_check(false, true, start + Duration::from_secs(2))
            .unwrap();
        assert!(avail.finish_check(
            gen2,
            false,
            Err(()),
            None,
            false,
            start + Duration::from_secs(2)
        ));
        assert!(matches!(
            avail.state(),
            UpdateState::Available { ref version, .. } if version == "2.0.0"
        ));
        assert!(!avail.finish_check(
            gen1,
            false,
            Ok(None),
            None,
            false,
            start + Duration::from_secs(3)
        ));

        // Saving username (Blocked) then password (usable) automatically restarts manual download.
        let mut dl = available();
        dl.resolved_route = Some(blocked);
        dl.download_manual = true;
        dl.state = Some(UpdateState::Failed {
            stage: FailureStage::Download,
            version: Some("2.0.0".into()),
            details: dl.update.as_ref().map(release_details),
        });
        assert_eq!(
            dl.apply_updater_route(proxy, start + Duration::from_secs(1)),
            RouteChangePlan {
                restart_download: Some(true),
                notify_scheduler: true,
            }
        );

        // Pre-guard: begin_check refuses to run during active download and clears stale recheck.
        let mut downloading = available();
        downloading.recheck_requested = true;
        downloading.begin_download(true, start).unwrap();
        assert!(!downloading.recheck_requested);
        downloading.recheck_requested = true;
        assert!(downloading.begin_check(false, true, start).is_none());
        assert!(!downloading.recheck_requested);

        // Monotonicity helper and E2EE refresh predicate.
        assert!(snapshot_is_stale(Some(5), 4));
        assert!(!snapshot_is_stale(Some(5), 5));
        assert!(!snapshot_is_stale(Some(5), 6));
        assert!(!snapshot_is_stale(None, 0));

        let idle_sync = E2eeSyncChanged {
            status: mailx_core::E2eeSyncStatus {
                phase: mailx_core::E2eeSyncPhase::Unconfigured,
                auto_sync: false,
                categories: mailx_core::E2eeSyncCategories::default(),
                backend: None,
                route: mailx_core::ServiceRoute::default(),
                route_password_configured: false,
                device_id: None,
                vault_id: None,
                remote_app_version: None,
                remote_updated_by_device: None,
                remote_updated_at_ms: None,
                pending_changes: 0,
                last_sync_at: None,
                last_error: None,
                accounts_needing_oauth: Vec::new(),
                accounts_needing_oauth_ids: Vec::new(),
                accounts_needing_security_confirmation: Vec::new(),
                skipped_attachments_count: 0,
            },
            applied_records: 0,
            settings_revision: None,
        };
        assert!(!should_refresh_on_e2ee_sync(&idle_sync));
        let applied_only = E2eeSyncChanged {
            applied_records: 1,
            settings_revision: None,
            ..idle_sync.clone()
        };
        assert!(should_refresh_on_e2ee_sync(&applied_only));
        let settings_only = E2eeSyncChanged {
            applied_records: 0,
            settings_revision: Some(2),
            ..idle_sync
        };
        assert!(should_refresh_on_e2ee_sync(&settings_only));
    }

    #[tokio::test]
    async fn direct_mode_ignores_env_proxy_vars_in_isolated_child_process() {
        const SENTINEL: &str = "MAILX_UPDATER_DIRECT_CHILD";
        const ENDPOINT_ENV: &str = "MAILX_UPDATER_TEST_ENDPOINT";
        if let Ok(mode) = std::env::var(SENTINEL) {
            let endpoint = std::env::var(ENDPOINT_ENV).unwrap();
            match mode.as_str() {
                "control" => {
                    let _ = rustls::crypto::ring::default_provider().install_default();
                    let default_client = reqwest::Client::builder()
                        .danger_accept_invalid_certs(true)
                        .timeout(Duration::from_secs(5))
                        .build()
                        .unwrap();
                    let resp = default_client.get(&endpoint).send().await.unwrap();
                    assert!(resp.status().is_success());
                }
                "direct" => {
                    let route_slot = UpdaterRouteSlot::new(UpdaterRoute::Direct);
                    let updater = test_updater(&endpoint, route_slot);
                    let update = updater.check().await.unwrap().unwrap();
                    let bytes = update.download(|_, _| {}, || {}).await.unwrap();
                    assert_eq!(bytes, PACKAGE_BYTES);
                }
                "system_env" => {
                    use mailx_core::updater::SystemProxySnapshot;
                    let route_slot =
                        UpdaterRouteSlot::new(UpdaterRoute::System(SystemProxySnapshot::detect()));
                    let updater = test_updater(&endpoint, route_slot);
                    let update = updater.check().await.unwrap().unwrap();
                    let bytes = update.download(|_, _| {}, || {}).await.unwrap();
                    assert_eq!(bytes, PACKAGE_BYTES);
                }
                other => panic!("unexpected child mode: {other}"),
            }
            return;
        }

        let origin = spawn_origin("127.0.0.1", "127.0.0.1").await;
        let endpoint = format!("https://127.0.0.1:{}/latest.json", origin.addr.port());
        let env_origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let env_endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            env_origin.addr.port()
        );
        let trap = spawn_http_connect_proxy(HttpProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: None,
        })
        .await;
        let env_trap = spawn_http_connect_proxy(HttpProxyMode::Accept {
            upstream: env_origin.addr,
            expected_auth: None,
        })
        .await;
        let trap_url = format!("http://127.0.0.1:{}", trap.port);
        let env_trap_url = format!("http://127.0.0.1:{}", env_trap.port);

        let run_child = |mode: &'static str, target: String, proxy_url: String| {
            tokio::task::spawn_blocking(move || {
                let out = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "updater::tests::proxy_integration::direct_mode_ignores_env_proxy_vars_in_isolated_child_process",
                    ])
                    .env(SENTINEL, mode)
                    .env(ENDPOINT_ENV, &target)
                    .env("HTTPS_PROXY", &proxy_url)
                    .env("HTTP_PROXY", &proxy_url)
                    .env("ALL_PROXY", &proxy_url)
                    .env_remove("NO_PROXY")
                    .env_remove("no_proxy")
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{mode} child failed:\nstdout={}\nstderr={}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
            })
        };

        // Control: without `no_proxy()`, default reqwest routes 127.0.0.1 through HTTPS_PROXY.
        run_child("control", endpoint.clone(), trap_url.clone())
            .await
            .unwrap();
        let control_hits = trap.records.lock().unwrap().len();
        assert!(
            control_hits >= 1,
            "expected control default reqwest client to hit HTTPS_PROXY trap"
        );

        // Direct mode: trap proxy receives zero additional requests.
        trap.records.lock().unwrap().clear();
        let origin_before = origin.hits.load(Ordering::SeqCst);
        run_child("direct", endpoint, trap_url).await.unwrap();
        assert_eq!(
            trap.records.lock().unwrap().len(),
            0,
            "UpdaterRoute::Direct must ignore HTTPS_PROXY / HTTP_PROXY / ALL_PROXY"
        );
        assert!(
            origin.hits.load(Ordering::SeqCst) > origin_before,
            "expected direct mode to reach origin directly"
        );

        // System mode: honors HTTPS_PROXY across Windows, macOS, and Linux (including 302 redirect).
        run_child("system_env", env_endpoint, env_trap_url)
            .await
            .unwrap();
        let env_targets: Vec<String> = env_trap
            .records
            .lock()
            .unwrap()
            .iter()
            .map(|r| r.target.clone())
            .collect();
        assert!(
            env_targets
                .iter()
                .any(|t| t.starts_with("release.mailx.test:")),
            "expected System mode to route manifest through HTTPS_PROXY: {env_targets:?}"
        );
        assert!(
            env_targets.iter().any(|t| t.starts_with("cdn.mailx.test:")),
            "expected System mode to route redirect through HTTPS_PROXY: {env_targets:?}"
        );
    }

    async fn spawn_tls_http_connect_proxy(
        upstream: SocketAddr,
        expected_auth: (String, String),
    ) -> HttpProxyServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let acceptor = test_tls_acceptor();
        let records = Arc::new(Mutex::new(Vec::new()));
        let records_clone = records.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                let records = records_clone.clone();
                let expected_auth = expected_auth.clone();
                tokio::spawn(async move {
                    let Ok(mut client) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let Some(head) = read_http_head(&mut client).await else {
                        return;
                    };
                    let mut lines = head.lines();
                    let req_line = lines.next().unwrap_or_default();
                    let mut parts = req_line.split_whitespace();
                    let method = parts.next().unwrap_or_default();
                    let target = parts.next().unwrap_or_default().to_owned();
                    let proxy_auth = lines.find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("proxy-authorization")
                            .then(|| value.trim().to_owned())
                    });
                    records.lock().unwrap().push(HttpConnectRecord {
                        target,
                        proxy_auth: proxy_auth.clone(),
                    });
                    let expected = format!(
                        "Basic {}",
                        STANDARD.encode(format!("{}:{}", expected_auth.0, expected_auth.1))
                    );
                    if method != "CONNECT" || proxy_auth.as_deref() != Some(expected.as_str()) {
                        let _ = client
                            .write_all(
                                b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n",
                            )
                            .await;
                        return;
                    }
                    let Ok(mut server) = TcpStream::connect(upstream).await else {
                        let _ = client
                            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                            .await;
                        return;
                    };
                    if client
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .await
                        .is_err()
                    {
                        return;
                    }
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                });
            }
        });
        HttpProxyServer {
            port,
            records,
            task,
        }
    }

    #[tokio::test]
    async fn https_tls_proxy_preserves_outer_tls_and_sends_connect_auth_inside_tls() {
        use mailx_core::updater::SystemProxySnapshot;

        let origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let proxy =
            spawn_tls_http_connect_proxy(origin.addr, ("tlsuser".into(), "tlspass".into())).await;
        let snapshot = SystemProxySnapshot::test_env_and_windows_snapshot(
            Some(&format!("https://tlsuser:tlspass@127.0.0.1:{}", proxy.port)),
            None,
            None,
            None,
            None,
            None,
        );
        let endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            origin.addr.port()
        );
        let updater = test_updater(
            &endpoint,
            UpdaterRouteSlot::new(UpdaterRoute::System(snapshot)),
        );
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);

        let expected_auth = format!("Basic {}", STANDARD.encode("tlsuser:tlspass"));
        let records = proxy.records.lock().unwrap().clone();
        assert!(records.len() >= 2, "{records:?}");
        assert!(
            records
                .iter()
                .all(|r| r.proxy_auth.as_deref() == Some(expected_auth.as_str())),
            "{records:?}"
        );
        let targets: Vec<&str> = records.iter().map(|r| r.target.as_str()).collect();
        assert!(
            targets.iter().any(|t| t.starts_with("release.mailx.test:")),
            "{targets:?}"
        );
        assert!(
            targets.iter().any(|t| t.starts_with("cdn.mailx.test:")),
            "{targets:?}"
        );
    }

    #[tokio::test]
    async fn socks_bridge_survives_slow_unauthenticated_flood_and_rebuilds_when_stopped() {
        let origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let socks = spawn_socks5_proxy(SocksProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: Some(("u".into(), "p".into())),
        })
        .await;
        let route_slot =
            UpdaterRouteSlot::new(custom_route(ProxyKind::Socks5, socks.port, "u", "p"));
        let endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            origin.addr.port()
        );
        let updater = test_updater(&endpoint, route_slot.clone());
        let update = updater.check().await.unwrap().unwrap();
        let first_port = route_slot.active_bridge_port().expect("bridge spawned");

        // Hold more than MAX_ACTIVE_CLIENTS slow unauthenticated sockets open.
        let mut slow_clients = Vec::new();
        for _ in 0..(socks_bridge::MAX_ACTIVE_CLIENTS + 8) {
            if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", first_port)).await {
                let _ = stream.write_all(b"CON").await;
                slow_clients.push(stream);
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);
        drop(slow_clients);

        // Simulate unexpected bridge exit and verify UpdaterRouteSlot detects !is_alive and rebuilds.
        route_slot.stop_bridges_for_test();
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(route_slot.active_bridge_port().is_none());
        let bytes_rebuilt = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes_rebuilt, PACKAGE_BYTES);
        let rebuilt_port = route_slot.active_bridge_port().expect("bridge rebuilt");
        assert_ne!(rebuilt_port, first_port);
    }

    #[tokio::test]
    async fn windows_https_socks5_slot_and_scoped_invalid_slot_work_end_to_end() {
        use mailx_core::updater::SystemProxySnapshot;

        // Windows `https=socks5://...` routes through SocksBridge with ATYP=0x03.
        let origin = spawn_origin("release.mailx.test", "cdn.mailx.test").await;
        let socks = spawn_socks5_proxy(SocksProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: None,
        })
        .await;
        let win_https_socks = SystemProxySnapshot::test_windows_snapshot(
            &format!("https=socks5://127.0.0.1:{}", socks.port),
            Some("cnb.cool"),
        );
        let endpoint = format!(
            "https://release.mailx.test:{}/latest.json",
            origin.addr.port()
        );
        let updater = test_updater(
            &endpoint,
            UpdaterRouteSlot::new(UpdaterRoute::System(win_https_socks)),
        );
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);
        let records = socks.records.lock().unwrap().clone();
        assert!(records.len() >= 2, "{records:?}");
        assert!(records.iter().all(|r| r.atyp == 0x03), "{records:?}");

        // Malformed `HTTP_PROXY` must not collaterally block HTTPS manifest or redirect.
        let http_proxy = spawn_http_connect_proxy(HttpProxyMode::Accept {
            upstream: origin.addr,
            expected_auth: None,
        })
        .await;
        let bad_http_env = SystemProxySnapshot::test_env_and_windows_snapshot(
            None,
            Some("invalid://broken"),
            None,
            None,
            Some(&format!("https=127.0.0.1:{}", http_proxy.port)),
            None,
        );
        let updater = test_updater(
            &endpoint,
            UpdaterRouteSlot::new(UpdaterRoute::System(bad_http_env)),
        );
        let update = updater.check().await.unwrap().unwrap();
        let bytes = update.download(|_, _| {}, || {}).await.unwrap();
        assert_eq!(bytes, PACKAGE_BYTES);
        assert!(http_proxy.records.lock().unwrap().len() >= 2);

        // Malformed `HTTPS_PROXY` blocks non-bypassed redirect while allowing NO_PROXY/loopback manifest.
        let bypass_origin = spawn_origin("localhost", "cdn.mailx.test").await;
        let bypass_endpoint = format!(
            "https://localhost:{}/latest.json",
            bypass_origin.addr.port()
        );
        let all_proxy = spawn_http_connect_proxy(HttpProxyMode::Accept {
            upstream: bypass_origin.addr,
            expected_auth: None,
        })
        .await;
        let partial_bypass = SystemProxySnapshot::test_env_and_windows_snapshot(
            Some("invalid://broken"),
            None,
            Some(&format!("http://127.0.0.1:{}", all_proxy.port)),
            Some("localhost"),
            None,
            None,
        );
        let updater = test_updater(
            &bypass_endpoint,
            UpdaterRouteSlot::new(UpdaterRoute::System(partial_bypass)),
        );
        let update = updater.check().await.unwrap().unwrap();
        assert!(update.download(|_, _| {}, || {}).await.is_err());
        assert!(
            all_proxy.records.lock().unwrap().is_empty(),
            "blocked HTTPS_PROXY must never fall through to ALL_PROXY"
        );
    }

    #[tokio::test]
    async fn scheduler_race_during_route_change_completes_manual_recheck_without_deadlock() {
        let alt_proxy = custom_route(ProxyKind::HttpConnect, 7890, "", "");
        for (target_route, expect_available) in
            [(UpdaterRoute::Blocked, false), (alt_proxy.clone(), true)]
        {
            // Test both orderings:
            // (a) scheduler wakes before manual task resumes from cancel_rx (original P1-1 race)
            // (b) manual task pauses in sync_route while scheduler races ahead and finishes first
            for pause_manual_in_sync in [false, true] {
                let start = Instant::now();
                let state = UpdaterState::default();
                {
                    let mut inner = state.lock();
                    inner.schedule = Some(CheckSchedule::new(start));
                    inner.resolved_route = Some(UpdaterRoute::Direct);
                }

                let check_calls = Arc::new(AtomicUsize::new(0));
                let first_entered = Arc::new(tokio::sync::Notify::new());
                let sched_parked = Arc::new(tokio::sync::Notify::new());
                let sync_entered = Arc::new(tokio::sync::Notify::new());
                let allow_manual_sync = Arc::new(tokio::sync::Notify::new());
                let scheduler_runs = Arc::new(AtomicUsize::new(0));

                let manual_state = state.clone();
                let manual_calls = check_calls.clone();
                let first_entered_tx = first_entered.clone();
                let sync_entered_tx = sync_entered.clone();
                let allow_manual_sync_rx = allow_manual_sync.clone();
                let target_route_manual = target_route.clone();
                let manual_task = tokio::spawn(async move {
                    run_check_with(
                        &manual_state,
                        true,
                        false,
                        || false,
                        || {
                            let calls = manual_calls.load(Ordering::SeqCst);
                            let sync_entered_tx = sync_entered_tx.clone();
                            let allow_manual_sync_rx = allow_manual_sync_rx.clone();
                            let route = if calls == 0 {
                                UpdaterRoute::Direct
                            } else {
                                target_route_manual.clone()
                            };
                            async move {
                                if calls > 0 && pause_manual_in_sync {
                                    sync_entered_tx.notify_one();
                                    allow_manual_sync_rx.notified().await;
                                }
                                route
                            }
                        },
                        |_source| {
                            let call = manual_calls.fetch_add(1, Ordering::SeqCst);
                            let first_entered_tx = first_entered_tx.clone();
                            async move {
                                if call == 0 {
                                    first_entered_tx.notify_one();
                                    std::future::pending::<Result<Option<Update>, ()>>().await
                                } else {
                                    Ok(Some(update()))
                                }
                            }
                        },
                        |_| async { None },
                        || {},
                    )
                    .await;
                    wait_for_pending_check(&manual_state, || false).await;
                    manual_state.snapshot()
                });

                // Wait until the manual check is suspended in-flight.
                tokio::time::timeout(Duration::from_secs(3), first_entered.notified())
                    .await
                    .expect("manual check did not enter first attempt");

                // Mirror `start_scheduler`: wait on `notify`, observe `recheck_requested`
                // without clearing it, and invoke `run_check_with(..., false, true, ...)`.
                let sched_state = state.clone();
                let sched_runs = scheduler_runs.clone();
                let sched_route = target_route.clone();
                let sched_parked_tx = sched_parked.clone();
                let sched_task = tokio::spawn(async move {
                    for _ in 0..3 {
                        let recheck = sched_state.lock().recheck_requested;
                        if !recheck {
                            let notified = sched_state.notify.notified();
                            let mut notified = pin!(notified);
                            notified.as_mut().enable();
                            sched_parked_tx.notify_one();
                            notified.await;
                        }
                        if !sched_state.lock().recheck_requested {
                            continue;
                        }
                        sched_runs.fetch_add(1, Ordering::SeqCst);
                        let route = sched_route.clone();
                        run_check_with(
                            &sched_state,
                            false,
                            true,
                            || false,
                            || {
                                let route = route.clone();
                                async move { route }
                            },
                            |_source| async { Ok(Some(update())) },
                            |_| async { None },
                            || {},
                        )
                        .await;
                        if let Some(schedule) = &mut sched_state.lock().schedule {
                            schedule.advance_if_due(Instant::now());
                        }
                        if !sched_state.lock().recheck_requested {
                            break;
                        }
                    }
                });

                tokio::time::timeout(Duration::from_secs(3), sched_parked.notified())
                    .await
                    .expect("scheduler did not park on notify");

                let plan = state
                    .lock()
                    .apply_updater_route(target_route.clone(), Instant::now());
                assert!(plan.notify_scheduler);
                if pause_manual_in_sync {
                    tokio::time::timeout(Duration::from_secs(3), sync_entered.notified())
                        .await
                        .expect("manual check did not enter second sync_route");
                }
                state.notify.notify_one();

                if pause_manual_in_sync {
                    tokio::time::timeout(Duration::from_secs(5), sched_task)
                        .await
                        .expect("scheduler task timed out")
                        .unwrap();
                    allow_manual_sync.notify_one();
                }

                let final_state = tokio::time::timeout(Duration::from_secs(5), manual_task)
                    .await
                    .expect("manual check deadlocked in Checking")
                    .unwrap();
                if expect_available {
                    assert!(
                        matches!(final_state, UpdateState::Available { ref version, .. } if version == "2.0.0"),
                        "expected Available after recheck (pause={pause_manual_in_sync}), got {final_state:?}"
                    );
                } else {
                    assert!(
                        matches!(
                            final_state,
                            UpdateState::Failed {
                                stage: FailureStage::Check,
                                version: None,
                                details: None,
                            }
                        ),
                        "expected Failed(Check) after Blocked recheck (pause={pause_manual_in_sync}), got {final_state:?}"
                    );
                }
                if !pause_manual_in_sync {
                    // Let the scheduler settle and verify it never busy-spins after manual won.
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    assert!(scheduler_runs.load(Ordering::SeqCst) <= 1);
                } else {
                    assert_eq!(scheduler_runs.load(Ordering::SeqCst), 1);
                }
                let inner = state.lock();
                assert!(!inner.checking);
                assert!(!inner.recheck_requested);
            }
        }

        // Quitting during an orphaned Checking state restores `pre_check_state` and clears recheck.
        let mut orphaned = available();
        orphaned.checking = false;
        orphaned.recheck_requested = true;
        orphaned.check_manual = true;
        orphaned.pre_check_state = Some(orphaned.state());
        orphaned.state = Some(UpdateState::Checking);
        assert!(!orphaned.prepare_check_attempt(false, true));
        assert!(!orphaned.recheck_requested);
        assert!(!orphaned.check_manual);
        assert!(matches!(
            orphaned.state(),
            UpdateState::Available { ref version, .. } if version == "2.0.0"
        ));
    }
}
