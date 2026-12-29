//! Runtime switching between the Dark Graphite and Light Porcelain app icons.
//!
//! Driven directly from `SettingsStore` at startup, on settings updates, and on
//! background E2EE sync so active windows, Dock, tray, Windows toast icon,
//! Windows Start Menu / pinned taskbar shortcuts, and Linux AppImage launcher
//! icon stay in sync even when no WebView is open.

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
#[cfg(any(test, windows))]
const LIGHT_ICO: &[u8] = include_bytes!("../icons/icon-light.ico");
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
            windows_shell_shortcuts::reconcile_latest(&handle);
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

#[cfg(windows)]
mod windows_shell_shortcuts {
    use std::collections::HashSet;
    use std::ffi::{OsStr, OsString};
    use std::fs;
    use std::marker::PhantomData;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use mailx_core::AppIcon;
    use tauri::{AppHandle, Manager};
    use uuid::Uuid;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{
        FOLDERID_Programs, FOLDERID_QuickLaunch, IShellLinkW, KF_FLAG_DEFAULT, SHCNE_ASSOCCHANGED,
        SHCNE_UPDATEITEM, SHCNF_FLUSHNOWAIT, SHCNF_IDLIST, SHCNF_PATHW, SHChangeNotify,
        SHGetKnownFolderPath, ShellLink,
    };
    use windows::core::{GUID, Interface, PCWSTR};

    use super::{LIGHT_ICO, normalize};

    const APP_ICON_LIGHT_ICO_FILE: &str = "app-icon-light.ico";

    struct ComGuard {
        should_uninit: bool,
        _not_send: PhantomData<*const ()>,
    }

    impl ComGuard {
        #[allow(unsafe_code)]
        fn init() -> Option<Self> {
            // SAFETY: Initializes COM on the current blocking worker thread; if COM
            // is already initialized in another apartment (`RPC_E_CHANGED_MODE`),
            // we reuse it without calling `CoUninitialize` on drop.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            if hr.is_ok() {
                Some(Self {
                    should_uninit: true,
                    _not_send: PhantomData,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                Some(Self {
                    should_uninit: false,
                    _not_send: PhantomData,
                })
            } else {
                None
            }
        }
    }

    impl Drop for ComGuard {
        #[allow(unsafe_code)]
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: Matches the successful `CoInitializeEx` call on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Serializes Windows notification-icon and shortcut updates so rapid
    /// Dark <-> Light toggles always converge on the latest setting without
    /// redundant rescans once converged.
    pub(super) fn reconcile_latest(app: &AppHandle) {
        static LAST_RECONCILED: Mutex<Option<AppIcon>> = Mutex::new(None);
        let mut last_reconciled = LAST_RECONCILED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for _ in 0..4 {
            let target = super::current(app);
            if *last_reconciled == Some(target) {
                break;
            }
            crate::notifications::update_app_icon(app, target);
            sync_user_shortcuts(app, target);
            *last_reconciled = Some(target);
            if super::current(app) == target {
                break;
            }
        }
    }

    fn disabled_profile() -> bool {
        cfg!(debug_assertions)
            || crate::storage_location::PORTABLE_BUILD
            || std::env::var_os("MAILX_DATA_DIR").is_some()
    }

    fn sync_user_shortcuts(app: &AppHandle, icon: AppIcon) {
        if disabled_profile() {
            return;
        }
        let Some(_com) = ComGuard::init() else {
            return;
        };
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let candidates = candidate_shortcut_paths();
        if candidates.is_empty() {
            return;
        }
        let target_exe =
            dunce::canonicalize(&exe).unwrap_or_else(|_| dunce::simplified(&exe).to_path_buf());
        let normalized = normalize(icon);
        let light_ico = if normalized == AppIcon::Light {
            let Ok(local_data_dir) = app.path().app_local_data_dir() else {
                return;
            };
            let Some(ico_path) = ensure_light_ico_file(&local_data_dir) else {
                return;
            };
            Some(ico_path)
        } else {
            None
        };
        let modified =
            sync_shortcuts_in_paths(&candidates, &target_exe, light_ico.as_deref(), normalized);
        if !modified.is_empty() {
            notify_shell_shortcuts_updated(&modified);
        }
    }

