//! C-ABI bridge exposing `mailx-core` to mobile host modules (Swift / Kotlin).
//!
//! All exported symbols are panic-safe (`catch_unwind`), enforce fail-closed
//! platform `SecretStore` registration before opening `MailxCore`, clone host
//! handles before executing blocking or async work, and serve untrusted email
//! HTML strictly through the isolated binary body protocol.

#[cfg(target_os = "android")]
mod android;
mod body_protocol;
mod commands;
mod secrets;

use std::ffi::{CStr, CString, c_char};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::slice;
use std::sync::{Arc, Mutex, OnceLock};

use mailx_core::secrets::SecretStore;
use mailx_core::tools::Tools;
use mailx_core::{
    AiService, ApiResult, AppError, Assistant, CoreEvent, ErrorCode, EventSink, Events, MailxCore,
    SettingsStore, SupportedLocale,
};
use serde::Serialize;
use serde_json::json;
use tokio::runtime::{Builder as RuntimeBuilder, Handle, Runtime};
use uuid::Uuid;

pub use body_protocol::MailxBodyResponse;
pub use secrets::{
    MailxHostStringFreeCallback, MailxSecretDeleteCallback, MailxSecretGetCallback,
    MailxSecretSetCallback, SECRET_STATUS_LOCKED, SECRET_STATUS_OK, SECRET_STATUS_UNAVAILABLE,
};

use body_protocol::MobileBodyProtocol;
use secrets::{PlatformSecretStore, SecretCallbacks};

pub type MailxEventCallback = extern "C" fn(*const c_char);

struct FfiEventSink;

impl EventSink for FfiEventSink {
    fn emit(&self, event: &CoreEvent) {
        if let Ok(value) = serde_json::to_value(event) {
            emit_envelope(&json!({
                "kind": "core",
                "event": value,
            }));
        }
    }
}

fn build_mobile_tools(core: MailxCore, settings: Arc<SettingsStore>) -> Tools {
    let settings_for_default = Arc::clone(&settings);
    let settings_for_undo = Arc::clone(&settings);
    let settings_for_locale = Arc::clone(&settings);
    let settings_for_html = settings;
    Tools::new(core, move || {
        settings_for_default
            .get()
            .map(|s| s.settings.compose.default_account_id)
            .unwrap_or_default()
    })
    .with_undo_send_seconds(move || {
        settings_for_undo
            .get()
            .map(|s| s.settings.compose.undo_send_seconds)
            .map_err(Into::into)
    })
    .with_locale(move || {
        settings_for_locale
            .get()
            .map(|s| s.effective_locale)
            .unwrap_or(SupportedLocale::ZhCn)
    })
    .with_read_mail_html(move || {
        settings_for_html
            .get()
            .is_ok_and(|s| s.settings.assistant.read_html)
    })
    .without_local_filesystem()
}

struct MobileHost {
    data_dir: PathBuf,
    settings: Arc<SettingsStore>,
    ai: Arc<AiService>,
    assistant: Arc<Mutex<Option<Assistant>>>,
    events: Events,
    body_protocol: Arc<MobileBodyProtocol>,
    bg_e2ee_flush: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
    // Declared before `runtime` so `MailxCore`'s `Closing::drop` runs while the
    // Tokio runtime is still alive to abort and await background workers.
    core: MailxCore,
    runtime: Runtime,
}

impl Drop for MobileHost {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.bg_e2ee_flush.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
        self.body_protocol.release_all();
    }
}

/// Cloned handles taken out of the global host mutex before running potentially
/// blocking or async network operations, preventing mutex contention or deadlock.
pub(crate) struct HostHandles {
    pub(crate) data_dir: PathBuf,
    pub(crate) settings: Arc<SettingsStore>,
    pub(crate) ai: Arc<AiService>,
    pub(crate) assistant: Arc<Mutex<Option<Assistant>>>,
    pub(crate) events: Events,
    pub(crate) body_protocol: Arc<MobileBodyProtocol>,
    pub(crate) bg_e2ee_flush: Arc<Mutex<Option<tokio::task::AbortHandle>>>,
    pub(crate) core: MailxCore,
    pub(crate) runtime: Handle,
}

impl HostHandles {
    pub(crate) fn assistant(&self) -> Result<Assistant, AppError> {
        let mut slot = self
            .assistant
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Internal))?;
        if let Some(existing) = slot.as_ref() {
            return Ok(existing.clone());
        }
        let created = Assistant::new(
            self.core.clone(),
            Arc::clone(&self.ai),
            Arc::clone(&self.settings),
            build_mobile_tools(self.core.clone(), Arc::clone(&self.settings)),
            self.events.clone(),
        )
        .without_local_files();
        *slot = Some(created.clone());
        Ok(created)
    }
}

impl MobileHost {
    fn handles(&self) -> HostHandles {
        HostHandles {
            data_dir: self.data_dir.clone(),
            settings: self.settings.clone(),
            ai: self.ai.clone(),
            assistant: self.assistant.clone(),
            events: self.events.clone(),
            body_protocol: self.body_protocol.clone(),
            bg_e2ee_flush: self.bg_e2ee_flush.clone(),
            core: self.core.clone(),
            runtime: self.runtime.handle().clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MobileHostStatus {
    pub(crate) core_version: &'static str,
    pub(crate) data_dir: String,
    pub(crate) sqlite_path: String,
    pub(crate) sqlite_exists: bool,
    pub(crate) sqlite_size_bytes: u64,
    pub(crate) account_count: usize,
    pub(crate) locale: String,
}

fn event_listener_slot() -> &'static Mutex<Option<MailxEventCallback>> {
    static LISTENER: OnceLock<Mutex<Option<MailxEventCallback>>> = OnceLock::new();
    LISTENER.get_or_init(|| Mutex::new(None))
}

fn host_slot() -> &'static Mutex<Option<MobileHost>> {
    static HOST: OnceLock<Mutex<Option<MobileHost>>> = OnceLock::new();
    HOST.get_or_init(|| Mutex::new(None))
}

pub(crate) fn clone_handles() -> Result<HostHandles, AppError> {
    let guard = host_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard
        .as_ref()
        .map(MobileHost::handles)
        .ok_or_else(|| AppError::new(ErrorCode::CoreNotReady))
}

fn emit_envelope(envelope: &serde_json::Value) {
    let callback = {
        let guard = event_listener_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard
    };
    let Some(callback) = callback else {
        return;
    };
    let Ok(serialized) = serde_json::to_string(envelope) else {
        return;
    };
    if let Ok(cstr) = CString::new(serialized) {
        callback(cstr.as_ptr());
    }
}

fn into_raw_c_string(text: String) -> *mut c_char {
    match CString::new(text) {
        Ok(cstr) => cstr.into_raw(),
        Err(_) => CString::new(
            r#"{"ok":false,"error":{"code":"internal","message":"NUL byte in FFI payload","field":null},"requestId":"ffi-error"}"#,
        )
        .expect("static fallback JSON contains no NUL bytes")
        .into_raw(),
    }
}

pub(crate) fn api_result_string<T: Serialize>(result: Result<T, AppError>) -> String {
    let envelope = ApiResult::from_result(result, Uuid::new_v4().to_string());
    serde_json::to_string(&envelope).unwrap_or_else(|_| {
        r#"{"ok":false,"error":{"code":"internal","message":"Serialization failed","field":null},"requestId":"ffi-serialize"}"#.to_owned()
    })
}

fn api_result_json<T: Serialize>(result: Result<T, AppError>) -> *mut c_char {
    into_raw_c_string(api_result_string(result))
}

unsafe fn read_c_str(ptr: *const c_char, field: &str) -> Result<String, AppError> {
    if ptr.is_null() {
        return Err(AppError::validation(field));
    }
    let cstr = unsafe { CStr::from_ptr(ptr) };
    cstr.to_str()
        .map(|s| s.to_owned())
        .map_err(|_| AppError::validation(field))
}

fn canonicalize_data_dir(raw_dir: &str) -> Result<PathBuf, AppError> {
    let trimmed = raw_dir.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("dataDir"));
    }
    let path = Path::new(trimmed);
    fs::create_dir_all(path).map_err(|_| AppError::new(ErrorCode::StorageUnavailable))?;
    Ok(fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()))
}

pub(crate) fn build_host_status(
    data_dir: &Path,
    settings: &SettingsStore,
    core: &MailxCore,
) -> Result<MobileHostStatus, AppError> {
    let sqlite_path = data_dir.join("mailx.sqlite3");
    let metadata = fs::metadata(&sqlite_path).ok();
    let sqlite_exists = metadata.is_some();
    let sqlite_size_bytes = metadata.map(|m| m.len()).unwrap_or(0);
    let account_count = core.accounts_list()?.len();
    let locale = settings.get()?.effective_locale;
    Ok(MobileHostStatus {
        core_version: mailx_core::VERSION,
        data_dir: data_dir.to_string_lossy().into_owned(),
        sqlite_path: sqlite_path.to_string_lossy().into_owned(),
        sqlite_exists,
        sqlite_size_bytes,
        account_count,
        locale: serde_json::to_value(locale)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "en".to_owned()),
    })
}

