//! WebView 运行时兼容处理，包括 Linux 图形渲染选择和 Windows 子帧过滤能力检测。
#![cfg_attr(windows, allow(unsafe_code))]

#[cfg(any(target_os = "linux", test))]
const WEBKIT_DISABLE_DMABUF_ENV: &str = "WEBKIT_DISABLE_DMABUF_RENDERER";
#[cfg(any(target_os = "linux", test))]
const MANAGED_DMABUF_MARKER_ENV: &str = "MAILX_MANAGED_WEBKIT_DMABUF";

#[cfg(any(target_os = "linux", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompatibilityRendererAction {
    KeepEnvironment,
    EnableManaged,
    ClearManaged,
}

#[cfg(any(target_os = "linux", test))]
fn compatibility_renderer_action(
    enabled_in_settings: Option<bool>,
    is_set: impl Fn(&str) -> bool,
) -> CompatibilityRendererAction {
    let managed = is_set(MANAGED_DMABUF_MARKER_ENV);
    let other_override =
        is_set("WEBKIT_FORCE_DMABUF_RENDERER") || is_set("WEBKIT_DISABLE_COMPOSITING_MODE");
    let external_dmabuf = !managed && is_set(WEBKIT_DISABLE_DMABUF_ENV);
    if external_dmabuf || other_override {
        return if managed {
            CompatibilityRendererAction::ClearManaged
        } else {
            CompatibilityRendererAction::KeepEnvironment
        };
    }
    match enabled_in_settings {
        Some(true) => CompatibilityRendererAction::EnableManaged,
        Some(false) if managed => CompatibilityRendererAction::ClearManaged,
        Some(false) | None => CompatibilityRendererAction::KeepEnvironment,
    }
}

