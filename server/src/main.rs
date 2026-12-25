//! `mailx-server` entrypoint: subcommand parsing, signal handling and listener
//! binding. The HTTP surface, authentication and tenant lifecycle live in the
//! library target so they can be exercised by `tests/`.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use mailx_server::auth::AuthStore;
use mailx_server::config::ServerConfig;
use mailx_server::state::AppState;
use tokio::net::TcpListener;
use tokio::sync::watch;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("healthcheck") => run_healthcheck(),
        Some("reset-local-admin") => run_reset_local_admin(&args[1..]),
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
  mailx-server reset-local-admin --data-dir <DIR> --email <EMAIL>"
    );
}

fn run_healthcheck() -> ExitCode {
    let bind_raw = std::env::var("MAILX_BIND").unwrap_or_else(|_| "127.0.0.1:8080".to_owned());
    let port = bind_raw
        .rsplit_once(':')
        .and_then(|(_, p)| p.trim().parse::<u16>().ok())
        .unwrap_or(8080);
    let addr = SocketAddr::from(([127, 0, 0, 1], port));

    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(3)) else {
        return ExitCode::FAILURE;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let req = format!(
        "GET /api/v1/healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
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

fn run_reset_local_admin(args: &[String]) -> ExitCode {
    let mut data_dir: Option<PathBuf> = std::env::var("MAILX_DATA_DIR").ok().map(PathBuf::from);
    let mut email: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                i += 1;
                data_dir = args.get(i).map(PathBuf::from);
            }
            "--email" => {
                i += 1;
                email = args.get(i).cloned();
            }
            other => {
                eprintln!("Unknown flag '{other}' for reset-local-admin.");
                print_usage();
                return ExitCode::from(2);
            }
        }
        i += 1;
    }

    let Some(dir) = data_dir else {
        eprintln!("--data-dir <DIR> is required.");
        return ExitCode::from(2);
    };
    let Some(addr) = email else {
        eprintln!("--email <EMAIL> is required.");
        return ExitCode::from(2);
    };

    let master_key = match ServerConfig::resolve_master_key_for_cli(&dir) {
        Ok(key) => key,
        Err(err) => {
            eprintln!("reset-local-admin failed: {err}");
            return ExitCode::FAILURE;
        }
    };
    let issuer = match ServerConfig::resolve_brand_issuer_for_cli() {
        Ok(label) => label,
        Err(err) => {
            eprintln!("reset-local-admin failed: {err}");
            return ExitCode::FAILURE;
        }
    };
    match AuthStore::reset_local_admin_cli_with_key(&dir, &addr, &issuer, master_key.as_deref()) {
        Ok((temp_password, totp_secret, otpauth_uri, recovery_codes)) => {
            println!("Local administrator reset completed for {addr}.");
            println!("All previous web sessions for this administrator have been revoked.");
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
            eprintln!("reset-local-admin failed: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_server() -> ExitCode {
    let config = match ServerConfig::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("[mailx-server] configuration error (fail-closed): {err}");
            return ExitCode::FAILURE;
        }
    };

    mailx_core::set_outbound_policy(mailx_core::OutboundPolicy::Hosted {
        allow_private_outbound: config.allow_private_outbound,
        allowed_private_hosts: config.allowed_private_hosts.clone().into(),
        allow_custom_proxies: config.allow_custom_proxies,
    });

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

    rt.block_on(async move {
        let state = match AppState::new(config) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("[mailx-server] startup failed: {err}");
                return ExitCode::FAILURE;
            }
        };

        let main_listener = match TcpListener::bind(state.config.bind_addr).await {
            Ok(l) => l,
            Err(err) => {
                eprintln!(
                    "[mailx-server] failed to bind main listener {}: {err}",
                    state.config.bind_addr
                );
                return ExitCode::FAILURE;
            }
        };
        let main_local = main_listener
            .local_addr()
            .unwrap_or(state.config.bind_addr);

        let body_listener = if state.config.separate_body_listener {
            match TcpListener::bind(state.config.body_bind_addr).await {
                Ok(l) => Some(l),
                Err(err) => {
                    eprintln!(
                        "[mailx-server] failed to bind body sandbox listener {}: {err}",
                        state.config.body_bind_addr
                    );
                    return ExitCode::FAILURE;
                }
            }
        } else {
            None
        };

        if let Some(ref listener) = body_listener {
            let body_local = listener.local_addr().unwrap_or(state.config.body_bind_addr);
            eprintln!(
                "[mailx-server] ready: main_bind={main_local} body_bind={body_local} public_origin={} body_origin={} auth_mode={}",
                state.config.public_origin,
                state.config.body_origin,
                state.config.auth_mode.as_str()
            );
        } else {
            eprintln!(
                "[mailx-server] ready: main_bind={main_local} body_mode=same-port-opaque-sandbox public_origin={} auth_mode={}",
                if state.config.public_origin_explicit {
                    state.config.public_origin.as_str()
                } else {
                    "auto"
                },
                state.config.auth_mode.as_str()
            );
        }

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut main_rx = shutdown_rx.clone();
        // One check shortly after startup, then hourly; disabled checks do nothing.
        let updater_task = state.updater.spawn_scheduler(shutdown_rx.clone());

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

        wait_for_shutdown_signal().await;
        eprintln!(
            "[mailx-server] shutdown signal received; draining HTTP servers and tenant runtimes..."
        );
        let _ = shutdown_tx.send(true);
        // The updater task only holds the global notice; stop it immediately so
        // an in-flight check never eats into the tenant shutdown budget.
        updater_task.abort();

        let _ = tokio::time::timeout(Duration::from_secs(10), async {
            let _ = main_task.await;
            if let Some(task) = body_task {
                let _ = task.await;
            }
        })
        .await;

        state.tenants.shutdown_all().await;
        drop(state);
        eprintln!("[mailx-server] graceful shutdown complete.");
        ExitCode::SUCCESS
    })
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).expect("install SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