/// Stack size (virtual address space; demand-paged by the OS) for Tokio worker
/// and blocking pool threads so deeply nested TLS/crypto/sync futures never
/// overflow even in unoptimized debug builds.
pub(crate) const MOBILE_TOKIO_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Runs an async operation on a Tokio worker thread (8 MiB stack) and blocks the
/// foreign FFI caller thread (e.g. iOS GCD 512 KiB worker or Android JNI thread)
/// only on the tiny `JoinHandle`.
///
/// The future is constructed *inside* the spawned task so large async state
/// machines are never allocated or polled on the caller's small OS stack.
pub(crate) fn block_on_tokio<T, B>(runtime: &Handle, build: B) -> Result<T, AppError>
where
    T: Send + 'static,
    B: FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>> + Send + 'static,
{
    let join = runtime.spawn(async move {
        let fut = build();
        fut.await
    });
    runtime
        .block_on(join)
        .map_err(|_| AppError::new(ErrorCode::Internal))
}

fn teardown_host(host: MobileHost) {
    if let Ok(mut flush_slot) = host.bg_e2ee_flush.lock()
        && let Some(handle) = flush_slot.take()
    {
        handle.abort();
    }
    let core = host.core.clone();
    let e2ee = host.core.e2ee_sync();
    let _ = block_on_tokio(host.runtime.handle(), move || {
        Box::pin(async move {
            e2ee.flush_on_exit(std::time::Duration::from_secs(3)).await;
            let _ = core.settle_oauth_authorizations().await;
        })
    });
    commands::prune_backup_exports_in_cache(&host.data_dir);
    drop(host);
}

pub(crate) fn init_inner(data_dir: &str) -> Result<MobileHostStatus, AppError> {
    if !secrets::has_callbacks() {
        return Err(AppError::new(ErrorCode::SecretStoreUnavailable));
    }
    let canonical_dir = canonicalize_data_dir(data_dir)?;
    let mut guard = host_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    if let Some(existing) = guard.as_ref()
        && existing.data_dir == canonical_dir
    {
        return build_host_status(&existing.data_dir, &existing.settings, &existing.core);
    }

    // Settle and drop any previous instance cleanly before opening the new directory lock.
    if let Some(previous) = guard.take() {
        teardown_host(previous);
    }
    commands::prune_backup_exports_in_cache(&canonical_dir);

    let settings = Arc::new(SettingsStore::open(&canonical_dir)?);
    let runtime = RuntimeBuilder::new_multi_thread()
        .thread_stack_size(MOBILE_TOKIO_STACK_BYTES)
        .enable_all()
        .build()
        .map_err(|_| AppError::new(ErrorCode::Internal))?;
    let secret_store: Arc<dyn SecretStore> = Arc::new(PlatformSecretStore);
    let ai = Arc::new(AiService::new(
        Arc::clone(&settings),
        Arc::clone(&secret_store),
        &canonical_dir,
    ));
    let events: Events = Arc::new(FfiEventSink);
    let core = MailxCore::open(
        &canonical_dir,
        secret_store,
        runtime.handle().clone(),
        events.clone(),
    )?;
    core.attach_settings_store(Arc::clone(&settings));
    if let Ok(snap) = settings.get() {
        core.set_mark_read_on_archive_or_delete(snap.settings.mail.mark_read_on_archive_or_delete);
        core.set_unread_counts_main_list_only(snap.settings.mail.unread_counts_main_list_only);
        let _ = core.set_mirror_drafts_to_server(snap.settings.mail.mirror_drafts_to_server);
        let _ = core.set_sync_window(snap.settings.mail.sync_window);
        core.set_sync_interval(snap.settings.mail.sync_interval);
        let _ = core.set_offline_window(snap.settings.mail.offline_window, snap.revision);
    }

    let status = build_host_status(&canonical_dir, &settings, &core)?;
    let host = MobileHost {
        data_dir: canonical_dir,
        settings,
        ai,
        assistant: Arc::new(Mutex::new(None)),
        events,
        body_protocol: Arc::new(MobileBodyProtocol::default()),
        bg_e2ee_flush: Arc::new(Mutex::new(None)),
        core,
        runtime,
    };
    *guard = Some(host);
    Ok(status)
}

pub(crate) fn shutdown_inner() -> bool {
    let taken = {
        let mut guard = host_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.take()
    };
    if let Some(host) = taken {
        teardown_host(host);
        true
    } else {
        false
    }
}

pub(crate) fn invoke_inner(
    command: &str,
    payload_json: Option<&str>,
) -> Result<serde_json::Value, AppError> {
    let payload_str = payload_json
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("{}");
    let payload: serde_json::Value =
        serde_json::from_str(payload_str).map_err(|_| AppError::validation("payload"))?;

    // Release the global host mutex immediately so concurrent body/network work cannot deadlock.
    let host = clone_handles()?;
    commands::dispatch(host, command, payload)
}

#[unsafe(no_mangle)]
pub extern "C" fn mailx_set_event_listener(callback: Option<MailxEventCallback>) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let mut guard = event_listener_slot()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = callback;
    }));
}

#[unsafe(no_mangle)]
pub extern "C" fn mailx_set_secret_store(
    get_cb: Option<MailxSecretGetCallback>,
    set_cb: Option<MailxSecretSetCallback>,
    delete_cb: Option<MailxSecretDeleteCallback>,
    free_cb: Option<MailxHostStringFreeCallback>,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        match (get_cb, set_cb, delete_cb, free_cb) {
            (Some(get), Some(set), Some(delete), Some(free_str)) => {
                secrets::set_callbacks(Some(SecretCallbacks {
                    get,
                    set,
                    delete,
                    free_str,
                }));
            }
            _ => secrets::set_callbacks(None),
        }
    }));
}

/// # Safety
/// If `count > 0`, `certs_ptr` must point to `count` valid pointers and `certs_len`
/// must point to `count` corresponding byte lengths; each non-empty entry
/// `certs_ptr[i]` must remain valid for `certs_len[i]` bytes during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mailx_install_tls_root_certs(
    certs_ptr: *const *const u8,
    certs_len: *const usize,
    count: usize,
) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        if count == 0 || certs_ptr.is_null() || certs_len.is_null() {
            return mailx_core::install_platform_tls_root_certs(Vec::new());
        }
        let ptrs = unsafe { slice::from_raw_parts(certs_ptr, count) };
        let lens = unsafe { slice::from_raw_parts(certs_len, count) };
        let mut der_certs = Vec::with_capacity(count);
        for (&ptr, &len) in ptrs.iter().zip(lens.iter()) {
            if !ptr.is_null() && len > 0 {
                let bytes = unsafe { slice::from_raw_parts(ptr, len) };
                der_certs.push(bytes.to_vec());
            }
        }
        mailx_core::install_platform_tls_root_certs(der_certs)
    }))
    .unwrap_or(0)
}

/// # Safety
/// `data_dir` must either be null or point to a valid NUL-terminated UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mailx_init(data_dir: *const c_char) -> *mut c_char {
    match catch_unwind(AssertUnwindSafe(|| {
        let dir = unsafe { read_c_str(data_dir, "dataDir") }?;
        init_inner(&dir)
    })) {
        Ok(result) => api_result_json(result),
        Err(_) => api_result_json::<MobileHostStatus>(Err(AppError::new(ErrorCode::Internal))),
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn mailx_shutdown() -> *mut c_char {
    match catch_unwind(AssertUnwindSafe(shutdown_inner)) {
        Ok(was_running) => api_result_json(Ok(was_running)),
        Err(_) => api_result_json::<bool>(Err(AppError::new(ErrorCode::Internal))),
    }
}

/// # Safety
/// `command` and `payload_json` must either be null or point to valid NUL-terminated UTF-8 C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mailx_invoke(
    command: *const c_char,
    payload_json: *const c_char,
) -> *mut c_char {
    match catch_unwind(AssertUnwindSafe(|| {
        let cmd = unsafe { read_c_str(command, "command") }?;
        let payload = if payload_json.is_null() {
            None
        } else {
            Some(unsafe { read_c_str(payload_json, "payload") }?)
        };
        invoke_inner(&cmd, payload.as_deref())
    })) {
        Ok(result) => api_result_json(result),
        Err(_) => api_result_json::<serde_json::Value>(Err(AppError::new(ErrorCode::Internal))),
    }
}

/// # Safety
/// `ptr` must either be null or a pointer previously returned by `mailx_init`,
/// `mailx_shutdown`, or `mailx_invoke` that has not yet been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mailx_string_free(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(CString::from_raw(ptr));
    }));
}

/// # Safety
/// `url` must either be null or point to a valid NUL-terminated UTF-8 C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mailx_body_fetch(url: *const c_char) -> MailxBodyResponse {
    match catch_unwind(AssertUnwindSafe(|| {
        let Ok(raw_url) = (unsafe { read_c_str(url, "url") }) else {
            return MailxBodyResponse::not_found();
        };
        let Ok(host) = clone_handles() else {
            return MailxBodyResponse::not_found();
        };
        let body_protocol = host.body_protocol.clone();
        let core = host.core.clone();
        let settings = host.settings.clone();
        block_on_tokio(&host.runtime, move || {
            Box::pin(async move {
                body_protocol::SendBodyResponse(
                    body_protocol.fetch(&core, &settings, &raw_url).await,
                )
            })
        })
        .map(|wrapped| wrapped.0)
        .unwrap_or_else(|_| MailxBodyResponse::not_found())
    })) {
        Ok(response) => response,
        Err(_) => MailxBodyResponse::not_found(),
    }
}

