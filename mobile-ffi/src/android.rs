//! Android JNI bindings for `mailx-mobile-ffi`.
//!
//! Connects Kotlin (`com.mailxapp.mobile.bridge.MailxNativeBridge`) directly to
//! `mailx-mobile-ffi` without a C/C++ wrapper layer, initializes
//! `rustls-platform-verifier`'s Android JVM/Context handles, installs system CA
//! root certificates into `mailx-core`'s platform TLS fallback, and bridges
//! Android Keystore secrets and `CoreEvent` emissions safely across attached
//! Tokio worker threads using only bootstrap JDK JNI signatures.

use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::slice;
use std::sync::{Arc, Mutex, OnceLock};

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{Global, JByteArray, JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::jint;
use jni::{Env, EnvUnowned, JavaVM, jni_sig, jni_str};
use mailx_core::AppError;

use crate::body_protocol::{self, MailxBodyResponse};
use crate::secrets::{SECRET_STATUS_FAILED, SECRET_STATUS_OK, decode_encoded_secret_get};
use crate::{
    api_result_string, clone_handles, init_inner, invoke_inner, mailx_set_event_listener,
    mailx_set_secret_store, shutdown_inner,
};

struct AndroidPlatformHandle {
    vm: JavaVM,
    callbacks: Global<JObject<'static>>,
}

struct BodyResponseGuard(Option<MailxBodyResponse>);

impl BodyResponseGuard {
    fn new(response: MailxBodyResponse) -> Self {
        Self(Some(response))
    }

    fn as_ref(&self) -> &MailxBodyResponse {
        self.0.as_ref().expect("BodyResponseGuard holds response")
    }
}

impl Drop for BodyResponseGuard {
    fn drop(&mut self) {
        if let Some(response) = self.0.take() {
            unsafe { body_protocol::free_body_response(response) };
        }
    }
}

fn android_platform_slot() -> &'static Mutex<Option<Arc<AndroidPlatformHandle>>> {
    static PLATFORM: OnceLock<Mutex<Option<Arc<AndroidPlatformHandle>>>> = OnceLock::new();
    PLATFORM.get_or_init(|| Mutex::new(None))
}

fn clone_platform_handle() -> Option<Arc<AndroidPlatformHandle>> {
    android_platform_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

fn read_optional_jstring(
    env: &Env<'_>,
    value: &JString<'_>,
) -> Result<Option<String>, jni::errors::Error> {
    if value.is_null() {
        return Ok(None);
    }
    value.try_to_string(env).map(Some)
}

fn clear_pending_exception(env: &mut Env<'_>) {
    if env.exception_check() {
        env.exception_clear();
    }
}

extern "C" fn android_event_trampoline(ptr: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if ptr.is_null() {
            return;
        }
        let Ok(json) = unsafe { CStr::from_ptr(ptr) }.to_str() else {
            return;
        };
        let Some(handle) = clone_platform_handle() else {
            return;
        };
        let _ =
            handle
                .vm
                .attach_current_thread_for_scope(|env| -> Result<(), jni::errors::Error> {
                    let jjson = JString::from_str(env, json)?;
                    let res = env.call_method(
                        &handle.callbacks,
                        jni_str!("onCoreEvent"),
                        jni_sig!((JString) -> void),
                        &[JValue::Object(&jjson)],
                    );
                    if res.is_err() {
                        clear_pending_exception(env);
                    }
                    Ok(())
                });
    }));
}

extern "C" fn android_secret_get(key_ptr: *const c_char, out_value: *mut *mut c_char) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if key_ptr.is_null() || out_value.is_null() {
            return SECRET_STATUS_FAILED;
        }
        unsafe { *out_value = ptr::null_mut() };
        let Ok(key) = unsafe { CStr::from_ptr(key_ptr) }.to_str() else {
            return SECRET_STATUS_FAILED;
        };
        let Some(handle) = clone_platform_handle() else {
            return crate::SECRET_STATUS_UNAVAILABLE;
        };

        let result = handle.vm.attach_current_thread_for_scope(
            |env| -> Result<(i32, Option<String>), jni::errors::Error> {
                let jkey = JString::from_str(env, key)?;
                let call_res = env.call_method(
                    &handle.callbacks,
                    jni_str!("secretGet"),
                    jni_sig!((JString) -> JString),
                    &[JValue::Object(&jkey)],
                );
                let obj = match call_res {
                    Ok(val) => val.l()?,
                    Err(err) => {
                        clear_pending_exception(env);
                        return Err(err);
                    }
                };
                if obj.is_null() {
                    return Ok((SECRET_STATUS_OK, None));
                }
                let jstr = env.cast_local::<JString>(obj)?;
                let encoded = jstr.try_to_string(env)?;
                let (status, secret) = decode_encoded_secret_get(Some(&encoded));
                Ok((status, secret.map(str::to_owned)))
            },
        );

        match result {
            Ok((SECRET_STATUS_OK, Some(secret))) => match CString::new(secret) {
                Ok(cstr) => {
                    unsafe { *out_value = cstr.into_raw() };
                    SECRET_STATUS_OK
                }
                Err(_) => SECRET_STATUS_FAILED,
            },
            Ok((status, None)) => status,
            Ok((status, Some(_))) => status,
            Err(_) => SECRET_STATUS_FAILED,
        }
    }))
    .unwrap_or(SECRET_STATUS_FAILED)
}

