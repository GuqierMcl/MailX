//! `mailx-server` entrypoint: subcommand parsing, signal handling and listener
//! binding. The HTTP surface, authentication and instance lifecycle live in the
//! library target so they can be exercised by `tests/`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use mailx_server::config::ServerConfig;
use mailx_server::instance::InitOwnerOutcome;
use mailx_server::state::{AppState, PreparedApp};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout_at};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("healthcheck") => run_healthcheck(),
        Some("init-owner") => run_init_owner(&args[1..]),
        Some("reset-owner") => run_reset_owner(&args[1..]),
        Some("recover-access") => run_recover_access(&args[1..]),
        Some("serve") if args.len() > 1 => {
            eprintln!(
                "serve takes no arguments. Set MAILX_DATA_DIR or MAILX_DATA_DIR_FILE to select the data directory."
            );
            ExitCode::from(2)
        }
        Some("serve") | None => run_server(),
        Some("--help" | "-h") => {
            print_usage();
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("Unknown subcommand '{other}'.");
            print_usage();
            ExitCode::from(2)
        }
    }
}

fn print_usage() {
    eprintln!(
        "Usage:
  mailx-server [serve]
  mailx-server healthcheck
  mailx-server init-owner [--data-dir <DIR>] --email <EMAIL> [--display-name <NAME>] [--password-file <FILE>] [--public-origin <ORIGIN>] [--trusted-proxy <IP_OR_CIDR>...]
  mailx-server reset-owner [--data-dir <DIR>] --email <EMAIL>
  mailx-server recover-access [--data-dir <DIR>] --origin http://127.0.0.1:<PORT>

Set MAILX_DATA_DIR_FILE or MAILX_DATA_DIR for serve. Maintenance commands prefer --data-dir.
init-owner exits with 0 on creation, 3 for a verified instance with the same owner email,
1 on failure (including a different owner email) and 2 for invalid arguments."
    );
}

