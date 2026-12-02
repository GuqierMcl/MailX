//! Read contact boundaries alongside WebView2, which retains its normal input handling.
#![allow(unsafe_code)]
use std::ffi::c_void;
use tauri::WebviewWindow;

unsafe extern "C" {
    fn mailx_attach_touchpad(
        hwnd: *mut c_void,
        context: *mut c_void,
        event: extern "C" fn(*mut c_void, i32),
        drop_context: extern "C" fn(*mut c_void),
    ) -> i32;
}

extern "C" fn boundary(context: *mut c_void, phase: i32) {
    let kind = match phase {
        1 => "begin",
        2 => "end",
        3 => "hold",
        4 => "resume",
        _ => "cancel",
    };
    // The subclass owns the box until WM_NCDESTROY. Input callbacks run on the UI thread.
    super::notify(unsafe { &*context.cast::<WebviewWindow>() }, kind, None);
}

extern "C" fn drop_context(context: *mut c_void) {
    // Called exactly once, either on registration failure or when the HWND is destroyed.
    unsafe { drop(Box::from_raw(context.cast::<WebviewWindow>())) };
}

pub(crate) fn attach(window: &WebviewWindow) {
    let target = window.clone();
    let _ = window.with_webview(move |_| {
        if let Ok(hwnd) = target.hwnd() {
            let context = Box::into_raw(Box::new(target)).cast::<c_void>();
            if unsafe { mailx_attach_touchpad(hwnd.0, context, boundary, drop_context) } == 0 {
                drop_context(context);
            }
        }
    });
}