extern "C" fn android_secret_set(key_ptr: *const c_char, value_ptr: *const c_char) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if key_ptr.is_null() || value_ptr.is_null() {
            return SECRET_STATUS_FAILED;
        }
        let Ok(key) = unsafe { CStr::from_ptr(key_ptr) }.to_str() else {
            return SECRET_STATUS_FAILED;
        };
        let Ok(value) = unsafe { CStr::from_ptr(value_ptr) }.to_str() else {
            return SECRET_STATUS_FAILED;
        };
        let Some(handle) = clone_platform_handle() else {
            return crate::SECRET_STATUS_UNAVAILABLE;
        };

        handle
            .vm
            .attach_current_thread_for_scope(|env| -> Result<i32, jni::errors::Error> {
                let jkey = JString::from_str(env, key)?;
                let jval = JString::from_str(env, value)?;
                match env.call_method(
                    &handle.callbacks,
                    jni_str!("secretSet"),
                    jni_sig!((JString, JString) -> jint),
                    &[JValue::Object(&jkey), JValue::Object(&jval)],
                ) {
                    Ok(val) => val.i(),
                    Err(err) => {
                        clear_pending_exception(env);
                        Err(err)
                    }
                }
            })
            .unwrap_or(SECRET_STATUS_FAILED)
    }))
    .unwrap_or(SECRET_STATUS_FAILED)
}

extern "C" fn android_secret_delete(key_ptr: *const c_char) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if key_ptr.is_null() {
            return SECRET_STATUS_FAILED;
        }
        let Ok(key) = unsafe { CStr::from_ptr(key_ptr) }.to_str() else {
            return SECRET_STATUS_FAILED;
        };
        let Some(handle) = clone_platform_handle() else {
            return crate::SECRET_STATUS_UNAVAILABLE;
        };

        handle
            .vm
            .attach_current_thread_for_scope(|env| -> Result<i32, jni::errors::Error> {
                let jkey = JString::from_str(env, key)?;
                match env.call_method(
                    &handle.callbacks,
                    jni_str!("secretDelete"),
                    jni_sig!((JString) -> jint),
                    &[JValue::Object(&jkey)],
                ) {
                    Ok(val) => val.i(),
                    Err(err) => {
                        clear_pending_exception(env);
                        Err(err)
                    }
                }
            })
            .unwrap_or(SECRET_STATUS_FAILED)
    }))
    .unwrap_or(SECRET_STATUS_FAILED)
}

extern "C" fn android_secret_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
            drop(CString::from_raw(ptr));
        }));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mailxapp_mobile_bridge_MailxNativeBridge_nativeConfigurePlatform<
    'caller,