/// Applies or clears MailX's managed `WEBKIT_DISABLE_DMABUF_RENDERER` setting.
/// Must be called only at single-threaded `main()` entry before spawning threads
/// or initializing GTK, WebKit, or Tauri.
#[cfg(target_os = "linux")]
#[allow(unsafe_code)]
pub(crate) fn apply_linux_compatibility_renderer() {
    let enabled = crate::storage_location::linux_startup_graphics_compatibility();
    match compatibility_renderer_action(enabled, |key| std::env::var_os(key).is_some()) {
        CompatibilityRendererAction::KeepEnvironment => {}
        CompatibilityRendererAction::EnableManaged => {
            // SAFETY: Called at single-threaded process entry in `main()` before any
            // threads, GTK, WebKit, or Tauri initialization.
            unsafe {
                std::env::set_var(WEBKIT_DISABLE_DMABUF_ENV, "1");
                std::env::set_var(MANAGED_DMABUF_MARKER_ENV, "1");
            }
        }
        CompatibilityRendererAction::ClearManaged => {
            // SAFETY: Called at single-threaded process entry in `main()` before any
            // threads, GTK, WebKit, or Tauri initialization.
            unsafe {
                std::env::remove_var(WEBKIT_DISABLE_DMABUF_ENV);
                std::env::remove_var(MANAGED_DMABUF_MARKER_ENV);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WebViewRuntimeStatus {
    /// Whether the active WebView runtime supports cross-origin iframe
    /// subresource filtering for `mailx-body`:
    /// - `Some(true)`: non-Windows (WKWebView/WebKitGTK) or Windows WebView2 >= 122 (`ICoreWebView2_22`).
    /// - `Some(false)`: legacy Windows WebView2 lacking `ICoreWebView2_22`.
    /// - `None`: Windows runtime before inspection completes (or if `CoreWebView2()` was unavailable).
    pub subframe_protocol_supported: Option<bool>,
    /// Sanitized dotted numeric version string (e.g. `120.0.2210.144`).
    pub version: Option<String>,
}

impl Default for WebViewRuntimeStatus {
    fn default() -> Self {
        Self {
            subframe_protocol_supported: if cfg!(windows) { None } else { Some(true) },
            version: None,
        }
    }
}

impl WebViewRuntimeStatus {
    pub(crate) fn is_legacy(&self) -> bool {
        self.subframe_protocol_supported == Some(false)
    }

    pub(crate) fn can_reactively_fallback(&self) -> bool {
        self.subframe_protocol_supported != Some(true)
    }
}

/// Extracts a clean dotted numeric runtime version (e.g. `"120.0.2210.144"`),
/// discarding channel suffixes or unexpected path text.
#[cfg(any(windows, test))]
pub(crate) fn sanitize_version(raw: &str) -> Option<String> {
    let token = raw.split_whitespace().next()?;
    if token.is_empty()
        || token.len() > 32
        || !token.contains('.')
        || !token.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || token.starts_with('.')
        || token.ends_with('.')
        || token.contains("..")
    {
        return None;
    }
    Some(token.to_owned())
}

#[cfg(any(windows, test))]
pub(crate) fn major_version(version: &str) -> Option<u32> {
    version.split('.').next()?.parse::<u32>().ok()
}

#[cfg(windows)]
pub(crate) fn inspect(window: &tauri::WebviewWindow) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tauri::Manager;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_22;
    use windows_core::{Interface, PWSTR};

    static RECORDED: AtomicBool = AtomicBool::new(false);
    let app = window.app_handle().clone();
    let _ = window.with_webview(move |platform| {
        let Ok(webview) = (unsafe { platform.controller().CoreWebView2() }) else {
            return;
        };
        let supports_subframe_filter = webview.cast::<ICoreWebView2_22>().is_ok();
        let version = {
            let mut raw = PWSTR::null();
            unsafe { platform.environment().BrowserVersionString(&mut raw) }
                .ok()
                .map(|()| webview2_com::take_pwstr(raw))
                .as_deref()
                .and_then(sanitize_version)
        };
        let status = WebViewRuntimeStatus {
            subframe_protocol_supported: Some(supports_subframe_filter),
            version: version.clone(),
        };
        if let Some(protocol) = app.try_state::<Arc<crate::body_protocol::BodyProtocol>>() {
            protocol.set_webview_runtime(status);
        }
        if !supports_subframe_filter && !RECORDED.swap(true, Ordering::Relaxed) {
            crate::diagnostics::record(
                &app,
                mailx_core::diagnostics::DiagnosticEvent::LegacyWebViewRuntime {
                    major_version: version.as_deref().and_then(major_version),
                },
            );
        }
    });
}

#[cfg(not(windows))]
pub(crate) fn inspect(_window: &tauri::WebviewWindow) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_mode_preserves_explicit_renderer_choices_and_clears_managed_restart() {
        assert_eq!(
            compatibility_renderer_action(Some(false), |_| false),
            CompatibilityRendererAction::KeepEnvironment
        );
        assert_eq!(
            compatibility_renderer_action(Some(true), |_| false),
            CompatibilityRendererAction::EnableManaged
        );
        for key in [
            "WEBKIT_DISABLE_DMABUF_RENDERER",
            "WEBKIT_FORCE_DMABUF_RENDERER",
            "WEBKIT_DISABLE_COMPOSITING_MODE",
        ] {
            assert_eq!(
                compatibility_renderer_action(Some(true), |name| name == key),
                CompatibilityRendererAction::KeepEnvironment
            );
            assert_eq!(
                compatibility_renderer_action(Some(false), |name| name == key),
                CompatibilityRendererAction::KeepEnvironment
            );
        }
        let managed =
            |name: &str| name == WEBKIT_DISABLE_DMABUF_ENV || name == MANAGED_DMABUF_MARKER_ENV;
        assert_eq!(
            compatibility_renderer_action(Some(true), managed),
            CompatibilityRendererAction::EnableManaged
        );
        assert_eq!(
            compatibility_renderer_action(Some(false), managed),
            CompatibilityRendererAction::ClearManaged
        );
        assert_eq!(
            compatibility_renderer_action(None, managed),
            CompatibilityRendererAction::KeepEnvironment
        );
        assert_eq!(
            compatibility_renderer_action(Some(true), |name| {
                managed(name) || name == "WEBKIT_FORCE_DMABUF_RENDERER"
            }),
            CompatibilityRendererAction::ClearManaged
        );
    }

    #[test]
    fn sanitize_version_keeps_only_clean_numeric_runtime_versions() {
        assert_eq!(
            sanitize_version("120.0.2210.144"),
            Some("120.0.2210.144".into())
        );
        assert_eq!(
            sanitize_version("120.0.2210.144 beta"),
            Some("120.0.2210.144".into())
        );
        assert_eq!(major_version("120.0.2210.144"), Some(120));
        assert_eq!(sanitize_version("C:\\Program Files\\Edge"), None);
        assert_eq!(sanitize_version("120"), None);
        assert_eq!(sanitize_version("120..1"), None);
        assert_eq!(sanitize_version(""), None);
    }
}
