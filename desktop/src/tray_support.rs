//! Linux notification-area capability, independent of whether creating an
//! AppIndicator object succeeded. A registered host can still hide an icon at
//! the user's request; this probe cannot establish pixel-level visibility.

use std::{
    panic::{UnwindSafe, catch_unwind},
    sync::OnceLock,
    time::Duration,
};
use tokio::time::{Instant, timeout_at};

const PROBE_TIMEOUT: Duration = Duration::from_millis(750);
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
// Match the namespace used by libayatana-appindicator / libappindicator.
// A host advertising only another protocol cannot display this backend's icon.
const WATCHER: &str = "org.kde.StatusNotifierWatcher";

/// The tray backend dynamically loads AppIndicator and panics if every library
/// candidate fails. Initialize its exact shared loader before creating any GTK
/// tray objects, so a missing library cannot terminate the whole application.
pub(crate) fn appindicator_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    initialize_appindicator(&AVAILABLE, || {
        let _library = &*libappindicator_sys::LIB;
    })
}

fn initialize_appindicator(available: &OnceLock<bool>, load: impl FnOnce() + UnwindSafe) -> bool {
    *available.get_or_init(|| {
        let loaded = catch_unwind(load).is_ok();
        if !loaded {
            // The backend's Lazy is poisoned after failure. Cache the result so
            // later settings or host changes never attempt to use it again.
            eprintln!(
                "AppIndicator runtime unavailable; Linux tray and background hiding disabled."
            );
        }
        loaded
    })
}

#[derive(Clone, Copy, Debug)]
pub struct DesktopStatus {
    pub host_available: bool,
    pub session_locked: bool,
}

impl Default for DesktopStatus {
    fn default() -> Self {
        Self::UNAVAILABLE
    }
}

impl DesktopStatus {
    // A disconnected/unresponsive bus is not evidence that the session is
    // unlocked. Defer restoring a hidden window until a later healthy probe.
    const UNAVAILABLE: Self = Self {
        host_available: false,
        session_locked: true,
    };
}

/// Call from a blocking worker, never the UI thread or an async-runtime task.
/// The timeout covers opening/authenticating the session bus and all requests.
/// Missing, unresponsive, and malformed tray hosts fail closed.
pub fn desktop_status() -> DesktopStatus {
    tauri::async_runtime::block_on(probe_session())
}

async fn probe_session() -> DesktopStatus {
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let Ok(Ok(connection)) = timeout_at(deadline, zbus::Connection::session()).await else {
        return DesktopStatus::UNAVAILABLE;
    };
    probe_status(
        deadline,
        registered_host(&connection),
        screen_saver_active(&connection, "org.freedesktop.ScreenSaver", "/ScreenSaver"),
        screen_saver_active(
            &connection,
            "org.gnome.ScreenSaver",
            "/org/gnome/ScreenSaver",
        ),
    )
    .await
}

// 共用截止时间，但锁屏接口超时不应抹掉已确认的托盘状态。
async fn probe_status(
    deadline: Instant,
    host: impl Future<Output = zbus::Result<bool>>,
    freedesktop: impl Future<Output = zbus::Result<bool>>,
    gnome: impl Future<Output = zbus::Result<bool>>,
) -> DesktopStatus {
    let (host, freedesktop_lock, gnome_lock) = tokio::join!(
        timeout_at(deadline, host),
        timeout_at(deadline, freedesktop),
        timeout_at(deadline, gnome),
    );
    DesktopStatus {
        host_available: matches!(host, Ok(Ok(true))),
        session_locked: !matches!(freedesktop_lock, Ok(Ok(false)))
            || !matches!(gnome_lock, Ok(Ok(false))),
    }
}

async fn registered_host(connection: &zbus::Connection) -> zbus::Result<bool> {
    let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::new(connection)
        .destination(WATCHER)?
        .path(WATCHER_PATH)?
        .interface(WATCHER)?
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await?;
    proxy.get_property("IsStatusNotifierHostRegistered").await
}

async fn screen_saver_active(
    connection: &zbus::Connection,
    service: &str,
    path: &str,
) -> zbus::Result<bool> {
    let proxy = zbus::Proxy::new(connection, service, path, service).await?;
    // 双桌面系统可能安装了另一桌面的屏保服务，仅查询当前已运行的服务。
    match proxy
        .call_with_flags(
            "GetActive",
            zbus::proxy::MethodFlags::NoAutoStart.into(),
            &(),
        )
        .await
    {
        Err(error) if unsupported_api(&error) => Ok(false),
        result => result.map(|active| active.unwrap_or(true)),
    }
}

fn unsupported_api(error: &zbus::Error) -> bool {
    use zbus::DBusError;

    let name = match error {
        zbus::Error::MethodError(name, ..) => name.to_string(),
        zbus::Error::FDO(error) => error.name().to_string(),
        _ => return false,
    };
    matches!(
        name.as_str(),
        "org.freedesktop.DBus.Error.ServiceUnknown"
            | "org.freedesktop.DBus.Error.NameHasNoOwner"
            | "org.freedesktop.DBus.Error.UnknownObject"
            | "org.freedesktop.DBus.Error.UnknownInterface"
            | "org.freedesktop.DBus.Error.UnknownMethod"
            | "org.freedesktop.DBus.Error.NotSupported"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn screen_saver_timeout_keeps_confirmed_tray_but_defers_window_recovery() {
        let status = probe_status(
            Instant::now() + Duration::from_millis(10),
            async { Ok(true) },
            async { Ok(false) },
            std::future::pending(),
        )
        .await;
        assert!(status.host_available);
        assert!(status.session_locked);
    }

    #[tokio::test]
    async fn tray_timeout_preserves_known_unlocked_session_for_window_recovery() {
        let status = probe_status(
            Instant::now() + Duration::from_millis(10),
            std::future::pending(),
            async { Ok(false) },
            async { Ok(false) },
        )
        .await;
        assert!(!status.host_available);
        assert!(!status.session_locked);
    }

    #[test]
    fn a_missing_appindicator_library_does_not_escape_or_retry_the_poisoned_loader() {
        let available = OnceLock::new();
        let attempts = AtomicUsize::new(0);
        for _ in 0..4 {
            assert!(!initialize_appindicator(&available, || {
                attempts.fetch_add(1, Ordering::Relaxed);
                panic!("missing AppIndicator runtime")
            }));
        }
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn an_initialized_appindicator_loader_is_kept_for_later_tray_refreshes() {
        let available = OnceLock::new();
        assert!(initialize_appindicator(&available, || {}));
        assert!(initialize_appindicator(&available, || {
            panic!("must not reopen an initialized AppIndicator loader")
        }));
    }

    #[test]
    fn unsupported_lock_api_is_distinct_from_a_temporary_bus_failure() {
        for error in [
            zbus::fdo::Error::ServiceUnknown(String::new()),
            zbus::fdo::Error::UnknownMethod(String::new()),
            zbus::fdo::Error::NotSupported(String::new()),
        ] {
            assert!(unsupported_api(&zbus::Error::FDO(Box::new(error))));
        }
        for error in [
            zbus::fdo::Error::NoReply(String::new()),
            zbus::fdo::Error::Disconnected(String::new()),
            zbus::fdo::Error::AccessDenied(String::new()),
        ] {
            assert!(!unsupported_api(&zbus::Error::FDO(Box::new(error))));
        }
    }
}