>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    context: JObject<'caller>,
    callbacks: JObject<'caller>,
    root_certs: JObjectArray<'caller, JByteArray<'caller>>,
) -> jint {
    unowned_env
        .with_env(|env| -> Result<jint, jni::errors::Error> {
            if context.is_null() {
                return Err(jni::errors::Error::NullPtr("context"));
            }
            if callbacks.is_null() {
                return Err(jni::errors::Error::NullPtr("callbacks"));
            }

            rustls_platform_verifier::android::init_with_env(env, context)?;

            let mut der_certs = Vec::new();
            if !root_certs.is_null() {
                let count = root_certs.len(env)?;
                der_certs.reserve(count);
                for idx in 0..count {
                    env.with_local_frame(4, |env| -> Result<(), jni::errors::Error> {
                        let cert_arr = root_certs.get_element(env, idx)?;
                        if !cert_arr.is_null() {
                            let bytes = env.convert_byte_array(&cert_arr)?;
                            if !bytes.is_empty() {
                                der_certs.push(bytes);
                            }
                        }
                        Ok(())
                    })?;
                }
            }
            let installed = mailx_core::install_platform_tls_root_certs(der_certs);

            let handle = Arc::new(AndroidPlatformHandle {
                vm: env.get_java_vm()?,
                callbacks: env.new_global_ref(&callbacks)?,
            });
            {
                let mut guard = android_platform_slot()
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                *guard = Some(handle);
            }

            mailx_set_secret_store(
                Some(android_secret_get),
                Some(android_secret_set),
                Some(android_secret_delete),
                Some(android_secret_free),
            );
            mailx_set_event_listener(Some(android_event_trampoline));

            Ok(jint::try_from(installed).unwrap_or(jint::MAX))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mailxapp_mobile_bridge_MailxNativeBridge_nativeClearEventListener<
    'caller,
>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) {
    unowned_env
        .with_env(|_env| -> Result<(), jni::errors::Error> {
            mailx_set_event_listener(None);
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mailxapp_mobile_bridge_MailxNativeBridge_nativeInit<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    data_dir: JString<'caller>,
) -> JString<'caller> {
    unowned_env
        .with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
            let json = match read_optional_jstring(env, &data_dir)? {
                Some(dir) => api_result_string(init_inner(&dir)),
                None => api_result_string::<crate::MobileHostStatus>(Err(AppError::validation(
                    "dataDir",
                ))),
            };
            JString::from_str(env, json)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mailxapp_mobile_bridge_MailxNativeBridge_nativeShutdown<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
) -> JString<'caller> {
    unowned_env
        .with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
            let json = api_result_string(Ok(shutdown_inner()));
            JString::from_str(env, json)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mailxapp_mobile_bridge_MailxNativeBridge_nativeInvoke<'caller>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    command: JString<'caller>,
    payload_json: JString<'caller>,
) -> JString<'caller> {
    unowned_env
        .with_env(|env| -> Result<JString<'caller>, jni::errors::Error> {
            let cmd = read_optional_jstring(env, &command)?;
            let payload = read_optional_jstring(env, &payload_json)?;
            let json = match cmd {
                Some(cmd) => api_result_string(invoke_inner(&cmd, payload.as_deref())),
                None => {
                    api_result_string::<serde_json::Value>(Err(AppError::validation("command")))
                }
            };
            JString::from_str(env, json)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_mailxapp_mobile_bridge_MailxNativeBridge_nativeBodyFetch<
    'caller,
>(
    mut unowned_env: EnvUnowned<'caller>,
    _class: JClass<'caller>,
    url: JString<'caller>,
) -> JObjectArray<'caller, JObject<'caller>> {
    unowned_env
        .with_env(
            |env| -> Result<JObjectArray<'caller, JObject<'caller>>, jni::errors::Error> {
                let guard = BodyResponseGuard::new(match read_optional_jstring(env, &url)? {
                    Some(raw_url) => match clone_handles() {
                        Ok(host) => {
                            let body_protocol = host.body_protocol.clone();
                            let core = host.core.clone();
                            let settings = host.settings.clone();
                            crate::block_on_tokio(&host.runtime, move || {
                                Box::pin(async move {
                                    crate::body_protocol::SendBodyResponse(
                                        body_protocol.fetch(&core, &settings, &raw_url).await,
                                    )
                                })
                            })
                            .map(|wrapped| wrapped.0)
                            .unwrap_or_else(|_| MailxBodyResponse::not_found())
                        }
                        Err(_) => MailxBodyResponse::not_found(),
                    },
                    None => MailxBodyResponse::not_found(),
                });
                let response = guard.as_ref();

                let status_str = JString::from_str(env, response.status.to_string())?;
                let mime = if response.mime_type.is_null() {
                    "application/octet-stream"
                } else {
                    unsafe { CStr::from_ptr(response.mime_type) }
                        .to_str()
                        .unwrap_or("application/octet-stream")
                };
                let csp = if response.csp.is_null() {
                    "default-src 'none'"
                } else {
                    unsafe { CStr::from_ptr(response.csp) }
                        .to_str()
                        .unwrap_or("default-src 'none'")
                };
                let body_slice = if !response.body_ptr.is_null() && response.body_len > 0 {
                    unsafe { slice::from_raw_parts(response.body_ptr, response.body_len) }
                } else {
                    &[]
                };

                let mime_j = JString::from_str(env, mime)?;
                let csp_j = JString::from_str(env, csp)?;
                let body_j = env.byte_array_from_slice(body_slice)?;

                let out = JObjectArray::<JObject>::new(env, 4, JObject::null())?;
                out.set_element(env, 0, &status_str)?;
                out.set_element(env, 1, &mime_j)?;
                out.set_element(env, 2, &csp_j)?;
                out.set_element(env, 3, &body_j)?;
                Ok(out)
            },
        )
        .resolve::<ThrowRuntimeExAndDefault>()
}
