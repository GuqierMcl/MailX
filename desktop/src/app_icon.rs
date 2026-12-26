//! Runtime switching between the Dark Graphite and Light Porcelain app icons.
//!
//! Driven directly from `SettingsStore` at startup, on settings updates, and on
//! background E2EE sync so active windows, Dock, tray, Windows toast icon, and
//! Linux AppImage launcher icon stay in sync even when no WebView is open.

use std::sync::Mutex;

use mailx_core::{AppIcon, SettingsSnapshot};
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::state::DesktopState;

#[cfg_attr(target_os = "macos", allow(dead_code))]
const DARK_512_PNG: &[u8] = include_bytes!("../icons/icon.png");
#[cfg_attr(target_os = "macos", allow(dead_code))]
const LIGHT_512_PNG: &[u8] = include_bytes!("../icons/icon-light.png");
#[cfg_attr(target_os = "macos", allow(dead_code))]
const DARK_256_PNG: &[u8] = include_bytes!("../icons/128x128@2x.png");
#[cfg_attr(target_os = "macos", allow(dead_code))]
const LIGHT_256_PNG: &[u8] = include_bytes!("../icons/128x128@2x-light.png");
#[cfg_attr(target_os = "macos", allow(dead_code))]
const DARK_32_PNG: &[u8] = include_bytes!("../icons/32x32.png");
#[cfg_attr(target_os = "macos", allow(dead_code))]
const LIGHT_32_PNG: &[u8] = include_bytes!("../icons/32x32-light.png");
#[cfg(target_os = "macos")]
const LIGHT_MACOS_PNG: &[u8] = include_bytes!("../icons/icon-light-macos.png");

pub(crate) fn normalize(icon: AppIcon) -> AppIcon {
    match icon {
        AppIcon::Light => AppIcon::Light,
        AppIcon::Dark | AppIcon::Invalid => AppIcon::Dark,
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn icon_512_png(icon: AppIcon) -> &'static [u8] {
    match normalize(icon) {
        AppIcon::Dark => DARK_512_PNG,
        AppIcon::Light => LIGHT_512_PNG,
        AppIcon::Invalid => DARK_512_PNG,
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn icon_256_png(icon: AppIcon) -> &'static [u8] {
    match normalize(icon) {
        AppIcon::Dark => DARK_256_PNG,
        AppIcon::Light => LIGHT_256_PNG,
        AppIcon::Invalid => DARK_256_PNG,
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn icon_32_png(icon: AppIcon) -> &'static [u8] {
    match normalize(icon) {
        AppIcon::Dark => DARK_32_PNG,
        AppIcon::Light => LIGHT_32_PNG,
        AppIcon::Invalid => DARK_32_PNG,
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn window_image(icon: AppIcon) -> tauri::Result<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(icon_512_png(icon))
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn tray_32_image(icon: AppIcon) -> tauri::Result<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(icon_32_png(icon))
}

#[derive(Default)]
struct Inner {
    settings_revision: u64,
    current: AppIcon,
    applied: Option<AppIcon>,
}

impl Inner {
    /// Applies a settings revision and returns `Some((previous_applied, next))`
    /// only when the effective icon changed or has not yet been applied.
    fn transition(&mut self, revision: u64, next: AppIcon) -> Option<(Option<AppIcon>, AppIcon)> {
        if revision < self.settings_revision {
            return None;
        }
        self.settings_revision = revision;
        let next = normalize(next);
        self.current = next;
        if self.applied == Some(next) {
            return None;
        }
        let previous = self.applied.replace(next);
        Some((previous, next))
    }
}

#[derive(Default)]
pub(crate) struct AppIconState(Mutex<Inner>);

impl AppIconState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

pub(crate) fn current(app: &AppHandle) -> AppIcon {
    app.try_state::<AppIconState>()
        .map(|state| state.lock().current)
        .unwrap_or(AppIcon::Dark)
}

pub(crate) fn setup(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        refresh_from_store(&app).await;
    });
}

pub(crate) async fn refresh_from_store(app: &AppHandle) {
    let Some(state) = app.try_state::<DesktopState>() else {
        return;
    };
    if let Ok(snapshot) = state.settings(|store| store.get()).await {
        settings_changed(app, &snapshot);
    }
}

pub(crate) fn settings_changed(app: &AppHandle, snapshot: &SettingsSnapshot) {
    let Some(state) = app.try_state::<AppIconState>() else {
        return;
    };
    let Some((previous, next)) = state
        .lock()
        .transition(snapshot.revision, snapshot.settings.appearance.app_icon)
    else {
        return;
    };

    #[cfg(target_os = "macos")]
    if next == AppIcon::Light || previous == Some(AppIcon::Light) {
        let handle = app.clone();
        let _ = handle.run_on_main_thread(move || {
            macos::apply_dock_icon(next);
        });
    }

    #[cfg(not(target_os = "macos"))]
    if next == AppIcon::Light || previous == Some(AppIcon::Light) {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            for window in handle.webview_windows().values() {
                apply_to_window(window, next);
            }
        });
    }

    crate::tray::app_icon_changed(app);

    #[cfg(windows)]
    {
        let handle = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            crate::notifications::update_app_icon(&handle, next);
        });
    }

    #[cfg(target_os = "linux")]
    if next == AppIcon::Light || previous == Some(AppIcon::Light) {
        crate::default_mail::refresh_appimage_entry_in_background(app);
    }
}

