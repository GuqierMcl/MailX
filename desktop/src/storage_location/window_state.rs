//! Portable-mode main window state persistence inside `<data_dir>/window-state.json`.
//!
//! `tauri-plugin-window-state` always writes into `app_config_dir()` (`%APPDATA%`),
//! which would leave host-OS traces for a portable build. When `PORTABLE_BUILD`
//! is enabled, the plugin is skipped and this lightweight store persists the
//! same geometry flags (`SIZE | POSITION | MAXIMIZED | FULLSCREEN`) directly
//! inside `<data_dir>/window-state.json`.

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{PhysicalPosition, PhysicalSize, WebviewWindow};

const FILE_NAME: &str = "window-state.json";
const MIN_WIDTH: u32 = 400;
const MIN_HEIGHT: u32 = 300;

pub(crate) fn state_file_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join(FILE_NAME)
}

static LAST_STATE: Mutex<Option<PortableWindowState>> = Mutex::new(None);

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct PortableWindowState {
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    maximized: bool,
    fullscreen: bool,
}

fn read_state(data_dir: &Path) -> Option<PortableWindowState> {
    let raw = fs::read(data_dir.join(FILE_NAME)).ok()?;
    let state: PortableWindowState = serde_json::from_slice(&raw).ok()?;
    if state.width < MIN_WIDTH || state.height < MIN_HEIGHT {
        return None;
    }
    Some(state)
}

fn write_state(data_dir: &Path, state: &PortableWindowState) {
    let Ok(bytes) = serde_json::to_vec_pretty(state) else {
        return;
    };
    let _ = fs::create_dir_all(data_dir);
    let target = data_dir.join(FILE_NAME);
    let tmp = data_dir.join(format!("{FILE_NAME}.{}.tmp", uuid::Uuid::new_v4()));
    if fs::write(&tmp, bytes).is_ok() {
        if fs::rename(&tmp, &target).is_err() {
            let _ = fs::remove_file(&target);
            if fs::rename(&tmp, &target).is_err() {
                let _ = fs::remove_file(&tmp);
            }
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

fn capture(window: &WebviewWindow) -> Option<PortableWindowState> {
    if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
        return None;
    }
    let size = window.inner_size().ok()?;
    let pos = window.outer_position().ok()?;
    if size.width < MIN_WIDTH || size.height < MIN_HEIGHT {
        return None;
    }
    Some(PortableWindowState {
        width: size.width,
        height: size.height,
        x: pos.x,
        y: pos.y,
        maximized: window.is_maximized().unwrap_or(false),
        fullscreen: window.is_fullscreen().unwrap_or(false),
    })
}

fn position_visible_on_monitors(window: &WebviewWindow, x: i32, y: i32, w: u32, h: u32) -> bool {
    let Ok(monitors) = window.available_monitors() else {
        return false;
    };
    let right = x.saturating_add(i32::try_from(w).unwrap_or(i32::MAX));
    let bottom = y.saturating_add(i32::try_from(h).unwrap_or(i32::MAX));
    monitors.into_iter().any(|monitor| {
        let pos = monitor.position();
        let size = monitor.size();
        let mon_right = pos
            .x
            .saturating_add(i32::try_from(size.width).unwrap_or(i32::MAX));
        let mon_bottom = pos
            .y
            .saturating_add(i32::try_from(size.height).unwrap_or(i32::MAX));
        x < mon_right && right > pos.x && y < mon_bottom && bottom > pos.y
    })
}

/// Restores the saved geometry onto `window` when valid and visible on a current monitor.
pub(crate) fn restore(window: &WebviewWindow, data_dir: &Path) {
    let Some(state) = read_state(data_dir) else {
        return;
    };
    if let Ok(mut cached) = LAST_STATE.lock() {
        *cached = Some(state.clone());
    }
    let _ = window.set_size(PhysicalSize::new(state.width, state.height));
    if position_visible_on_monitors(window, state.x, state.y, state.width, state.height) {
        let _ = window.set_position(PhysicalPosition::new(state.x, state.y));
    }
    if state.fullscreen {
        let _ = window.set_fullscreen(true);
    } else if state.maximized {
        let _ = window.maximize();
    }
}

/// Records the current geometry of `window` in memory (no disk IO) so resize
/// and move events never block the UI event loop.
pub(crate) fn record(window: &WebviewWindow) {
    if let Some(state) = capture(window)
        && let Ok(mut cached) = LAST_STATE.lock()
    {
        *cached = Some(state);
    }
}

/// Flushes the latest geometry of `window` (or the last recorded geometry if
/// the window has already been destroyed) into `<data_dir>/window-state.json`.
pub(crate) fn save(window: Option<&WebviewWindow>, data_dir: &Path) {
    let state = window
        .and_then(capture)
        .or_else(|| LAST_STATE.lock().ok().and_then(|c| c.clone()));
    if let Some(state) = state {
        if let Ok(mut cached) = LAST_STATE.lock() {
            *cached = Some(state.clone());
        }
        write_state(data_dir, &state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_window_state_round_trips_and_rejects_tiny_dimensions() {
        let dir = tempfile::tempdir().unwrap();
        let state = PortableWindowState {
            width: 1280,
            height: 820,
            x: 100,
            y: 60,
            maximized: false,
            fullscreen: false,
        };
        write_state(dir.path(), &state);
        assert_eq!(read_state(dir.path()), Some(state));

        let tiny = PortableWindowState {
            width: 100,
            height: 100,
            x: 0,
            y: 0,
            maximized: false,
            fullscreen: false,
        };
        write_state(dir.path(), &tiny);
        assert_eq!(read_state(dir.path()), None);
    }
}
