//! Host-injected platform secret store (iOS Keychain / Android Keystore) over C callbacks.
//!
//! Fails closed (`SecretStoreError::Unavailable`) if callbacks are not registered
//! and maps integer status codes without crossing raw OS error strings across FFI.

use std::ffi::{CStr, CString, c_char};
use std::ptr;
use std::sync::{Mutex, OnceLock};

use mailx_core::secrets::{SecretStore, SecretStoreError, SecretValue};

pub type MailxSecretGetCallback = extern "C" fn(*const c_char, *mut *mut c_char) -> i32;
pub type MailxSecretSetCallback = extern "C" fn(*const c_char, *const c_char) -> i32;
pub type MailxSecretDeleteCallback = extern "C" fn(*const c_char) -> i32;
pub type MailxHostStringFreeCallback = extern "C" fn(*mut c_char);

pub const SECRET_STATUS_OK: i32 = 0;
pub const SECRET_STATUS_LOCKED: i32 = 1;
pub const SECRET_STATUS_UNAVAILABLE: i32 = 2;
pub const SECRET_STATUS_FAILED: i32 = 3;

/// Decodes the status-prefixed secret string returned across JNI from Android:
/// - `None` -> `(SECRET_STATUS_OK, None)` (absent)
/// - `Some("0:<secret>")` -> `(SECRET_STATUS_OK, Some("<secret>"))`
/// - `Some("1:")` -> `(SECRET_STATUS_LOCKED, None)`
/// - `Some("2:")` -> `(SECRET_STATUS_UNAVAILABLE, None)`
/// - anything else -> `(SECRET_STATUS_FAILED, None)`
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn decode_encoded_secret_get(encoded: Option<&str>) -> (i32, Option<&str>) {
    let Some(raw) = encoded else {
        return (SECRET_STATUS_OK, None);
    };
    if let Some(secret) = raw.strip_prefix("0:") {
        (SECRET_STATUS_OK, Some(secret))
    } else if raw == "1:" {
        (SECRET_STATUS_LOCKED, None)
    } else if raw == "2:" {
        (SECRET_STATUS_UNAVAILABLE, None)
    } else {
        (SECRET_STATUS_FAILED, None)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SecretCallbacks {
    pub get: MailxSecretGetCallback,
    pub set: MailxSecretSetCallback,
    pub delete: MailxSecretDeleteCallback,
    pub free_str: MailxHostStringFreeCallback,
}

fn secret_callbacks_slot() -> &'static Mutex<Option<SecretCallbacks>> {
    static CALLBACKS: OnceLock<Mutex<Option<SecretCallbacks>>> = OnceLock::new();
    CALLBACKS.get_or_init(|| Mutex::new(None))
}

pub(crate) fn set_callbacks(callbacks: Option<SecretCallbacks>) {
    let mut guard = secret_callbacks_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = callbacks;
}

pub(crate) fn has_callbacks() -> bool {
    secret_callbacks_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some()
}

fn get_callbacks() -> Result<SecretCallbacks, SecretStoreError> {
    secret_callbacks_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .ok_or(SecretStoreError::Unavailable)
}

fn map_status(code: i32) -> Result<(), SecretStoreError> {
    match code {
        SECRET_STATUS_OK => Ok(()),
        SECRET_STATUS_LOCKED => Err(SecretStoreError::Locked),
        SECRET_STATUS_UNAVAILABLE => Err(SecretStoreError::Unavailable),
        _ => Err(SecretStoreError::Failed),
    }
}

/// Delegates all credential reads and writes to the mobile host's native keystore.
pub(crate) struct PlatformSecretStore;

impl SecretStore for PlatformSecretStore {
    fn get(&self, key: &str) -> Result<Option<SecretValue>, SecretStoreError> {
        let callbacks = get_callbacks()?;
        let key_c = CString::new(key).map_err(|_| SecretStoreError::Failed)?;
        let mut out_ptr: *mut c_char = ptr::null_mut();
        let status = (callbacks.get)(key_c.as_ptr(), &mut out_ptr);
        if status != SECRET_STATUS_OK {
            if !out_ptr.is_null() {
                (callbacks.free_str)(out_ptr);
            }
            return Err(map_status(status).unwrap_err());
        }
        if out_ptr.is_null() {
            return Ok(None);
        }
        let parsed = unsafe { CStr::from_ptr(out_ptr) }
            .to_str()
            .map(|s| SecretValue::new(s.to_owned()))
            .map_err(|_| SecretStoreError::Failed);
        (callbacks.free_str)(out_ptr);
        parsed.map(Some)
    }

    fn set(&self, key: &str, value: &SecretValue) -> Result<(), SecretStoreError> {
        let callbacks = get_callbacks()?;
        let key_c = CString::new(key).map_err(|_| SecretStoreError::Failed)?;
        let val_c = CString::new(value.expose_secret()).map_err(|_| SecretStoreError::Failed)?;
        let status = (callbacks.set)(key_c.as_ptr(), val_c.as_ptr());
        map_status(status)
    }

    fn delete(&self, key: &str) -> Result<(), SecretStoreError> {
        let callbacks = get_callbacks()?;
        let key_c = CString::new(key).map_err(|_| SecretStoreError::Failed)?;
        let status = (callbacks.delete)(key_c.as_ptr());
        map_status(status)
    }
}