pub(crate) fn apply_to_window(window: &WebviewWindow, icon: AppIcon) {
    #[cfg(target_os = "macos")]
    {
        let _ = (window, icon);
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(image) = window_image(icon) {
            let _ = window.set_icon(image);
        }
        #[cfg(windows)]
        windows_window_icon::apply(window, icon);
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use mailx_core::AppIcon;
    use objc2::AnyThread;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::{MainThreadMarker, NSData};

    use super::{LIGHT_MACOS_PNG, normalize};

    #[allow(unsafe_code)]
    fn set_macos_dock_icon(mtm: MainThreadMarker, image: Option<&NSImage>) {
        // SAFETY: Runs on the verified AppKit main thread with either a valid
        // retained NSImage or None (which restores the bundle's CFBundleIconFile).
        unsafe {
            NSApplication::sharedApplication(mtm).setApplicationIconImage(image);
        }
    }

    pub(super) fn apply_dock_icon(icon: AppIcon) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        match normalize(icon) {
            AppIcon::Light => {
                let data = NSData::with_bytes(LIGHT_MACOS_PNG);
                if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
                    set_macos_dock_icon(mtm, Some(&image));
                }
            }
            AppIcon::Dark | AppIcon::Invalid => {
                // Passing `None` restores the bundle's native `icon.icns` via
                // IconServices instead of keeping a raw override NSImage.
                set_macos_dock_icon(mtm, None);
            }
        }
    }
}

#[cfg(windows)]
mod windows_window_icon {
    use std::sync::OnceLock;

