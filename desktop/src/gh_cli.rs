//! Desktop-only GitHub CLI (`gh`) token resolver for E2EE sync.
//!
//! Fetches an in-memory OAuth token from the user's existing `gh auth login`
//! session (`gh auth token --hostname <host>`) without ever persisting the token
//! in MailX's keychain or database. Network requests still travel through
//! `mailx-core`'s `SyncHttpRequest` and configured `NetRoute`.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mailx_core::error::{AppError, ErrorCode};
use mailx_core::secrets::SecretValue;

const GH_CLI_TIMEOUT: Duration = Duration::from_secs(3);

fn is_valid_hostname(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

fn candidate_gh_paths() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("gh")];

    #[cfg(target_os = "macos")]
    {
        paths.push(PathBuf::from("/opt/homebrew/bin/gh"));
        paths.push(PathBuf::from("/usr/local/bin/gh"));
        if let Ok(home) = std::env::var("HOME") {
            paths.push(PathBuf::from(home).join(".local/bin/gh"));
        }
    }

    #[cfg(target_os = "linux")]
    {
        paths.push(PathBuf::from("/usr/bin/gh"));
        paths.push(PathBuf::from("/usr/local/bin/gh"));
        paths.push(PathBuf::from("/snap/bin/gh"));
        paths.push(PathBuf::from("/home/linuxbrew/.linuxbrew/bin/gh"));
        if let Ok(home) = std::env::var("HOME") {
            paths.push(PathBuf::from(home).join(".local/bin/gh"));
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(pf) = std::env::var("ProgramFiles") {
            paths.push(PathBuf::from(pf).join("GitHub CLI").join("gh.exe"));
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            paths.push(
                PathBuf::from(local)
                    .join("Programs")
                    .join("GitHub CLI")
                    .join("gh.exe"),
            );
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            paths.push(
                PathBuf::from(profile)
                    .join("scoop")
                    .join("shims")
                    .join("gh.exe"),
            );
        }
    }

    paths
}

pub fn resolve_github_cli_token(hostname: &str) -> Result<SecretValue, AppError> {
    let host = hostname.trim().to_ascii_lowercase();
    if !is_valid_hostname(&host) {
        return Err(AppError::new(ErrorCode::SyncAuthFailed));
    }

    for bin in candidate_gh_paths() {
        let mut cmd = Command::new(&bin);
        cmd.args(["auth", "token", "--hostname", &host])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1");

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(AppError::new(ErrorCode::SyncAuthFailed)),
        };

        let mut stdout = child.stdout.take();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = String::new();
            if let Some(mut reader) = stdout.take() {
                use std::io::Read;
                let _ = reader.read_to_string(&mut buf);
            }
            let _ = tx.send(buf);
        });

        let deadline = Instant::now() + GH_CLI_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break None,
            }
        };

        let Some(status) = status else {
            return Err(AppError::new(ErrorCode::SyncTimeout));
        };
        if !status.success() {
            return Err(AppError::new(ErrorCode::SyncAuthFailed));
        }
        let raw = rx
            .recv_timeout(Duration::from_millis(500))
            .unwrap_or_default();
        let token = raw.trim();
        if token.is_empty() || token.chars().any(char::is_whitespace) {
            return Err(AppError::new(ErrorCode::SyncAuthFailed));
        }
        return Ok(SecretValue::new(token.to_owned()));
    }

    Err(AppError::new(ErrorCode::SyncAuthFailed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostname_validation_rejects_option_injection_and_spaces() {
        assert!(is_valid_hostname("github.com"));
        assert!(is_valid_hostname("ghe.internal.example.com"));
        assert!(!is_valid_hostname(""));
        assert!(!is_valid_hostname("--help"));
        assert!(!is_valid_hostname("github.com --bad"));
        assert!(!is_valid_hostname("github.com/api"));
    }
}