    pub(super) fn ensure_light_ico_file(dir: &Path) -> Option<PathBuf> {
        let bytes = LIGHT_ICO;
        fs::create_dir_all(dir).ok()?;
        let target = dir.join(APP_ICON_LIGHT_ICO_FILE);
        if fs::read(&target).ok().as_deref() != Some(bytes) {
            let temp = dir.join(format!("{APP_ICON_LIGHT_ICO_FILE}.{}.tmp", Uuid::new_v4()));
            if fs::write(&temp, bytes).is_err() {
                let _ = fs::remove_file(&temp);
                return None;
            }
            if fs::rename(&temp, &target).is_err() {
                let _ = fs::remove_file(&temp);
                if fs::read(&target).ok().as_deref() != Some(bytes) {
                    return None;
                }
            }
        }
        let simplified = dunce::simplified(&target).to_path_buf();
        let text = simplified.to_str()?;
        (!text.is_empty() && !text.contains(['\r', '\n'])).then_some(simplified)
    }

    fn normalize_compare_key(path: &Path) -> String {
        let clean =
            dunce::canonicalize(path).unwrap_or_else(|_| dunce::simplified(path).to_path_buf());
        clean.to_string_lossy().to_lowercase()
    }

    fn encode_wide_nul(text: &str) -> Vec<u16> {
        OsStr::new(text).encode_wide().chain(Some(0)).collect()
    }

    fn encode_wide_nul_os(text: &OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    fn wide_buf_to_string(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn is_lnk_file(path: &Path) -> bool {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    }

    fn collect_direct_lnks(dir: &Path, out: &mut Vec<PathBuf>, seen: &mut HashSet<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_lnk_file(&path) && path.is_file() {
                let key = normalize_compare_key(&path);
                if seen.insert(key) {
                    out.push(path);
                }
            }
        }
    }

    fn collect_child_dir_lnks(dir: &Path, out: &mut Vec<PathBuf>, seen: &mut HashSet<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_direct_lnks(&path, out, seen);
            }
        }
    }

    #[allow(unsafe_code)]
    fn known_folder_path(id: &GUID) -> Option<PathBuf> {
        // SAFETY: `id` points to a static `FOLDERID_*` GUID; the COM-allocated
        // UTF-16 string is copied immediately and always freed with `CoTaskMemFree`.
        unsafe {
            let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let result = (!raw.is_null()).then(|| {
                let mut len = 0usize;
                while *raw.0.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(raw.0, len);
                PathBuf::from(OsString::from_wide(slice))
            });
            CoTaskMemFree(Some(raw.0.cast()));
            result
        }
    }

    fn candidate_shortcut_paths() -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        if let Some(programs) = known_folder_path(&FOLDERID_Programs) {
            collect_direct_lnks(&programs, &mut out, &mut seen);
            collect_child_dir_lnks(&programs, &mut out, &mut seen);
        }

        let mut quick_launch_roots = Vec::new();
        let mut seen_roots = HashSet::new();
        if let Some(ql) = known_folder_path(&FOLDERID_QuickLaunch)
            && seen_roots.insert(normalize_compare_key(&ql))
        {
            quick_launch_roots.push(ql);
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let fallback = PathBuf::from(appdata).join(r"Microsoft\Internet Explorer\Quick Launch");
            if seen_roots.insert(normalize_compare_key(&fallback)) {
                quick_launch_roots.push(fallback);
            }
        }

        for root in quick_launch_roots {
            let pinned = root.join("User Pinned");
            collect_direct_lnks(&pinned.join("TaskBar"), &mut out, &mut seen);
            collect_child_dir_lnks(&pinned.join("ImplicitAppShortcuts"), &mut out, &mut seen);
        }

        out
    }