fn run_healthcheck() -> ExitCode {
    let Ok(addr) = ServerConfig::healthcheck_addr() else {
        return ExitCode::FAILURE;
    };

    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(3)) else {
        return ExitCode::FAILURE;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let req = format!("GET /api/v1/healthz HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return ExitCode::FAILURE;
    }
    let mut resp = String::new();
    if stream.read_to_string(&mut resp).is_err() {
        return ExitCode::FAILURE;
    }
    if resp.starts_with("HTTP/1.1 200") || resp.starts_with("HTTP/1.0 200") {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run_recover_access(args: &[String]) -> ExitCode {
    let mut data_dir = None;
    let mut origin = None;
    for pair in args.chunks(2) {
        match pair {
            [flag, value]
                if flag == "--data-dir"
                    && data_dir.is_none()
                    && !value.trim().is_empty()
                    && !value.starts_with("--") =>
            {
                data_dir = Some(PathBuf::from(value))
            }
            [flag, value] if flag == "--origin" && origin.is_none() => {
                origin = Some(value.as_str())
            }
            _ => {
                print_usage();
                return ExitCode::from(2);
            }
        }
    }
    let Some(origin) = origin else {
        print_usage();
        return ExitCode::from(2);
    };
    match mailx_server::instance::recover_access(data_dir.as_deref(), origin) {
        Ok(()) => {
            eprintln!(
                "Access restored to {origin}. Restart and sign in locally to confirm the new site. Remote MCP is disabled. Verify OIDC again before using it."
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("recover-access failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_reset_owner(args: &[String]) -> ExitCode {
    let mut data_dir = None;
    let mut email = None;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let Some(value) = args
            .next()
            .filter(|v| !v.trim().is_empty() && !v.starts_with("--"))
        else {
            print_usage();
            return ExitCode::from(2);
        };
        match flag.as_str() {
            "--data-dir" if data_dir.is_none() => data_dir = Some(PathBuf::from(value)),
            "--email" if email.is_none() => email = Some(value.as_str()),
            _ => {
                print_usage();
                return ExitCode::from(2);
            }
        }
    }
    let Some(addr) = email else {
        eprintln!("--email <EMAIL> is required.");
        return ExitCode::from(2);
    };

    match mailx_server::instance::reset_owner(data_dir.as_deref(), addr) {
        Ok((temp_password, totp_secret, otpauth_uri, recovery_codes)) => {
            println!("Owner reset completed for {addr}.");
            println!("All previous web sessions have been revoked.");
            println!(
                "Sign in locally, change the temporary password and verify any OIDC binding again."
            );
            println!(
                "External OIDC MCP is disabled. Review personal tokens and built-in OAuth grants."
            );
            println!("Temporary Password: {temp_password}");
            println!("TOTP Secret (Base32): {totp_secret}");
            println!("TOTP URI: {otpauth_uri}");
            println!("Recovery Codes (save once):");
            for code in recovery_codes {
                println!("  - {code}");
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("reset-owner failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn parse_init_owner_args(
    args: &[String],
) -> Result<mailx_server::instance::InitOwnerOptions, &'static str> {
    let mut data_dir = None;
    let mut email = None;
    let mut display_name = None;
    let mut password_file = None;
    let mut public_origin = None;
    let mut trusted_proxies = Vec::new();

    let mut iter = args.iter();
    while let Some(flag) = iter.next() {
        let Some(value) = iter
            .next()
            .filter(|v| !v.trim().is_empty() && !v.starts_with("--"))
        else {
            return Err("invalid argument pair");
        };
        match flag.as_str() {
            "--data-dir" if data_dir.is_none() => data_dir = Some(PathBuf::from(value)),
            "--email" if email.is_none() => email = Some(value.clone()),
            "--display-name" if display_name.is_none() => display_name = Some(value.clone()),
            "--password-file" if password_file.is_none() => {
                password_file = Some(PathBuf::from(value))
            }
            "--public-origin" if public_origin.is_none() => public_origin = Some(value.clone()),
            "--trusted-proxy" => trusted_proxies.push(value.clone()),
            _ => return Err("unexpected or duplicate flag"),
        }
    }
    let Some(email) = email else {
        return Err("--email <EMAIL> is required.");
    };
    Ok(mailx_server::instance::InitOwnerOptions {
        data_dir,
        email,
        display_name,
        password_file,
        public_origin,
        trusted_proxies,
    })
}

fn run_init_owner(args: &[String]) -> ExitCode {
    let options = match parse_init_owner_args(args) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("{msg}");
            print_usage();
            return ExitCode::from(2);
        }
    };
    match mailx_server::instance::init_owner(options, prepare_volume) {
        Ok(InitOwnerOutcome::AlreadyRegistered) => {
            eprintln!("Owner is already registered with this email. No changes made.");
            ExitCode::from(3)
        }
        Ok(InitOwnerOutcome::Created {
            email,
            initial_password,
        }) => {
            println!("Owner initialized for {email}.");
            println!(
                "Two-factor authentication is disabled by default. Change the initial password and enable TOTP in Account & Security after signing in."
            );
            if let Some(password) = initial_password {
                println!("Initial Password (printed once): {}", password.as_str());
            }
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("init-owner failed: {err}");
            ExitCode::FAILURE
        }
    }
}

// The Docker entrypoint execs this process as the target user. Its short-lived
// child reads just the validated directory on a private pipe. Waiting for its
// exit acknowledges preparation and reaps it even when the server is PID 1.
#[cfg(target_os = "linux")]
fn prepare_volume(data_dir: &Path) -> Result<(), String> {
    use rustix::process::{Pid, WaitOptions, waitpid};
    use std::os::unix::fs::FileTypeExt;

    let Some(pid) = std::env::var_os("_MAILX_VOLUME_HELPER_PID") else {
        return Ok(());
    };
    let pid = pid
        .to_str()
        .and_then(|value| value.parse::<i32>().ok())
        .filter(|value| *value > 0)
        .and_then(Pid::from_raw)
        .ok_or("Invalid volume helper PID")?;
    let path = std::path::absolute(data_dir).map_err(|e| e.to_string())?;
    let path = path
        .to_str()
        .filter(|value| !value.chars().any(char::is_control))
        .ok_or("Invalid volume path")?;
    if !std::fs::metadata("/proc/self/fd/3").is_ok_and(|meta| meta.file_type().is_fifo()) {
        return Err("Invalid volume helper pipe".into());
    }
    // The inherited writer works after gosu, but reopening the root-owned
    // pipe via /proc would fail. Let the shell duplicate fd 3 without unsafe
    // raw-fd access. The validated path is a positional argument, never code.
    let sent = std::process::Command::new("/bin/sh")
        .env_clear()
        .args(["-c", r#"printf '%s\n' "$1" >&3"#, "mailx-volume", path])
        .status()
        .map_err(|e| format!("Cannot request volume preparation: {e}"))?;
    if !sent.success() {
        return Err("Cannot request volume preparation".into());
    }
    match rustix::io::retry_on_intr(|| waitpid(Some(pid), WaitOptions::empty())) {
        Ok(Some((_, status))) if status.exit_status() == Some(0) => Ok(()),
        _ => Err("Container volume preparation failed".into()),
    }
}

#[cfg(not(target_os = "linux"))]
fn prepare_volume(_: &Path) -> Result<(), String> {
    Ok(())
}

// Reserve the last second for Tokio within Docker's default ten-second stop window.
const HTTP_DRAIN: Duration = Duration::from_secs(2);
const SHUTDOWN_LIMIT: Duration = Duration::from_secs(8);
const RUNTIME_LIMIT: Duration = Duration::from_secs(1);

fn run_server() -> ExitCode {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(err) => {
            eprintln!("[mailx-server] failed to initialize Tokio runtime: {err}");
            return ExitCode::FAILURE;
        }
    };

    let result = rt.block_on(async {
        let signal = match install_shutdown_signal() {
            Ok(signal) => signal,
            Err(err) => {
                eprintln!("[mailx-server] failed to install shutdown handlers: {err}");
                return ExitCode::FAILURE;
            }
        };
        tokio::pin!(signal);
        let config = tokio::select! {
            biased;
            _ = &mut signal => return ExitCode::SUCCESS,
            result = tokio::task::spawn_blocking(|| {
                let config = ServerConfig::from_env()?;
                prepare_volume(&config.data_dir)?;
                Ok::<_, String>(config)
            }) => match result {
                Ok(Ok(config)) => config,
                Ok(Err(err)) => {
                    eprintln!("[mailx-server] configuration error (fail-closed): {err}");
                    return ExitCode::FAILURE;
                }
                Err(_) => {
                    eprintln!("[mailx-server] failed to load configuration");
                    return ExitCode::FAILURE;
                }
            }
        };
        let main_listener = match TcpListener::bind(config.bind_addr).await {
            Ok(l) => l,
            Err(err) => {
                eprintln!(
                    "[mailx-server] failed to bind main listener {}: {err}",
                    config.bind_addr
                );
                return ExitCode::FAILURE;
            }
        };
        let main_local = main_listener
            .local_addr()
            .unwrap_or(config.bind_addr);

        let body_listener = if config.separate_body_listener {
            match TcpListener::bind(config.body_bind_addr).await {
                Ok(l) => Some(l),
                Err(err) => {
                    eprintln!(
                        "[mailx-server] failed to bind body sandbox listener {}: {err}",
                        config.body_bind_addr
                    );
                    return ExitCode::FAILURE;
                }
            }
        } else {
            None
        };

        let opening = tokio::task::spawn_blocking(move || AppState::prepare(config));
        let state = match start_or_shutdown(opening, &mut signal).await {
            Ok(Some(state)) => state,
            Ok(None) => return ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("[mailx-server] startup failed: {err}");
                return ExitCode::FAILURE;
            }
        };

        let origin = state.public_origin();
        let site = if origin.is_empty() { "auto" } else { &origin };
        if let Some(ref listener) = body_listener {
            let body_local = listener.local_addr().unwrap_or(state.config.body_bind_addr);
            eprintln!(
                "[mailx-server] listening: main_bind={main_local} body_bind={body_local} public_origin={} body_origin={}",
                site,
                state.config.body_origin,
            );
        } else {
            eprintln!(
                "[mailx-server] listening: main_bind={main_local} body_mode=same-port-opaque-sandbox public_origin={}",
                site,
            );
        }

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut main_rx = shutdown_rx.clone();
        // One check shortly after startup, then hourly; disabled checks do nothing.
        let updater_task = state.updater.spawn_scheduler(shutdown_rx.clone());
        let history_task = tokio::spawn(maintain_login_history(
            Arc::clone(&state), shutdown_rx.clone(), Duration::from_secs(3600),
        ));

        let main_app = mailx_server::api::router(Arc::clone(&state))
            .into_make_service_with_connect_info::<SocketAddr>();

        let main_task = tokio::spawn(async move {
            axum::serve(main_listener, main_app)
                .with_graceful_shutdown(async move {
                    let _ = main_rx.changed().await;
                })
                .await
        });

        let body_task = body_listener.map(|listener| {
            let mut body_rx = shutdown_rx.clone();
            let body_app = mailx_server::body_server::router(Arc::clone(&state));
            tokio::spawn(async move {
                axum::serve(listener, body_app)
                    .with_graceful_shutdown(async move {
                        let _ = body_rx.changed().await;
                    })
                    .await
            })
        });

        signal.await;
        let stopping = Instant::now();
        state.begin_shutdown();
        let _ = shutdown_tx.send(true);
        eprintln!(
            "[mailx-server] shutdown signal received; draining HTTP servers and mailbox runtime..."
        );
        // A release manifest request should not delay shutting down the mailbox.
        updater_task.abort();

        wait_for_drain(stopping + SHUTDOWN_LIMIT, async move {
            let http = timeout_at(stopping + HTTP_DRAIN, async {
                let main_ok = matches!(main_task.await, Ok(Ok(())));
                let body_ok = match body_task {
                    Some(task) => matches!(task.await, Ok(Ok(()))),
                    None => true,
                };
                main_ok && body_ok
            })
            .await;
            if http.is_err() {
                eprintln!("[mailx-server] HTTP shutdown deadline reached");
            }
            let mailbox = state.shutdown().await;
            let history = history_task.await.is_ok();
            matches!(http, Ok(true)) && mailbox && history
        })
    });
    // Dropping Runtime would wait indefinitely for an in-flight spawn_blocking.
    rt.shutdown_timeout(RUNTIME_LIMIT);
    result
}

async fn maintain_login_history(
    state: Arc<AppState>,
    mut shutdown: watch::Receiver<bool>,
    period: Duration,
) {
    // Opening the instance already prunes once. Keep retention independent
    // of both mailbox startup and the presence of authenticated traffic.
    loop {
        tokio::select! {
            biased;
            _ = shutdown.changed() => break,
            _ = tokio::time::sleep(period) => {
                if state.run_auth(|auth| auth.prune_login_history()).await.is_err() {
                    eprintln!("[mailx-server:auth] history cleanup failed");
                }
            }
        }
    }
}

// Only the process main thread waits here. A blocked worker or a synchronous
// destructor in the drain must not prevent the process deadline from firing.
fn wait_for_drain(
    deadline: Instant,
    drain: impl Future<Output = bool> + Send + 'static,
) -> ExitCode {
    let (done, result) = std::sync::mpsc::channel();
    tokio::spawn(async move {
        let _ = done.send(drain.await);
    });
    match result.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(true) => {
            eprintln!("[mailx-server] graceful shutdown complete.");
            ExitCode::SUCCESS
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            eprintln!("[mailx-server] shutdown deadline reached while draining pending work");
            ExitCode::FAILURE
        }
        _ => {
            eprintln!("[mailx-server] shutdown incomplete");
            ExitCode::FAILURE
        }
    }
}

async fn start_or_shutdown(
    mut opening: JoinHandle<Result<PreparedApp, String>>,
    signal: impl Future<Output = ()>,
) -> Result<Option<Arc<AppState>>, String> {
    let (result, interrupted) = tokio::select! {
        biased;
        _ = signal => {
            // A blocking open may already be writing the instance. Let it settle,
            // but never start its mailbox, even if both futures are ready.
            let deadline = Instant::now() + SHUTDOWN_LIMIT;
            eprintln!("[mailx-server] shutdown signal received during instance initialization");
            let result = timeout_at(deadline, opening).await
                .map_err(|_| "shutdown deadline reached during initialization")?;
            (result, true)
        }
        result = &mut opening => (result, false),
    };
    let app = result.map_err(|_| "instance initialization failed")??;
    if interrupted {
        return Ok(None);
    }
    Ok(Some(app.start()))
}

#[cfg(any(unix, windows))]
fn install_shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    #[cfg(unix)]
    let (mut interrupt, mut terminate) = {
        use tokio::signal::unix::{SignalKind, signal};
        (
            signal(SignalKind::interrupt())?,
            signal(SignalKind::terminate())?,
        )
    };
    #[cfg(windows)]
    let (mut interrupt, mut terminate) = {
        use tokio::signal::windows::{ctrl_break, ctrl_c};
        (ctrl_c()?, ctrl_break()?)
    };
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

#[cfg(not(any(unix, windows)))]
fn install_shutdown_signal() -> std::io::Result<impl Future<Output = ()>> {
    Ok(async {
        let _ = tokio::signal::ctrl_c().await;
    })
}

#[cfg(test)]
mod test_support;

#[cfg(test)]
mod tests {
    use super::*;

    fn config(data: &tempfile::TempDir) -> ServerConfig {
        ServerConfig::from_lookup(|name| {
            (name == "MAILX_DATA_DIR").then(|| data.path().to_string_lossy().into_owned())
        })
        .unwrap()
    }

    #[tokio::test]
    async fn retention_runs_without_a_browser_or_registered_owner() {
        let data = crate::test_support::instance_dir();
        let state = AppState::new(config(&data)).unwrap();
        let db = rusqlite::Connection::open(data.path().join("auth/instance.sqlite3")).unwrap();
        db.execute_batch(
            "INSERT INTO web_login_failure_buckets(window, ip, method, reason, first_at, last_at, attempts)
             VALUES (0, '192.0.2.1', 'local', 'credentials', 1, 1, 1),
                    (1, '192.0.2.2', 'local', 'credentials', unixepoch(), unixepoch(), 1);
             INSERT INTO audit_log(action, detail_json, created_at) VALUES ('local_login', '{}', 1);"
        ).unwrap();
        let (stop, receiver) = watch::channel(false);
        let task = tokio::spawn(maintain_login_history(
            state,
            receiver,
            Duration::from_millis(10),
        ));
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let done: bool = db
                    .query_row(
                        "SELECT (SELECT count(*) FROM web_login_failure_buckets) = 1
                     AND EXISTS (SELECT 1 FROM web_login_failure_buckets WHERE ip='192.0.2.2')
                     AND NOT EXISTS (SELECT 1 FROM audit_log WHERE created_at=1)",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                if done {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        stop.send(true).unwrap();
        task.await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shutdown_deadline_includes_a_blocked_worker() {
        let (release, blocked) = std::sync::mpsc::channel();
        let result = wait_for_drain(Instant::now() + Duration::from_millis(50), async move {
            blocked.recv_timeout(Duration::from_secs(5)).is_err()
        });
        release
            .send(())
            .expect("deadline returned before the worker");
        assert_eq!(result, ExitCode::FAILURE);
    }

    #[tokio::test]
    async fn shutdown_during_initialization_waits_for_disk_and_discards_the_instance() {
        let data = crate::test_support::instance_dir();
        let config = config(&data);
        let (release, blocked) = std::sync::mpsc::channel();
        let opening = tokio::task::spawn_blocking(move || {
            blocked.recv_timeout(Duration::from_secs(5)).unwrap();
            AppState::prepare(config)
        });
        let startup = start_or_shutdown(opening, std::future::ready(()));
        tokio::pin!(startup);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), &mut startup)
                .await
                .is_err()
        );
        release.send(()).unwrap();
        assert!(startup.await.unwrap().is_none());
        assert!(data.path().join("auth/instance.sqlite3").is_file());
    }

    #[tokio::test]
    async fn shutdown_takes_precedence_when_initialization_is_already_complete() {
        let data = crate::test_support::instance_dir();
        let config = config(&data);
        let opening = tokio::task::spawn_blocking(move || AppState::prepare(config));
        while !opening.is_finished() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let state = start_or_shutdown(opening, std::future::ready(()))
            .await
            .unwrap();
        assert!(state.is_none());
    }
}
