//! Keep WebView wheel deltas for movement. A native end event applies the previewed action on lift.
use tauri::WebviewWindow;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
pub(crate) use linux::attach;
#[cfg(target_os = "windows")]
pub(crate) use windows::attach;

// AppKit supplies displacement too. Other hosts keep distance in the WebView's CSS pixels.
fn notify(window: &WebviewWindow, phase: &str, displacement: Option<f64>) {
    let dx = displacement.map_or_else(|| "undefined".to_owned(), |x| x.to_string());
    let _ = window.eval(format!(
        "window.dispatchEvent(new CustomEvent('mailx:trackpad-phase',{{detail:{{phase:'{phase}',dx:{dx}}}}}))"
    ));
}