/// # Safety
/// `response` must have been returned by `mailx_body_fetch` and not previously freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mailx_body_response_free(response: MailxBodyResponse) {
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        body_protocol::free_body_response(response);
    }));
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// Serialize FFI tests because `HOST`, `LISTENER`, and `SECRET_CALLBACKS` are process-global.
    fn test_lock() -> std::sync::MutexGuard<'static, ()> {
        static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
        GUARD
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }

    static TEST_SECRETS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    static FORCED_SECRET_STATUS: AtomicI32 = AtomicI32::new(SECRET_STATUS_OK);
    static EVENT_TX: OnceLock<Mutex<Option<mpsc::Sender<String>>>> = OnceLock::new();

    fn test_secrets() -> &'static Mutex<HashMap<String, String>> {
        TEST_SECRETS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn event_tx_slot() -> &'static Mutex<Option<mpsc::Sender<String>>> {
        EVENT_TX.get_or_init(|| Mutex::new(None))
    }

    extern "C" fn test_secret_get(key: *const c_char, out_value: *mut *mut c_char) -> i32 {
        let forced = FORCED_SECRET_STATUS.load(Ordering::SeqCst);
        if forced != SECRET_STATUS_OK {
            return forced;
        }
        let key = unsafe { CStr::from_ptr(key) }.to_str().unwrap();
        let guard = test_secrets().lock().unwrap();
        match guard.get(key) {
            Some(val) => {
                unsafe { *out_value = CString::new(val.as_str()).unwrap().into_raw() };
                SECRET_STATUS_OK
            }
            None => {
                unsafe { *out_value = std::ptr::null_mut() };
                SECRET_STATUS_OK
            }
        }
    }

    extern "C" fn test_secret_set(key: *const c_char, value: *const c_char) -> i32 {
        let forced = FORCED_SECRET_STATUS.load(Ordering::SeqCst);
        if forced != SECRET_STATUS_OK {
            return forced;
        }
        let key = unsafe { CStr::from_ptr(key) }.to_str().unwrap().to_owned();
        let value = unsafe { CStr::from_ptr(value) }
            .to_str()
            .unwrap()
            .to_owned();
        test_secrets().lock().unwrap().insert(key, value);
        SECRET_STATUS_OK
    }

    extern "C" fn test_secret_delete(key: *const c_char) -> i32 {
        let forced = FORCED_SECRET_STATUS.load(Ordering::SeqCst);
        if forced != SECRET_STATUS_OK {
            return forced;
        }
        let key = unsafe { CStr::from_ptr(key) }.to_str().unwrap();
        test_secrets().lock().unwrap().remove(key);
        SECRET_STATUS_OK
    }

    extern "C" fn test_host_free(ptr: *mut c_char) {
        if !ptr.is_null() {
            unsafe { drop(CString::from_raw(ptr)) };
        }
    }

    extern "C" fn test_event_cb(json_ptr: *const c_char) {
        if json_ptr.is_null() {
            return;
        }
        let text = unsafe { CStr::from_ptr(json_ptr) }
            .to_str()
            .unwrap()
            .to_owned();
        if let Some(tx) = event_tx_slot().lock().unwrap().as_ref() {
            let _ = tx.send(text);
        }
    }

    fn install_test_secrets() {
        FORCED_SECRET_STATUS.store(SECRET_STATUS_OK, Ordering::SeqCst);
        test_secrets().lock().unwrap().clear();
        mailx_set_secret_store(
            Some(test_secret_get),
            Some(test_secret_set),
            Some(test_secret_delete),
            Some(test_host_free),
        );
    }

    fn take_json(ptr: *mut c_char) -> serde_json::Value {
        assert!(!ptr.is_null());
        let text = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_owned();
        unsafe { mailx_string_free(ptr) };
        serde_json::from_str(&text).unwrap()
    }

    fn call_init(dir: &Path) -> serde_json::Value {
        let c_dir = CString::new(dir.to_string_lossy().as_ref()).unwrap();
        take_json(unsafe { mailx_init(c_dir.as_ptr()) })
    }

    fn call_invoke(command: &str, payload: Option<serde_json::Value>) -> serde_json::Value {
        let c_cmd = CString::new(command).unwrap();
        let c_payload = payload.map(|v| CString::new(v.to_string()).unwrap());
        let ptr = unsafe {
            mailx_invoke(
                c_cmd.as_ptr(),
                c_payload.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            )
        };
        take_json(ptr)
    }

    fn closed_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn sample_imap_account_payload(port: u16) -> serde_json::Value {
        json!({
            "request": {
                "requestId": Uuid::new_v4().to_string(),
                "config": {
                    "displayName": "Test Mailbox",
                    "emailAddress": "alice@example.com",
                    "providerId": null,
                    "imap": {
                        "host": "127.0.0.1",
                        "port": port,
                        "tls": "implicit",
                        "username": "alice@example.com"
                    },
                    "smtp": {
                        "host": "127.0.0.1",
                        "port": port,
                        "tls": "implicit",
                        "username": "alice@example.com"
                    },
                    "authentication": {
                        "kind": "password",
                        "mode": "shared",
                        "password": {
                            "action": "replace",
                            "value": "ephemeral-unit-test-secret"
                        }
                    },
                    "route": { "kind": "direct" }
                }
            }
        })
    }

    #[test]
    fn init_fails_closed_without_secret_store_callbacks() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        mailx_set_secret_store(None, None, None, None);

        let dir = tempfile::tempdir().unwrap();
        let res = call_init(dir.path());
        assert_eq!(res["ok"], false);
        assert_eq!(res["error"]["code"], "secretStoreUnavailable");
    }

    #[test]
    fn secret_store_locked_status_maps_cleanly_without_leaking_strings() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();

        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call_init(dir.path())["ok"], true);

        FORCED_SECRET_STATUS.store(SECRET_STATUS_LOCKED, Ordering::SeqCst);
        let res = call_invoke(
            "accounts_create",
            Some(sample_imap_account_payload(closed_port())),
        );
        assert_eq!(res["ok"], false);
        assert_eq!(res["error"]["code"], "secretStoreLocked");

        FORCED_SECRET_STATUS.store(SECRET_STATUS_OK, Ordering::SeqCst);
        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn init_is_idempotent_and_switches_directories_and_shuts_down_cleanly() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();

        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();

        let first = call_init(dir_a.path());
        assert_eq!(first["ok"], true);
        assert_eq!(first["data"]["sqliteExists"], true);

        // Idempotent reuse for the same directory.
        let second = call_init(dir_a.path());
        assert_eq!(second["ok"], true);
        assert_eq!(second["data"]["dataDir"], first["data"]["dataDir"]);

        // Switching directory drops previous core and unlocks cleanly.
        let switched = call_init(dir_b.path());
        assert_eq!(switched["ok"], true);
        assert_ne!(switched["data"]["dataDir"], first["data"]["dataDir"]);

        // Explicit shutdown releases host so commands report coreNotReady.
        let shut = take_json(mailx_shutdown());
        assert_eq!(shut["ok"], true);
        assert_eq!(shut["data"], true);

        let after = call_invoke("host_status", None);
        assert_eq!(after["ok"], false);
        assert_eq!(after["error"]["code"], "coreNotReady");
    }

    #[test]
    fn commands_round_trip_accounts_settings_validation_and_core_events() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();

        let (tx, rx) = mpsc::channel();
        *event_tx_slot().lock().unwrap() = Some(tx);
        mailx_set_event_listener(Some(test_event_cb));

        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call_init(dir.path())["ok"], true);

        // Settings get + update round-trip (canonical Desktop wire contract).
        let snap = call_invoke("settings_get", None);
        assert_eq!(snap["ok"], true);
        let patched = call_invoke(
            "settings_update",
            Some(json!({
                "request": {
                    "security": { "remoteImages": "never" }
                }
            })),
        );
        assert_eq!(patched["ok"], true);
        assert_eq!(
            patched["data"]["settings"]["security"]["remoteImages"],
            "never"
        );

        // Shared AI and draft commands work directly via mailx-host-rpc.
        assert_eq!(call_invoke("ai_state", None)["ok"], true);
        assert_eq!(call_invoke("drafts_list", None)["ok"], true);
        assert_eq!(call_invoke("outbox_list", None)["ok"], true);

        // Unknown command and bad payload fail with validation errors.
        let bad_cmd = call_invoke("nonexistent_command", None);
        assert_eq!(bad_cmd["ok"], false);
        assert_eq!(bad_cmd["error"]["code"], "validation");

        let bad_activity = call_invoke("app_set_activity", Some(json!({ "activity": "invalid" })));
        assert_eq!(bad_activity["ok"], false);
        assert_eq!(bad_activity["error"]["code"], "validation");

        assert_eq!(
            call_invoke(
                "app_set_activity",
                Some(json!({ "activity": "background" }))
            )["ok"],
            true
        );

        // Account create -> get -> list -> update profile -> remove + event delivery.
        let created = call_invoke(
            "accounts_create",
            Some(sample_imap_account_payload(closed_port())),
        );
        assert_eq!(created["ok"], true, "create failed: {created}");
        let account_id = created["data"]["id"].as_str().unwrap().to_owned();

        let fetched = call_invoke("accounts_get", Some(json!({ "accountId": account_id })));
        assert_eq!(fetched["ok"], true);
        assert_eq!(fetched["data"]["displayName"], "Test Mailbox");

        let updated = call_invoke(
            "accounts_update_profile",
            Some(json!({
                "request": {
                    "accountId": account_id,
                    "profile": {
                        "displayName": "Renamed Mobile Box",
                        "color": "#2563eb"
                    }
                }
            })),
        );
        assert_eq!(updated["ok"], true, "update_profile failed: {updated}");
        assert_eq!(updated["data"]["displayName"], "Renamed Mobile Box");
        let new_rev = updated["data"]["revision"].as_u64().unwrap();

        let removed = call_invoke(
            "accounts_remove",
            Some(json!({
                "request": {
                    "accountId": account_id,
                    "expectedRevision": new_rev,
                    "confirmAuthoritativeDestroy": false
                }
            })),
        );
        assert_eq!(removed["ok"], true, "remove failed: {removed}");

        // Verify AccountRemoved CoreEvent arrived on the C callback.
        let mut saw_removed = false;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if let Ok(raw) = rx.recv_timeout(Duration::from_millis(200))
                && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
                && val["kind"] == "core"
                && val["event"]["type"] == "accountRemoved"
            {
                saw_removed = true;
                break;
            }
        }
        assert!(
            saw_removed,
            "expected accountRemoved CoreEvent on FFI callback"
        );

        mailx_set_event_listener(None);
        *event_tx_slot().lock().unwrap() = None;
        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn install_tls_root_certs_accepts_der_and_ignores_invalid_entries() {
        let _lock = test_lock();
        let mut ca_params = rcgen::CertificateParams::default();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let valid_der = ca_cert.der().as_ref();
        let bogus = b"not-a-der-cert";

        let ptrs = [valid_der.as_ptr(), bogus.as_ptr()];
        let lens = [valid_der.len(), bogus.len()];
        let installed = unsafe { mailx_install_tls_root_certs(ptrs.as_ptr(), lens.as_ptr(), 2) };
        assert_eq!(installed, 1);

        // Clearing back to empty returns 0.
        let cleared =
            unsafe { mailx_install_tls_root_certs(std::ptr::null(), std::ptr::null(), 0) };
        assert_eq!(cleared, 0);
    }

    #[test]
    fn body_protocol_supports_custom_scheme_and_android_http_prefix_and_rejects_bad_urls() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();

        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call_init(dir.path())["ok"], true);

        // Invalid/unregistered URL returns 404 with RESOURCE_CSP and frees cleanly.
        let bad_url = CString::new("mailx-body://localhost/document/missing?token=nope").unwrap();
        let resp = unsafe { mailx_body_fetch(bad_url.as_ptr()) };
        assert_eq!(resp.status, 404);
        assert_eq!(resp.body_len, 0);
        unsafe { mailx_body_response_free(resp) };

        // Verify OriginMode parsing & URL generation + bind_resources_with_prefix integration.
        let html = r#"<p><a data-mailx-link="0">Visit</a><img data-mailx-cid="logo@example.com"><img data-mailx-remote="0"></p>"#;
        let token = Uuid::new_v4().to_string();
        let prefix = format!("https://appassets.androidplatform.net/mailx-body/{token}");
        let bound =
            mailx_core::mail::render::bind_resources_with_prefix(html, &prefix, |binding| {
                match binding {
                    mailx_core::mail::render::ResourceBinding::Part { content_id } => {
                        Some(format!("{prefix}/part/email-1/{content_id}"))
                    }
                    mailx_core::mail::render::ResourceBinding::Remote { index } => {
                        Some(format!("{prefix}/remote/email-1/{index}"))
                    }
                    mailx_core::mail::render::ResourceBinding::Link { index } => {
                        Some(format!("{prefix}/link/email-1/{index}"))
                    }
                    _ => None,
                }
            });
        assert!(
            bound.contains(&format!("href=\"{prefix}/link/email-1/0\"")),
            "expected bound link in Android HTTP prefix HTML: {bound}"
        );
        assert!(
            bound.contains(&format!("src=\"{prefix}/part/email-1/logo@example.com\"")),
            "expected bound cid part in Android HTTP prefix HTML: {bound}"
        );
        assert!(
            bound.contains(&format!("src=\"{prefix}/remote/email-1/0\"")),
            "expected bound remote image in Android HTTP prefix HTML: {bound}"
        );

        // Verify route parsing rejects query params on HTTP(S) prefix URLs and invalid prefixes.
        let bad_prefix = call_invoke(
            "emails_prepare_body",
            Some(json!({
                "emailId": "nonexistent",
                "originPrefix": "javascript:alert(1)"
            })),
        );
        assert_eq!(bad_prefix["ok"], false);
        assert_eq!(bad_prefix["error"]["code"], "validation");

        // End-to-end test with a real imported MIME email containing an HTML link + remote image.
        let eml_path = dir.path().join("sample.eml");
        let raw_eml = concat!(
            "From: Sender <sender@example.com>\r\n",
            "To: Reader <reader@example.com>\r\n",
            "Subject: Mobile Body Isolation Test\r\n",
            "Message-ID: <mobile-body-e2e@example.com>\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: text/html; charset=utf-8\r\n",
            "\r\n",
            "<html><body><script>window.evil=1</script><p>Hello <a href=\"https://example.com/docs\">Docs</a></p><img src=\"https://cdn.example.com/pixel.png\"></body></html>\r\n"
        );
        fs::write(&eml_path, raw_eml).unwrap();

        let host = clone_handles().unwrap();
        let local_folder = host.core.create_local_folder("MobileTest", None).unwrap();
        let import_report = host
            .core
            .import_local_messages(&local_folder.id, &[eml_path])
            .unwrap();
        assert_eq!(import_report.imported, 1);
        let page = call_invoke(
            "emails_list",
            Some(json!({ "query": { "folderId": local_folder.id } })),
        );
        assert_eq!(page["ok"], true, "emails_list failed: {page}");
        let email_id = page["data"]["items"][0]["id"].as_str().unwrap().to_owned();

        // 1) Custom scheme mode (iOS WKURLSchemeHandler)
        let prepared_ios = call_invoke("emails_prepare_body", Some(json!({ "emailId": email_id })));
        assert_eq!(
            prepared_ios["ok"], true,
            "prepare iOS failed: {prepared_ios}"
        );
        let ios_url = prepared_ios["data"]["bodyUrl"].as_str().unwrap().to_owned();
        let ios_token = prepared_ios["data"]["token"].as_str().unwrap().to_owned();
        assert!(ios_url.starts_with("mailx-body://localhost/document/"));
        assert_eq!(prepared_ios["data"]["linkCount"], 1);

        let c_ios_url = CString::new(ios_url.as_str()).unwrap();
        let ios_resp = unsafe { mailx_body_fetch(c_ios_url.as_ptr()) };
        assert_eq!(ios_resp.status, 200);
        let ios_csp = unsafe { CStr::from_ptr(ios_resp.csp) }
            .to_str()
            .unwrap()
            .to_owned();
        let ios_body = unsafe {
            std::str::from_utf8(slice::from_raw_parts(ios_resp.body_ptr, ios_resp.body_len))
                .unwrap()
                .to_owned()
        };
        unsafe { mailx_body_response_free(ios_resp) };
        let expected_script_src = format!(
            "script-src {}",
            crate::body_protocol::mobile_autosize_script_hash()
        );
        assert!(
            ios_csp.contains(&expected_script_src),
            "unexpected CSP: {ios_csp}"
        );
        assert!(!ios_csp.contains("script-src 'unsafe-inline'"));
        assert!(!ios_csp.contains("unsafe-eval"));
        assert!(ios_csp.contains("img-src data: mailx-body://localhost"));
        assert!(!ios_body.contains("window.evil"));
        assert!(ios_body.contains("mailx-body://localhost/link/"));

        // Link resolution verifies against core DB binding.
        let link = call_invoke(
            "emails_resolve_link",
            Some(json!({
                "emailId": email_id,
                "token": ios_token,
                "index": 0
            })),
        );
        assert_eq!(link["ok"], true, "resolve_link failed: {link}");
        assert_eq!(link["data"]["url"], "https://example.com/docs");

        // Release invalidates token immediately.
        assert_eq!(
            call_invoke("emails_release_body", Some(json!({ "token": ios_token })))["ok"],
            true
        );
        let after_release = unsafe { mailx_body_fetch(c_ios_url.as_ptr()) };
        assert_eq!(after_release.status, 404);
        unsafe { mailx_body_response_free(after_release) };

        // 2) Android HTTP(S) virtual origin prefix mode (WebViewAssetLoader)
        let android_prefix = "https://appassets.androidplatform.net/mailx-body";
        let prepared_android = call_invoke(
            "emails_prepare_body",
            Some(json!({
                "emailId": email_id,
                "originPrefix": android_prefix,
                "darkMode": true
            })),
        );
        assert_eq!(
            prepared_android["ok"], true,
            "prepare Android failed: {prepared_android}"
        );
        let android_url = prepared_android["data"]["bodyUrl"]
            .as_str()
            .unwrap()
            .to_owned();
        let android_token = prepared_android["data"]["token"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(
            android_url.starts_with(&format!("{android_prefix}/{android_token}/document/")),
            "unexpected Android bodyUrl: {android_url}"
        );
        assert!(!android_url.contains('?'));

        let c_android_url = CString::new(android_url.as_str()).unwrap();
        let android_resp = unsafe { mailx_body_fetch(c_android_url.as_ptr()) };
        assert_eq!(android_resp.status, 200);
        let android_csp = unsafe { CStr::from_ptr(android_resp.csp) }
            .to_str()
            .unwrap()
            .to_owned();
        let android_body = unsafe {
            std::str::from_utf8(slice::from_raw_parts(
                android_resp.body_ptr,
                android_resp.body_len,
            ))
            .unwrap()
            .to_owned()
        };
        unsafe { mailx_body_response_free(android_resp) };
        assert!(android_csp.contains(&expected_script_src));
        assert!(!android_csp.contains("script-src 'unsafe-inline'"));
        assert!(!android_csp.contains("unsafe-eval"));
        assert!(android_csp.contains("img-src data: https://appassets.androidplatform.net"));
        assert!(
            android_body.contains(&format!("{android_prefix}/{android_token}/link/")),
            "expected Android-prefixed bound link in body: {android_body}"
        );
        assert!(android_body.contains("filter:invert(1) hue-rotate(180deg)"));

        // Cross-origin prefix spoofing with the valid token must return 404.
        let spoofed_url = CString::new(format!(
            "https://evil.example.com/mailx-body/{android_token}/document/{email_id}"
        ))
        .unwrap();
        let spoofed_resp = unsafe { mailx_body_fetch(spoofed_url.as_ptr()) };
        assert_eq!(spoofed_resp.status, 404);
        unsafe { mailx_body_response_free(spoofed_resp) };

        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn body_protocol_autosize_script_hash_matches_csp_and_strips_viewport_heights() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call_init(dir.path())["ok"], true);

        let eml = dir.path().join("autosize.eml");
        fs::write(
            &eml,
            concat!(
                "From: Sender <sender@example.com>\r\n",
                "To: Reader <reader@example.com>\r\n",
                "Subject: Autosize Test\r\n",
                "Message-ID: <autosize@example.com>\r\n",
                "MIME-Version: 1.0\r\n",
                "Content-Type: text/html; charset=utf-8\r\n\r\n",
                "<style>.tall{min-height:100vh;position:fixed}</style>",
                "<div style=\"height:100vh\"><table width=\"600\"><tr><td>Hello</td></tr></table></div>\r\n",
            ),
        )
        .unwrap();

        let host = clone_handles().unwrap();
        let folder = host.core.create_local_folder("Autosize", None).unwrap();
        host.core.import_local_messages(&folder.id, &[eml]).unwrap();
        let page = call_invoke(
            "emails_list",
            Some(json!({ "query": { "folderId": folder.id } })),
        );
        let email_id = page["data"]["items"][0]["id"].as_str().unwrap();
        let prepared = call_invoke("emails_prepare_body", Some(json!({ "emailId": email_id })));
        assert_eq!(prepared["ok"], true, "{prepared}");
        let url = CString::new(prepared["data"]["bodyUrl"].as_str().unwrap()).unwrap();
        let response = unsafe { mailx_body_fetch(url.as_ptr()) };
        assert_eq!(response.status, 200);
        let csp = unsafe { CStr::from_ptr(response.csp) }
            .to_str()
            .unwrap()
            .to_owned();
        let body = unsafe {
            std::str::from_utf8(slice::from_raw_parts(response.body_ptr, response.body_len))
                .unwrap()
                .to_owned()
        };
        unsafe { mailx_body_response_free(response) };

        let expected_hash =
            mailx_core::mail::render::csp_sha256_hash(crate::body_protocol::MOBILE_AUTOSIZE_SCRIPT);
        assert!(
            csp.contains(&format!("script-src {expected_hash}")),
            "CSP must lock script-src to exact sha256 hash: {csp}"
        );
        assert!(!csp.contains("script-src 'unsafe-inline'"));
        assert!(!csp.contains("unsafe-eval"));
        assert!(
            body.contains("<meta http-equiv=\"Content-Security-Policy\""),
            "meta CSP must be present in <head>"
        );
        assert!(body.contains(&format!(
            "<script>{}</script>",
            crate::body_protocol::MOBILE_AUTOSIZE_SCRIPT
        )));
        assert!(body.contains("<div class=\"mailx-page\">"));
        assert!(
            !body.contains("table {\n  max-width: 100%;") && !body.contains("table{max-width:100%"),
            "must not force table max-width: 100%"
        );
        let (_, page_body) = body.split_once("<body>").expect("document has <body>");
        assert!(
            !page_body.contains("100vh") && !page_body.contains("position:fixed"),
            "untrusted viewport height units should be stripped by prepare_autosize_html: {page_body}"
        );

        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn body_protocol_honors_fold_quoted_replies_setting() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call_init(dir.path())["ok"], true);

        let eml = dir.path().join("quoted.eml");
        fs::write(
            &eml,
            concat!(
                "From: Alice <alice@example.com>\r\n",
                "To: Bob <bob@example.com>\r\n",
                "Subject: Re: Mobile Quote\r\n",
                "Message-ID: <mobile-quote@example.com>\r\n",
                "MIME-Version: 1.0\r\n",
                "Content-Type: text/html; charset=utf-8\r\n\r\n",
                "<div>Reply text</div>",
                "<div class=\"gmail_quote\"><div>On Mon Bob wrote:</div>",
                "<blockquote><p>Quoted history</p></blockquote></div>\r\n",
            ),
        )
        .unwrap();

        let host = clone_handles().unwrap();
        let folder = host.core.create_local_folder("Quotes", None).unwrap();
        host.core.import_local_messages(&folder.id, &[eml]).unwrap();
        let page = call_invoke(
            "emails_list",
            Some(json!({ "query": { "folderId": folder.id } })),
        );
        let email_id = page["data"]["items"][0]["id"].as_str().unwrap();
        let prepared = call_invoke("emails_prepare_body", Some(json!({ "emailId": email_id })));
        assert_eq!(prepared["ok"], true, "{prepared}");
        let url = CString::new(prepared["data"]["bodyUrl"].as_str().unwrap()).unwrap();

        // Default foldQuotedReplies="always" folds trailing quoted replies.
        let folded_resp = unsafe { mailx_body_fetch(url.as_ptr()) };
        assert_eq!(folded_resp.status, 200);
        let folded_body = unsafe {
            std::str::from_utf8(slice::from_raw_parts(
                folded_resp.body_ptr,
                folded_resp.body_len,
            ))
            .unwrap()
            .to_owned()
        };
        unsafe { mailx_body_response_free(folded_resp) };
        assert!(
            folded_body.contains("<details class=\"mailx-quote\">"),
            "{folded_body}"
        );

        // Conversation-only folds only when prepared with inConversation=true.
        let conv_only = call_invoke(
            "settings_update",
            Some(
                json!({ "request": { "appearance": { "foldQuotedReplies": "conversationOnly" } } }),
            ),
        );
        assert_eq!(conv_only["ok"], true, "{conv_only}");
        let single_resp = unsafe { mailx_body_fetch(url.as_ptr()) };
        assert_eq!(single_resp.status, 200);
        let single_body = unsafe {
            std::str::from_utf8(slice::from_raw_parts(
                single_resp.body_ptr,
                single_resp.body_len,
            ))
            .unwrap()
            .to_owned()
        };
        unsafe { mailx_body_response_free(single_resp) };
        assert!(
            !single_body.contains("<details class=\"mailx-quote\""),
            "{single_body}"
        );

        let conv_prepared = call_invoke(
            "emails_prepare_body",
            Some(json!({ "emailId": email_id, "inConversation": true })),
        );
        assert_eq!(conv_prepared["ok"], true, "{conv_prepared}");
        let conv_url = CString::new(conv_prepared["data"]["bodyUrl"].as_str().unwrap()).unwrap();
        let conv_resp = unsafe { mailx_body_fetch(conv_url.as_ptr()) };
        assert_eq!(conv_resp.status, 200);
        let conv_body = unsafe {
            std::str::from_utf8(slice::from_raw_parts(
                conv_resp.body_ptr,
                conv_resp.body_len,
            ))
            .unwrap()
            .to_owned()
        };
        unsafe { mailx_body_response_free(conv_resp) };
        assert!(
            conv_body.contains("<details class=\"mailx-quote\">"),
            "{conv_body}"
        );

        // Setting "never" (and legacy boolean false) serves expanded quoted content without host markers.
        for val in [json!("never"), json!(false)] {
            let updated = call_invoke(
                "settings_update",
                Some(json!({ "request": { "appearance": { "foldQuotedReplies": val } } })),
            );
            assert_eq!(updated["ok"], true, "{updated}");
            let expanded_resp = unsafe { mailx_body_fetch(conv_url.as_ptr()) };
            assert_eq!(expanded_resp.status, 200);
            let expanded_body = unsafe {
                std::str::from_utf8(slice::from_raw_parts(
                    expanded_resp.body_ptr,
                    expanded_resp.body_len,
                ))
                .unwrap()
                .to_owned()
            };
            unsafe { mailx_body_response_free(expanded_resp) };
            assert!(
                !expanded_body.contains("<details class=\"mailx-quote\""),
                "{expanded_body}"
            );
            assert!(!expanded_body.contains("data-mailx-"), "{expanded_body}");
            assert!(expanded_body.contains("Reply text"), "{expanded_body}");
            assert!(expanded_body.contains("Quoted history"), "{expanded_body}");
        }

        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn embedded_pictures_over_the_pixel_limit_are_explained_in_place() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call_init(dir.path())["ok"], true);

        // PNG headers claiming 6000x6000, exactly the limit, and 6000x6100.
        const AT_LIMIT: &str =
            "iVBORw0KGgoAAAANSUhEUgAAF3AAABdwCAIAAAAAAAAAAAAAAUlEQVR4AAAAAAAAAABJRU5EAAAAAA==";
        const OVER_LIMIT: &str =
            "iVBORw0KGgoAAAANSUhEUgAAF3AAABfUCAIAAAAAAAAAAAAAAUlEQVR4AAAAAAAAAABJRU5EAAAAAA==";
        let eml = dir.path().join("pictures.eml");
        fs::write(
            &eml,
            format!(
                "From: Sender <sender@example.com>\r\nTo: Reader <reader@example.com>\r\n\
                 Subject: Pictures\r\nMessage-ID: <pictures@example.com>\r\n\
                 MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=rel\r\n\r\n\
                 --rel\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
                 <p>Pictures below</p><img src=\"cid:fine@x\"><img src=\"cid:large@x\">\r\n\
                 --rel\r\nContent-Type: image/png\r\nContent-ID: <fine@x>\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n{AT_LIMIT}\r\n\
                 --rel\r\nContent-Type: image/png\r\nContent-ID: <large@x>\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n{OVER_LIMIT}\r\n--rel--\r\n"
            ),
        )
        .unwrap();
        let host = clone_handles().unwrap();
        let folder = host.core.create_local_folder("Pictures", None).unwrap();
        host.core.import_local_messages(&folder.id, &[eml]).unwrap();
        let page = call_invoke(
            "emails_list",
            Some(json!({ "query": { "folderId": folder.id } })),
        );
        let email_id = page["data"]["items"][0]["id"].as_str().unwrap();
        let prepared = call_invoke("emails_prepare_body", Some(json!({ "emailId": email_id })));
        assert_eq!(prepared["ok"], true, "{prepared}");
        let url = CString::new(prepared["data"]["bodyUrl"].as_str().unwrap()).unwrap();
        let response = unsafe { mailx_body_fetch(url.as_ptr()) };
        assert_eq!(response.status, 200);
        let body = unsafe {
            std::str::from_utf8(slice::from_raw_parts(response.body_ptr, response.body_len))
                .unwrap()
                .to_owned()
        };
        unsafe { mailx_body_response_free(response) };

        assert!(body.contains("Pictures below"), "{body}");
        assert!(body.contains("/part/"), "the picture at the limit is bound");
        assert_eq!(body.matches("<img").count(), 1, "{body}");
        assert_eq!(
            body.matches(" mailx-oversized-image\"").count(),
            1,
            "{body}"
        );
        // No script runs here, so nothing may look like a button.
        assert!(!body.contains("role=\"button\""), "{body}");
        assert!(!body.contains("data-oversized"), "{body}");

        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn attachment_export_to_cache_writes_sandboxed_file_with_exact_bytes() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();

        let dir = tempfile::tempdir().unwrap();
        assert_eq!(call_init(dir.path())["ok"], true);

        let eml_path = dir.path().join("with-attachment.eml");
        let raw_eml = concat!(
            "From: Sender <sender@example.com>\r\n",
            "To: Reader <reader@example.com>\r\n",
            "Subject: Attachment Test\r\n",
            "Message-ID: <mobile-attachment-e2e@example.com>\r\n",
            "MIME-Version: 1.0\r\n",
            "Content-Type: multipart/mixed; boundary=\"bnd123\"\r\n",
            "\r\n",
            "--bnd123\r\n",
            "Content-Type: text/plain; charset=utf-8\r\n",
            "\r\n",
            "See attached.\r\n",
            "--bnd123\r\n",
            "Content-Type: text/plain; name=\"../notes.txt\"\r\n",
            "Content-Disposition: attachment; filename=\"../notes.txt\"\r\n",
            "\r\n",
            "Hello mobile attachment!\r\n",
            "--bnd123--\r\n"
        );
        fs::write(&eml_path, raw_eml).unwrap();

        let host = clone_handles().unwrap();
        let folder = host.core.create_local_folder("Attachments", None).unwrap();
        let report = host
            .core
            .import_local_messages(&folder.id, &[eml_path])
            .unwrap();
        assert_eq!(report.imported, 1);

        let page = call_invoke(
            "emails_list",
            Some(json!({ "query": { "folderId": folder.id } })),
        );
        let email_id = page["data"]["items"][0]["id"].as_str().unwrap().to_owned();
        let detail = call_invoke("emails_get", Some(json!({ "emailId": email_id })));
        assert_eq!(detail["ok"], true);
        let attachment_id = detail["data"]["attachments"][0]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let exported = call_invoke(
            "attachments_export_to_cache",
            Some(json!({
                "emailId": email_id,
                "attachmentId": attachment_id,
            })),
        );
        assert_eq!(exported["ok"], true, "export failed: {exported}");
        let exported_path = PathBuf::from(exported["data"]["path"].as_str().unwrap());
        assert!(exported_path.starts_with(host.data_dir.join("attachment-cache")));
        assert!(!exported["data"]["fileName"].as_str().unwrap().contains('/'));
        assert!(
            !exported["data"]["fileName"]
                .as_str()
                .unwrap()
                .contains("..")
        );
        let content = fs::read(&exported_path).unwrap();
        assert_eq!(content, b"Hello mobile attachment!");

        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn android_secret_get_decoder_handles_absent_values_and_status_codes() {
        use secrets::{
            SECRET_STATUS_FAILED, SECRET_STATUS_LOCKED, SECRET_STATUS_OK,
            SECRET_STATUS_UNAVAILABLE, decode_encoded_secret_get,
        };

        assert_eq!(decode_encoded_secret_get(None), (SECRET_STATUS_OK, None));
        assert_eq!(
            decode_encoded_secret_get(Some("0:")),
            (SECRET_STATUS_OK, Some(""))
        );
        assert_eq!(
            decode_encoded_secret_get(Some("0:p@ss:word:测试\nline2")),
            (SECRET_STATUS_OK, Some("p@ss:word:测试\nline2"))
        );
        assert_eq!(
            decode_encoded_secret_get(Some("1:")),
            (SECRET_STATUS_LOCKED, None)
        );
        assert_eq!(
            decode_encoded_secret_get(Some("2:")),
            (SECRET_STATUS_UNAVAILABLE, None)
        );
        assert_eq!(
            decode_encoded_secret_get(Some("3:")),
            (SECRET_STATUS_FAILED, None)
        );
        assert_eq!(
            decode_encoded_secret_get(Some("unexpected")),
            (SECRET_STATUS_FAILED, None)
        );
    }

    #[test]
    fn attachments_add_files_attaches_sandboxed_file_and_blocks_internal_data_dir() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();

        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("mailx-data");
        let picked_dir = root.path().join("picked");
        fs::create_dir_all(&picked_dir).unwrap();
        assert_eq!(call_init(&data_dir)["ok"], true);

        let created_account = call_invoke(
            "accounts_create",
            Some(sample_imap_account_payload(closed_port())),
        );
        assert_eq!(
            created_account["ok"], true,
            "accounts_create failed: {created_account}"
        );
        let account_id = created_account["data"]["id"].as_str().unwrap().to_owned();

        let created_draft = call_invoke(
            "drafts_create",
            Some(json!({
                "request": {
                    "accountId": account_id,
                    "to": [],
                    "cc": [],
                    "bcc": [],
                    "subject": "Mobile attachment test",
                    "bodyHtml": "<p>Hello</p>",
                    "clientMutationId": Uuid::new_v4().to_string(),
                }
            })),
        );
        assert_eq!(
            created_draft["ok"], true,
            "drafts_create failed: {created_draft}"
        );
        let draft_id = created_draft["data"]["id"].as_str().unwrap().to_owned();
        let revision = created_draft["data"]["revision"].as_u64().unwrap();

        // 1) Valid file passed as percent-encoded file:// URI with explicit display filename override.
        let sample_file = picked_dir.join("cached uuid 01.bin");
        fs::write(&sample_file, b"hello mobile compose attachment").unwrap();
        let sample_slash = sample_file.to_string_lossy().replace('\\', "/");
        let encoded_uri = format!(
            "file://{}{}",
            if sample_slash.starts_with('/') {
                ""
            } else {
                "/"
            },
            sample_slash.replace(' ', "%20")
        );

        let attached = call_invoke(
            "attachments_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": revision,
                "files": [
                    {
                        "path": encoded_uri,
                        "fileName": "季度 报告.txt"
                    }
                ]
            })),
        );
        assert_eq!(
            attached["ok"], true,
            "attachments_add_files failed: {attached}"
        );
        let rev_after_add = attached["data"]["revision"].as_u64().unwrap();
        assert!(rev_after_add > revision);
        let attachments = attached["data"]["attachments"].as_array().unwrap();
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0]["fileName"], "季度 报告.txt");
        let attachment_id = attachments[0]["id"].as_str().unwrap().to_owned();

        // 1.5) Export draft attachment to sandboxed cache for pre-send preview.
        let exported = call_invoke(
            "draft_attachments_export_to_cache",
            Some(json!({
                "draftId": draft_id,
                "attachmentId": attachment_id,
            })),
        );
        assert_eq!(
            exported["ok"], true,
            "draft_attachments_export_to_cache failed: {exported}"
        );
        let exported_path = exported["data"]["path"].as_str().unwrap();
        assert_eq!(exported["data"]["fileName"], "季度 报告.txt");
        assert_eq!(
            fs::read(exported_path).unwrap(),
            b"hello mobile compose attachment"
        );

        // 2) Reject internal data_dir files such as mailx.sqlite3.
        let db_path = data_dir.join("mailx.sqlite3");
        let blocked_db = call_invoke(
            "attachments_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": rev_after_add,
                "files": [{ "path": db_path.to_string_lossy() }]
            })),
        );
        assert_eq!(blocked_db["ok"], false);
        assert_eq!(blocked_db["error"]["code"], "validation");

        // 3) Reject directories, content:// URIs, and missing files.
        let blocked_dir = call_invoke(
            "attachments_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": rev_after_add,
                "files": [{ "path": picked_dir.to_string_lossy() }]
            })),
        );
        assert_eq!(blocked_dir["ok"], false);
        assert_eq!(blocked_dir["error"]["code"], "validation");

        let blocked_scheme = call_invoke(
            "attachments_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": rev_after_add,
                "files": [{ "path": "content://com.android.providers/document/1" }]
            })),
        );
        assert_eq!(blocked_scheme["ok"], false);
        assert_eq!(blocked_scheme["error"]["code"], "validation");

        let blocked_encoded_authority = call_invoke(
            "attachments_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": rev_after_add,
                "files": [{ "path": "file://%2Ftmp%2Fescape.txt" }]
            })),
        );
        assert_eq!(blocked_encoded_authority["ok"], false);
        assert_eq!(blocked_encoded_authority["error"]["code"], "validation");

        let missing_file = call_invoke(
            "attachments_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": rev_after_add,
                "files": [{ "path": picked_dir.join("missing.pdf").to_string_lossy() }]
            })),
        );
        assert_eq!(missing_file["ok"], false);
        assert_eq!(missing_file["error"]["code"], "storageUnavailable");

        // 4) Remove attachment cleanly via shared host-rpc command.
        let removed = call_invoke(
            "attachments_remove",
            Some(json!({
                "request": {
                    "draftId": draft_id,
                    "attachmentId": attachment_id,
                    "expectedRevision": rev_after_add
                }
            })),
        );
        assert_eq!(removed["ok"], true, "attachments_remove failed: {removed}");
        assert_eq!(removed["data"]["attachments"].as_array().unwrap().len(), 0);

        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn e2ee_backup_export_preview_and_import_round_trip_sandboxed() {
        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        assert_eq!(call_init(&data_dir)["ok"], true);

        // Create a local mail tag so the backup carries verifiable synced content.
        let created_tag = call_invoke(
            "tags_create",
            Some(json!({
                "request": {
                    "name": "VIP Backup",
                    "color": "#2563eb"
                }
            })),
        );
        assert_eq!(created_tag["ok"], true, "tags_create failed: {created_tag}");
        let tag_id = created_tag["data"]["id"].as_str().unwrap().to_owned();

        // 1) Export encrypted .mailxbak to sandboxed attachment-cache.
        let exported = call_invoke(
            "e2ee_backup_export_to_cache",
            Some(json!({
                "passphrase": "correct horse battery staple",
                "includeSecrets": false
            })),
        );
        assert_eq!(
            exported["ok"], true,
            "e2ee_backup_export_to_cache failed: {exported}"
        );
        let backup_path = exported["data"]["path"].as_str().unwrap().to_owned();
        assert!(backup_path.ends_with(".mailxbak"));
        assert!(backup_path.contains("attachment-cache"));

        // 2) Wrong passphrase fails closed with syncPassphraseInvalid.
        let bad_preview = call_invoke(
            "e2ee_backup_preview_file",
            Some(json!({
                "path": backup_path,
                "passphrase": "wrong passphrase"
            })),
        );
        assert_eq!(bad_preview["ok"], false);
        assert_eq!(bad_preview["error"]["code"], "syncPassphraseInvalid");

        // 3) Reject internal SQLite file outside allowed cache dir.
        let db_path = data_dir.join("mailx.sqlite3");
        let blocked_db = call_invoke(
            "e2ee_backup_preview_file",
            Some(json!({
                "path": db_path.to_string_lossy(),
                "passphrase": "correct horse battery staple"
            })),
        );
        assert_eq!(blocked_db["ok"], false);
        assert_eq!(blocked_db["error"]["code"], "validation");

        // 4) Correct passphrase previews remoteTagCount >= 1.
        let preview = call_invoke(
            "e2ee_backup_preview_file",
            Some(json!({
                "path": backup_path,
                "passphrase": "correct horse battery staple"
            })),
        );
        assert_eq!(
            preview["ok"], true,
            "e2ee_backup_preview_file failed: {preview}"
        );
        assert!(preview["data"]["remoteTagCount"].as_u64().unwrap() >= 1);

        // 5) Delete tag locally and restore via e2ee_backup_import_file (preferRemote).
        let del = call_invoke("tags_delete", Some(json!({ "id": tag_id })));
        assert_eq!(del["ok"], true);
        let imported = call_invoke(
            "e2ee_backup_import_file",
            Some(json!({
                "path": backup_path,
                "passphrase": "correct horse battery staple",
                "strategy": "preferRemote"
            })),
        );
        assert_eq!(
            imported["ok"], true,
            "e2ee_backup_import_file failed: {imported}"
        );
        assert!(imported["data"]["appliedRecords"].as_u64().unwrap() >= 1);
        let tags_after = call_invoke("tags_list", None);
        assert_eq!(tags_after["ok"], true);
        let restored = tags_after["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "VIP Backup");
        assert!(restored, "expected VIP Backup tag to be restored");

        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn e2ee_gist_sync_and_tls_handshake_survive_512kb_caller_stack() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        assert_eq!(call_init(&data_dir)["ok"], true);

        // 1) Raw TCP listener simulating a TLS endpoint that closes immediately after
        // accepting, driving `e2ee_sync_test_connection` all the way through
        // `GistTransport -> http::send_inner -> upgrade_tls_on -> tokio_rustls::Connect`.
        let tls_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let tls_port = tls_listener.local_addr().unwrap().port();
        let tls_stop = Arc::new(AtomicBool::new(false));
        let tls_stop_bg = Arc::clone(&tls_stop);
        let tls_thread = std::thread::spawn(move || {
            let _ = tls_listener.set_nonblocking(true);
            while !tls_stop_bg.load(Ordering::Relaxed) {
                match tls_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let mut buf = [0u8; 512];
                        let _ = stream.read(&mut buf);
                        // Send a TLS fatal alert (handshake_failure) so rustls completes
                        // MidHandshake::poll cleanly with an error instead of hanging.
                        let _ = stream.write_all(&[0x15, 0x03, 0x03, 0x00, 0x02, 0x02, 0x28]);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        // 2) Minimal HTTP mock Gist server supporting GET/POST/PATCH so `setup_or_unlock`
        // + `run_sync_internal_locked` + `execute_sync_loop` execute end-to-end.
        let http_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let http_port = http_listener.local_addr().unwrap().port();
        let http_stop = Arc::new(AtomicBool::new(false));
        let http_stop_bg = Arc::clone(&http_stop);
        let stored_content = Arc::new(Mutex::new(Option::<String>::None));
        let stored_bg = Arc::clone(&stored_content);
        let http_thread = std::thread::spawn(move || {
            let _ = http_listener.set_nonblocking(true);
            while !http_stop_bg.load(Ordering::Relaxed) {
                match http_listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut raw = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let mut header_end = None;
                        let mut content_len = 0usize;
                        loop {
                            let Ok(n) = stream.read(&mut chunk) else {
                                break;
                            };
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&chunk[..n]);
                            if header_end.is_none()
                                && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                            {
                                header_end = Some(pos + 4);
                                let hdr = String::from_utf8_lossy(&raw[..pos]);
                                for line in hdr.lines() {
                                    if let Some(v) =
                                        line.to_ascii_lowercase().strip_prefix("content-length:")
                                    {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                            if let Some(end) = header_end
                                && raw.len() >= end + content_len
                            {
                                break;
                            }
                        }
                        let req_str = String::from_utf8_lossy(&raw);
                        let first_line = req_str.lines().next().unwrap_or("");
                        let method = first_line.split_whitespace().next().unwrap_or("GET");
                        let body_slice = header_end
                            .map(|end| &raw[end..raw.len().min(end + content_len)])
                            .unwrap_or(&[]);

                        let (status, resp_body) = match method {
                            "GET" => {
                                let content = stored_bg.lock().unwrap().clone();
                                if let Some(text) = content {
                                    (
                                        "200 OK",
                                        json!({
                                            "id": "testgist123",
                                            "updated_at": "2026-12-28T00:00:00Z",
                                            "files": {
                                                "mailx-sync.v1.json": {
                                                    "content": text,
                                                    "truncated": false
                                                }
                                            }
                                        })
                                        .to_string(),
                                    )
                                } else {
                                    (
                                        "200 OK",
                                        json!({
                                            "id": "testgist123",
                                            "updated_at": "2026-12-28T00:00:00Z",
                                            "files": {}
                                        })
                                        .to_string(),
                                    )
                                }
                            }
                            "POST" | "PATCH" => {
                                if let Ok(v) =
                                    serde_json::from_slice::<serde_json::Value>(body_slice)
                                    && let Some(c) =
                                        v["files"]["mailx-sync.v1.json"]["content"].as_str()
                                {
                                    *stored_bg.lock().unwrap() = Some(c.to_owned());
                                }
                                let content = stored_bg.lock().unwrap().clone().unwrap_or_default();
                                (
                                    "200 OK",
                                    json!({
                                        "id": "testgist123",
                                        "updated_at": "2026-12-28T00:00:01Z",
                                        "files": {
                                            "mailx-sync.v1.json": {
                                                "content": content,
                                                "truncated": false
                                            }
                                        }
                                    })
                                    .to_string(),
                                )
                            }
                            _ => ("405 Method Not Allowed", "{}".to_owned()),
                        };

                        let resp = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
                            resp_body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        // 3) Run the exact iOS GCD 512 KiB caller thread stack simulation in debug mode.
        let caller = std::thread::Builder::new()
            .name("gcd-512k".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                // Step A: Exercise TLS handshake path on 512 KiB caller stack.
                let tls_test = call_invoke(
                    "e2ee_sync_test_connection",
                    Some(json!({
                        "request": {
                            "backend": {
                                "kind": "githubGist",
                                "gistId": "testgist123",
                                "filename": "mailx-sync.v1.json",
                                "apiUrl": format!("https://127.0.0.1:{tls_port}"),
                                "token": { "action": "replace", "value": "ghp_test" },
                                "allowInsecureHttp": false,
                                "trustedCertificate": null
                            },
                            "route": { "kind": "direct" },
                            "routePassword": { "action": "keep" }
                        }
                    })),
                );
                assert_eq!(
                    tls_test["ok"], true,
                    "expected clean TLS test response without stack overflow: {tls_test}"
                );
                assert_eq!(tls_test["data"]["reachable"], false);

                // Step B: Save HTTP mock Gist config, unlock/create vault, then sync now.
                let saved = call_invoke(
                    "e2ee_sync_save_config",
                    Some(json!({
                        "request": {
                            "backend": {
                                "kind": "githubGist",
                                "gistId": "testgist123",
                                "filename": "mailx-sync.v1.json",
                                "apiUrl": format!("http://127.0.0.1:{http_port}"),
                                "token": { "action": "replace", "value": "ghp_test" },
                                "allowInsecureHttp": true,
                                "trustedCertificate": null
                            },
                            "categories": {
                                "accounts": true,
                                "secrets": false,
                                "composeAssets": true,
                                "organize": true,
                                "preferences": true,
                                "networkRoutes": true
                            },
                            "autoSync": false,
                            "route": { "kind": "direct" },
                            "routePassword": { "action": "keep" }
                        }
                    })),
                );
                assert_eq!(saved["ok"], true, "e2ee_sync_save_config failed: {saved}");

                let unlocked = call_invoke(
                    "e2ee_sync_setup_or_unlock",
                    Some(json!({
                        "request": {
                            "passphrase": "stack safe gist passphrase",
                            "confirmMerge": null
                        }
                    })),
                );
                assert_eq!(
                    unlocked["ok"], true,
                    "e2ee_sync_setup_or_unlock failed: {unlocked}"
                );
                assert_eq!(unlocked["data"]["state"], "ready");

                let synced = call_invoke("e2ee_sync_run_now", None);
                assert_eq!(synced["ok"], true, "e2ee_sync_run_now failed: {synced}");
            })
            .unwrap();

        caller
            .join()
            .expect("512 KiB GCD-sized caller thread panicked or overflowed stack");

        tls_stop.store(true, Ordering::Relaxed);
        http_stop.store(true, Ordering::Relaxed);
        let _ = tls_thread.join();
        let _ = http_thread.join();
        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn inline_images_add_preview_and_sandbox_validation() {
        const TINY_PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];

        let _lock = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();

        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("mailx-data");
        let picked_dir = root.path().join("picked");
        fs::create_dir_all(&picked_dir).unwrap();
        assert_eq!(call_init(&data_dir)["ok"], true);

        let created_account = call_invoke(
            "accounts_create",
            Some(sample_imap_account_payload(closed_port())),
        );
        assert_eq!(
            created_account["ok"], true,
            "accounts_create failed: {created_account}"
        );
        let account_id = created_account["data"]["id"].as_str().unwrap().to_owned();

        let created_draft = call_invoke(
            "drafts_create",
            Some(json!({
                "request": {
                    "accountId": account_id,
                    "to": [],
                    "cc": [],
                    "bcc": [],
                    "subject": "Inline test",
                    "bodyHtml": "<p>Hello</p>",
                    "clientMutationId": "00000000-0000-4000-8000-000000000201"
                }
            })),
        );
        assert_eq!(
            created_draft["ok"], true,
            "drafts_create failed: {created_draft}"
        );
        let draft_id = created_draft["data"]["id"].as_str().unwrap().to_owned();
        let revision = created_draft["data"]["revision"].as_u64().unwrap();

        // 1) Valid 1x1 PNG inserted as inline image.
        let png_file = picked_dir.join("photo.png");
        fs::write(&png_file, TINY_PNG).unwrap();
        let added = call_invoke(
            "inline_images_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": revision,
                "files": [{
                    "path": png_file.to_string_lossy(),
                    "fileName": "photo.png"
                }]
            })),
        );
        assert_eq!(added["ok"], true, "inline_images_add_files failed: {added}");
        let inserted = added["data"]["inserted"].as_array().unwrap();
        assert_eq!(inserted.len(), 1);
        let attachment_id = inserted[0]["attachmentId"].as_str().unwrap().to_owned();
        let content_id = inserted[0]["contentId"].as_str().unwrap().to_owned();
        assert!(!content_id.is_empty());
        let draft_attachments = added["data"]["draft"]["attachments"].as_array().unwrap();
        assert_eq!(draft_attachments.len(), 1);
        assert_eq!(draft_attachments[0]["inline"], true);
        let rev_after_add = added["data"]["draft"]["revision"].as_u64().unwrap();

        // 2) Preview returns a valid data URI for the inline image.
        let preview = call_invoke(
            "inline_image_preview_data_uri",
            Some(json!({
                "draftId": draft_id,
                "attachmentId": attachment_id
            })),
        );
        assert_eq!(
            preview["ok"], true,
            "inline_image_preview_data_uri failed: {preview}"
        );
        assert_eq!(preview["data"]["mediaType"], "image/png");
        let data_uri = preview["data"]["dataUri"].as_str().unwrap();
        assert!(
            data_uri.starts_with("data:image/png;base64,"),
            "unexpected data URI: {data_uri}"
        );

        // 3) Reject unsupported SVG inline image.
        let svg_file = picked_dir.join("vector.svg");
        fs::write(&svg_file, b"<svg xmlns='http://www.w3.org/2000/svg'></svg>").unwrap();
        let rejected_svg = call_invoke(
            "inline_images_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": rev_after_add,
                "files": [{
                    "path": svg_file.to_string_lossy(),
                    "fileName": "vector.svg"
                }]
            })),
        );
        assert_eq!(rejected_svg["ok"], false);
        assert_eq!(rejected_svg["error"]["code"], "unsupportedImage");

        // 4) Reject internal data_dir path (sandbox boundary).
        let internal_png = data_dir.join("internal.png");
        fs::write(&internal_png, TINY_PNG).unwrap();
        let blocked_internal = call_invoke(
            "inline_images_add_files",
            Some(json!({
                "draftId": draft_id,
                "expectedRevision": rev_after_add,
                "files": [{ "path": internal_png.to_string_lossy() }]
            })),
        );
        assert_eq!(blocked_internal["ok"], false);
        assert_eq!(blocked_internal["error"]["code"], "validation");

        let _ = take_json(mailx_shutdown());
    }

    #[test]
    fn mobile_oauth_begin_deliver_and_cancel_roundtrip() {
        let _guard = test_lock();
        let _ = take_json(mailx_shutdown());
        install_test_secrets();
        let tmp = tempfile::tempdir().unwrap();
        let init = call_init(tmp.path());
        assert_eq!(init["ok"], true, "init failed: {init}");

        let started = call_invoke(
            "accounts_oauth_begin_mobile",
            Some(json!({
                "providerId": "microsoft-personal",
                "route": { "kind": "direct" }
            })),
        );
        assert_eq!(started["ok"], true, "begin_mobile failed: {started}");
        let session_id = started["data"]["sessionId"].as_str().unwrap().to_owned();
        let auth_url = started["data"]["authorizationUrl"].as_str().unwrap();
        assert!(
            auth_url.contains("redirect_uri=mailx%3A%2F%2Foauth%2Fcallback"),
            "unexpected authorizationUrl: {auth_url}"
        );
        assert!(
            auth_url.contains("code_challenge_method=S256"),
            "missing PKCE S256 in authorizationUrl: {auth_url}"
        );

        let bad_callback = call_invoke(
            "accounts_oauth_deliver_callback",
            Some(json!({
                "sessionId": session_id,
                "callbackUrl": "not a url"
            })),
        );
        assert_eq!(bad_callback["ok"], false);
        assert_eq!(bad_callback["error"]["code"], "oauthInvalidResponse");

        let cancelled = call_invoke(
            "accounts_oauth_cancel",
            Some(json!({ "sessionId": session_id })),
        );
        assert_eq!(cancelled["ok"], true, "cancel failed: {cancelled}");

        let _ = take_json(mailx_shutdown());
    }
}