    pub(super) fn sync_shortcuts_in_paths(
        shortcuts: &[PathBuf],
        target_exe: &Path,
        light_ico: Option<&Path>,
        icon: AppIcon,
    ) -> Vec<PathBuf> {
        let Some(_com) = ComGuard::init() else {
            return Vec::new();
        };
        let target_exe_key = normalize_compare_key(target_exe);
        let Some(target_exe_str) = dunce::simplified(target_exe).to_str() else {
            return Vec::new();
        };
        let normalized = normalize(icon);
        let light_target = if normalized == AppIcon::Light {
            let Some(ico_path) = light_ico else {
                return Vec::new();
            };
            let Some(ico_str) = dunce::simplified(ico_path).to_str() else {
                return Vec::new();
            };
            Some((normalize_compare_key(ico_path), ico_str.to_owned()))
        } else {
            None
        };

        let mut modified = Vec::new();
        for shortcut in shortcuts {
            if update_shortcut_if_matching(
                shortcut,
                &target_exe_key,
                target_exe_str,
                light_target.as_ref().map(|(k, s)| (k.as_str(), s.as_str())),
                normalized,
            ) {
                modified.push(shortcut.clone());
            }
        }
        modified
    }

    #[allow(unsafe_code)]
    fn update_shortcut_if_matching(
        shortcut: &Path,
        target_exe_key: &str,
        target_exe_str: &str,
        light_target: Option<(&str, &str)>,
        icon: AppIcon,
    ) -> bool {
        let lnk_wide = encode_wide_nul_os(shortcut.as_os_str());
        // SAFETY: COM is initialized on this thread by `ComGuard`. All wide buffers
        // are NUL-terminated and live for the duration of each ShellLink/PersistFile call.
        unsafe {
            let Ok(link) =
                CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER)
            else {
                return false;
            };
            let Ok(persist) = link.cast::<IPersistFile>() else {
                return false;
            };
            if persist.Load(PCWSTR(lnk_wide.as_ptr()), STGM_READ).is_err() {
                return false;
            }
            let mut target_buf = [0u16; 1024];
            let mut find_data = WIN32_FIND_DATAW::default();
            if link.GetPath(&mut target_buf, &mut find_data, 0).is_err() {
                return false;
            }
            let target_str = wide_buf_to_string(&target_buf);
            if target_str.is_empty()
                || normalize_compare_key(Path::new(&target_str)) != target_exe_key
            {
                return false;
            }

            let mut icon_buf = [0u16; 1024];
            let mut icon_index = 0i32;
            if link
                .GetIconLocation(&mut icon_buf, &mut icon_index)
                .is_err()
            {
                return false;
            }
            let current_icon = wide_buf_to_string(&icon_buf);

            let desired_icon = match normalize(icon) {
                AppIcon::Light => {
                    let Some((light_key, light_str)) = light_target else {
                        return false;
                    };
                    if icon_index == 0
                        && !current_icon.is_empty()
                        && normalize_compare_key(Path::new(&current_icon)) == light_key
                    {
                        return false;
                    }
                    light_str
                }
                AppIcon::Dark | AppIcon::Invalid => {
                    if icon_index == 0
                        && (current_icon.is_empty()
                            || normalize_compare_key(Path::new(&current_icon)) == target_exe_key)
                    {
                        return false;
                    }
                    target_exe_str
                }
            };

            let desired_wide = encode_wide_nul(desired_icon);
            if link
                .SetIconLocation(PCWSTR(desired_wide.as_ptr()), 0)
                .is_err()
            {
                return false;
            }
            persist.Save(PCWSTR(lnk_wide.as_ptr()), true).is_ok()
        }
    }

    #[allow(unsafe_code)]
    fn notify_shell_shortcuts_updated(paths: &[PathBuf]) {
        // SAFETY: Each `wide` buffer is NUL-terminated UTF-16 and lives across the
        // `SHChangeNotify` call; `SHCNF_FLUSHNOWAIT` avoids blocking on shell listeners.
        unsafe {
            for path in paths {
                let wide = encode_wide_nul_os(path.as_os_str());
                SHChangeNotify(
                    SHCNE_UPDATEITEM,
                    SHCNF_PATHW | SHCNF_FLUSHNOWAIT,
                    Some(wide.as_ptr().cast()),
                    None,
                );
            }
            SHChangeNotify(
                SHCNE_ASSOCCHANGED,
                SHCNF_IDLIST | SHCNF_FLUSHNOWAIT,
                None,
                None,
            );
        }
    }

    #[cfg(test)]
    pub(super) fn create_test_shortcut(
        lnk_path: &Path,
        target_exe: &Path,
        icon_location: Option<(&Path, i32)>,
    ) {
        let _com = ComGuard::init().expect("COM init");
        let lnk_wide = encode_wide_nul_os(lnk_path.as_os_str());
        let target_wide = encode_wide_nul_os(dunce::simplified(target_exe).as_os_str());
        // SAFETY: COM is initialized on this thread by `_com`, and all wide
        // path buffers are NUL-terminated for the duration of each ShellLink call.
        #[allow(unsafe_code)]
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).expect("ShellLink");
            link.SetPath(PCWSTR(target_wide.as_ptr())).expect("SetPath");
            if let Some((icon_path, index)) = icon_location {
                let icon_wide = encode_wide_nul_os(dunce::simplified(icon_path).as_os_str());
                link.SetIconLocation(PCWSTR(icon_wide.as_ptr()), index)
                    .expect("SetIconLocation");
            }
            let persist: IPersistFile = link.cast().expect("IPersistFile");
            persist
                .Save(PCWSTR(lnk_wide.as_ptr()), true)
                .expect("Save shortcut");
        }
    }

    #[cfg(test)]
    pub(super) fn read_test_shortcut_icon(lnk_path: &Path) -> (String, i32) {
        let _com = ComGuard::init().expect("COM init");
        let lnk_wide = encode_wide_nul_os(lnk_path.as_os_str());
        // SAFETY: COM is initialized on this thread by `_com`, and `lnk_wide`
        // is NUL-terminated for the duration of the `IPersistFile::Load` call.
        #[allow(unsafe_code)]
        unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).expect("ShellLink");
            let persist: IPersistFile = link.cast().expect("IPersistFile");
            persist
                .Load(PCWSTR(lnk_wide.as_ptr()), STGM_READ)
                .expect("Load shortcut");
            let mut icon_buf = [0u16; 1024];
            let mut index = -1i32;
            link.GetIconLocation(&mut icon_buf, &mut index)
                .expect("GetIconLocation");
            (wide_buf_to_string(&icon_buf), index)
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

    #[test]
    fn light_ico_contains_expected_multi_size_entries() {
        let ico = LIGHT_ICO;
        assert!(ico.len() > 6 + 8 * 16);
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 8, 0]);

        let expected_sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
        let mut actual_sizes = Vec::new();
        for i in 0..8 {
            let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
            let width = if entry[0] == 0 {
                256
            } else {
                u32::from(entry[0])
            };
            let height = if entry[1] == 0 {
                256
            } else {
                u32::from(entry[1])
            };
            assert_eq!(width, height);
            actual_sizes.push(width);

            let bytes_in_res = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let image_offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            assert!(image_offset + bytes_in_res <= ico.len());
            let payload = &ico[image_offset..image_offset + bytes_in_res];

            assert!(payload.starts_with(b"\x89PNG\r\n\x1a\n"));
            let decoded = tauri::image::Image::from_bytes(payload).unwrap();
            assert_eq!((decoded.width(), decoded.height()), (width, height));
            // Top-left corner is outside the rounded plate (alpha == 0).
            assert_eq!(decoded.rgba()[3], 0);
            // Center pixel is fully opaque inside the rounded plate.
            let center = ((width as usize / 2) * (width as usize) + (width as usize / 2)) * 4;
            assert_eq!(decoded.rgba()[center + 3], 255);
        }
        assert_eq!(actual_sizes, expected_sizes);
    }

    #[cfg(windows)]
    #[test]
    #[allow(unsafe_code)]
    fn windows_loads_generated_light_ico_at_all_shell_sizes() {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::UI::WindowsAndMessaging::{
            DestroyIcon, HICON, IMAGE_ICON, LR_LOADFROMFILE, LoadImageW,
        };
        use windows::core::PCWSTR;

        let dir = tempfile::tempdir().unwrap();
        let path = windows_shell_shortcuts::ensure_light_ico_file(dir.path()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), LIGHT_ICO);

        // Stale contents are replaced cleanly with no leftover temp files.
        std::fs::write(&path, b"stale").unwrap();
        let refreshed = windows_shell_shortcuts::ensure_light_ico_file(dir.path()).unwrap();
        assert_eq!(refreshed, path);
        assert_eq!(std::fs::read(&path).unwrap(), LIGHT_ICO);
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["app-icon-light.ico"]);

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        for size in [16, 20, 24, 32, 40, 48, 64, 256] {
            // SAFETY: `wide` is a NUL-terminated UTF-16 path to the temporary `.ico`
            // file and each returned `HICON` is freed immediately via `DestroyIcon`.
            let handle = unsafe {
                LoadImageW(
                    None,
                    PCWSTR(wide.as_ptr()),
                    IMAGE_ICON,
                    size,
                    size,
                    LR_LOADFROMFILE,
                )
            }
            .unwrap_or_else(|err| panic!("LoadImageW failed for {size}x{size}: {err}"));
            assert!(!handle.is_invalid());
            // SAFETY: `handle` is a valid icon handle just returned by `LoadImageW`.
            unsafe {
                let _ = DestroyIcon(HICON(handle.0));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_shortcut_sync_updates_only_matching_targets_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let target_exe = dir.path().join("mailx-desktop.exe");
        let other_exe = dir.path().join("other.exe");
        std::fs::write(&target_exe, b"stub").unwrap();
        std::fs::write(&other_exe, b"stub").unwrap();
        let light_ico = windows_shell_shortcuts::ensure_light_ico_file(dir.path()).unwrap();

        let mailx_lnk = dir.path().join("MailX.lnk");
        let other_lnk = dir.path().join("Other.lnk");
        windows_shell_shortcuts::create_test_shortcut(&mailx_lnk, &target_exe, None);
        windows_shell_shortcuts::create_test_shortcut(&other_lnk, &other_exe, None);

        let shortcuts = vec![mailx_lnk.clone(), other_lnk.clone()];

        // Fresh NSIS shortcut (`"", 0`) is already dark -> no write.
        assert!(
            windows_shell_shortcuts::sync_shortcuts_in_paths(
                &shortcuts,
                &target_exe,
                Some(&light_ico),
                AppIcon::Dark,
            )
            .is_empty()
        );

        // Switching to Light updates only MailX.lnk and leaves Other.lnk untouched.
        let changed = windows_shell_shortcuts::sync_shortcuts_in_paths(
            &shortcuts,
            &target_exe,
            Some(&light_ico),
            AppIcon::Light,
        );
        assert_eq!(changed, vec![mailx_lnk.clone()]);
        let (mailx_icon, mailx_idx) = windows_shell_shortcuts::read_test_shortcut_icon(&mailx_lnk);
        assert_eq!(mailx_idx, 0);
        assert_eq!(
            dunce::canonicalize(&mailx_icon).unwrap(),
            dunce::canonicalize(&light_ico).unwrap()
        );
        let (other_icon, other_idx) = windows_shell_shortcuts::read_test_shortcut_icon(&other_lnk);
        assert_eq!((other_icon.as_str(), other_idx), ("", 0));

        // Repeating Light is a no-op.
        assert!(
            windows_shell_shortcuts::sync_shortcuts_in_paths(
                &shortcuts,
                &target_exe,
                Some(&light_ico),
                AppIcon::Light,
            )
            .is_empty()
        );

        // Switching back to Dark restores MailX.lnk to target_exe,0 and is idempotent.
        let reverted = windows_shell_shortcuts::sync_shortcuts_in_paths(
            &shortcuts,
            &target_exe,
            Some(&light_ico),
            AppIcon::Dark,
        );
        assert_eq!(reverted, vec![mailx_lnk.clone()]);
        let (reverted_icon, reverted_idx) =
            windows_shell_shortcuts::read_test_shortcut_icon(&mailx_lnk);
        assert_eq!(reverted_idx, 0);
        assert_eq!(
            dunce::canonicalize(&reverted_icon).unwrap(),
            dunce::canonicalize(&target_exe).unwrap()
        );
        assert!(
            windows_shell_shortcuts::sync_shortcuts_in_paths(
                &shortcuts,
                &target_exe,
                Some(&light_ico),
                AppIcon::Dark,
            )
            .is_empty()
        );
    }
}