    use mailx_core::AppIcon;
    use tauri::WebviewWindow;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, GetSystemMetrics, HICON, ICON_BIG, ICON_SMALL, LR_DEFAULTCOLOR,
        SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, SendMessageW, WM_SETICON,
    };

    use super::{icon_256_png, normalize};

    /// Cached Win32 HICON handle created once per variant for process lifetime.
    #[derive(Clone, Copy)]
    struct SharedHicon(isize);

    struct WindowIcons {
        big: SharedHicon,
        small: SharedHicon,
    }

    #[allow(unsafe_code)]
    fn create_png_hicon(png: &[u8], cx: i32, cy: i32) -> Option<SharedHicon> {
        // SAFETY: `png` is a valid static PNG byte slice; Win32 decodes PNG icons when
        // `ficon` is true and `dwver` is `0x00030000`.
        let hicon: HICON =
            unsafe { CreateIconFromResourceEx(png, true, 0x00030000, cx, cy, LR_DEFAULTCOLOR) }
                .ok()?;
        Some(SharedHicon(hicon.0 as isize))
    }

    #[allow(unsafe_code)]
    fn build_icons(icon: AppIcon) -> Option<WindowIcons> {
        let png = icon_256_png(icon);
        // SAFETY: `GetSystemMetrics` reads process-wide icon dimensions.
        let (big_w, big_h, small_w, small_h) = unsafe {
            (
                GetSystemMetrics(SM_CXICON).max(32),
                GetSystemMetrics(SM_CYICON).max(32),
                GetSystemMetrics(SM_CXSMICON).max(16),
                GetSystemMetrics(SM_CYSMICON).max(16),
            )
        };
        Some(WindowIcons {
            big: create_png_hicon(png, big_w, big_h)?,
            small: create_png_hicon(png, small_w, small_h)?,
        })
    }

    fn cached_icons(icon: AppIcon) -> Option<&'static WindowIcons> {
        static DARK: OnceLock<Option<WindowIcons>> = OnceLock::new();
        static LIGHT: OnceLock<Option<WindowIcons>> = OnceLock::new();
        let slot = match normalize(icon) {
            AppIcon::Dark | AppIcon::Invalid => &DARK,
            AppIcon::Light => &LIGHT,
        };
        slot.get_or_init(|| build_icons(icon)).as_ref()
    }

    #[allow(unsafe_code)]
    pub(super) fn apply(window: &WebviewWindow, icon: AppIcon) {
        let Ok(hwnd) = window.hwnd() else {
            return;
        };
        let Some(icons) = cached_icons(icon) else {
            return;
        };
        // SAFETY: `hwnd` is a live window handle owned by Tauri and both cached
        // `HICON` handles remain valid for the process lifetime.
        let hwnd = HWND(hwnd.0);
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(icons.big.0)),
            );
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(icons.small.0)),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transition_enforces_revision_ordering_and_idempotence() {
        let mut inner = Inner::default();
        assert_eq!(inner.current, AppIcon::Dark);
        assert_eq!(inner.applied, None);

        // Initial load of default Dark records applied state with previous = None.
        assert_eq!(
            inner.transition(1, AppIcon::Dark),
            Some((None, AppIcon::Dark))
        );
        assert_eq!(inner.current, AppIcon::Dark);

        // Repeating the same icon on a higher revision does not re-apply.
        assert_eq!(inner.transition(2, AppIcon::Dark), None);

        // Switching to Light reports previous = Some(Dark), next = Light.
        assert_eq!(
            inner.transition(3, AppIcon::Light),
            Some((Some(AppIcon::Dark), AppIcon::Light))
        );
        assert_eq!(inner.current, AppIcon::Light);

        // Stale lower revision cannot revert the newer Light choice.
        assert_eq!(inner.transition(2, AppIcon::Dark), None);
        assert_eq!(inner.current, AppIcon::Light);

        // Repeating Light on a newer revision is a no-op.
        assert_eq!(inner.transition(4, AppIcon::Light), None);

        // Switching back to Dark reports previous = Some(Light), next = Dark.
        assert_eq!(
            inner.transition(5, AppIcon::Dark),
            Some((Some(AppIcon::Light), AppIcon::Dark))
        );
        assert_eq!(inner.current, AppIcon::Dark);

        // Invalid variants normalize safely to Dark.
        assert_eq!(normalize(AppIcon::Invalid), AppIcon::Dark);
    }

    #[test]
    fn embedded_dark_and_light_icon_assets_decode_with_expected_dimensions() {
        let dark_512 = window_image(AppIcon::Dark).unwrap();
        let light_512 = window_image(AppIcon::Light).unwrap();
        assert_eq!((dark_512.width(), dark_512.height()), (512, 512));
        assert_eq!((light_512.width(), light_512.height()), (512, 512));
        assert_ne!(dark_512.rgba(), light_512.rgba());

        let dark_256 = tauri::image::Image::from_bytes(icon_256_png(AppIcon::Dark)).unwrap();
        let light_256 = tauri::image::Image::from_bytes(icon_256_png(AppIcon::Light)).unwrap();
        assert_eq!((dark_256.width(), dark_256.height()), (256, 256));
        assert_eq!((light_256.width(), light_256.height()), (256, 256));
        assert_ne!(dark_256.rgba(), light_256.rgba());

        let dark_32 = tray_32_image(AppIcon::Dark).unwrap();
        let light_32 = tray_32_image(AppIcon::Light).unwrap();
        assert_eq!((dark_32.width(), dark_32.height()), (32, 32));
        assert_eq!((light_32.width(), light_32.height()), (32, 32));
        assert_ne!(dark_32.rgba(), light_32.rgba());

        #[cfg(target_os = "macos")]
        {
            let light_macos = tauri::image::Image::from_bytes(LIGHT_MACOS_PNG).unwrap();
            assert_eq!((light_macos.width(), light_macos.height()), (1024, 1024));
            // Top-left corner sits inside the 100px macOS HIG transparent margin.
            assert_eq!(light_macos.rgba()[3], 0);
        }
    }
}
