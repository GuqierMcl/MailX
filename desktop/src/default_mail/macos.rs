use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use block2::RcBlock;
use mailx_core::{AppError, ErrorCode};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSProcessInfo, NSURL, ns_string};
use tauri::AppHandle;
use tokio::sync::oneshot;

use super::{Snapshot, failure};

const BUNDLE_IDENTIFIER: &str = "com.mailxapp.desktop";
const SET_TIMEOUT: Duration = Duration::from_secs(60);
const LAUNCH_SERVICES_SETTLE: Duration = Duration::from_millis(150);

fn is_available() -> bool {
    let version = NSProcessInfo::processInfo().operatingSystemVersion();
    if version.majorVersion < 12 {
        return false;
    }
    let Ok(executable) = std::env::current_exe() else {
        return false;
    };
    let text = executable.to_string_lossy();
    !executable.starts_with("/Volumes")
        && !text.contains("/AppTranslocation/")
        && text.contains(".app/")
}

fn read_is_default_on_main() -> bool {
    let Some(mailto_url) = NSURL::URLWithString(ns_string!("mailto:")) else {
        return false;
    };
    let workspace = NSWorkspace::sharedWorkspace();
    let Some(handler_url) = workspace.URLForApplicationToOpenURL(&mailto_url) else {
        return false;
    };
    if let Some(bundle) = NSBundle::bundleWithURL(&handler_url)
        && let Some(id) = bundle.bundleIdentifier()
        && id.to_string() == BUNDLE_IDENTIFIER
    {
        return true;
    }
    let current_url = NSBundle::mainBundle().bundleURL();
    let current_path = current_url
        .path()
        .map(|p| PathBuf::from(p.to_string()))
        .and_then(|p| dunce::canonicalize(p).ok());
    let handler_path = handler_url
        .path()
        .map(|p| PathBuf::from(p.to_string()))
        .and_then(|p| dunce::canonicalize(p).ok());
    current_path.is_some() && current_path == handler_path
}

async fn query_is_default(app: &AppHandle) -> Result<bool, AppError> {
    let (tx, rx) = oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(read_is_default_on_main());
    })
    .map_err(|_| failure())?;
    rx.await.map_err(|_| failure())
}

pub(super) async fn get_snapshot(app: AppHandle) -> Result<Snapshot, AppError> {
    if !is_available() {
        return Ok(Snapshot {
            is_default: false,
            available: false,
            opens_system_settings: false,
        });
    }
    let is_default = query_is_default(&app).await?;
    Ok(Snapshot {
        is_default,
        available: true,
        opens_system_settings: false,
    })
}

pub(super) async fn set_default(app: AppHandle) -> Result<Snapshot, AppError> {
    if !is_available() {
        return Err(AppError::new(ErrorCode::Unsupported));
    }
    let (tx, rx) = oneshot::channel::<bool>();
    let tx = Mutex::new(Some(tx));
    app.run_on_main_thread(move || {
        let bundle_url = NSBundle::mainBundle().bundleURL();
        let workspace = NSWorkspace::sharedWorkspace();
        let block = RcBlock::new(move |error: *mut NSError| {
            let succeeded = error.is_null();
            if let Ok(mut slot) = tx.lock()
                && let Some(sender) = slot.take()
            {
                let _ = sender.send(succeeded);
            }
        });
        workspace.setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
            &bundle_url,
            ns_string!("mailto"),
            Some(&block),
        );
    })
    .map_err(|_| failure())?;

    tokio::time::timeout(SET_TIMEOUT, rx)
        .await
        .map_err(|_| failure())?
        .map_err(|_| failure())?;

    // LaunchServices updates asynchronously after the confirmation dialog closes.
    tokio::time::sleep(LAUNCH_SERVICES_SETTLE).await;
    get_snapshot(app).await
}
