//! AppKit distinguishes a resting finger, lift-off, cancellation and inertial
//! scrolling. WKWebView exposes the movement to the DOM, but not those phases.
//! Forward only the boundaries; movement stays on the normal WebKit input path.
use std::{cell::RefCell, ffi::c_void, ptr::NonNull};

use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventPhase};
use tauri::{AppHandle, Manager, WebviewWindow};

use super::notify;

pub(crate) struct TrackpadPhases;

struct Gesture {
    window: WebviewWindow,
    number: isize,
    dx: f64,
}

#[allow(unsafe_code)]
pub(crate) fn install(app: &AppHandle) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let handle = app.clone();
    let active = RefCell::new(None::<Gesture>);
    let block = RcBlock::new(move |ptr: NonNull<NSEvent>| {
        // SAFETY: AppKit supplies a live NSEvent on the main thread and we
        // return the same event. The monitor never swallows native scrolling.
        let event = unsafe { ptr.as_ref() };
        let phase = event.phase();
        if phase.is_empty() || !event.momentumPhase().is_empty() {
            return ptr.as_ptr();
        }
        let mut active = active.borrow_mut();
        if phase.contains(NSEventPhase::Began) {
            if let Some(old) = active.take() {
                notify(&old.window, "cancel", Some(0.0));
            }
            if let Some(window) = handle.get_webview_window(crate::window_chrome::MAIN_WINDOW)
                && let Some(native) = event.window(mtm)
                && window.ns_window().ok() == Some(Retained::as_ptr(&native) as *mut c_void)
            {
                notify(&window, "begin", Some(0.0));
                *active = Some(Gesture {
                    window,
                    number: event.windowNumber(),
                    dx: 0.0,
                });
            }
        }
        if let Some(gesture) = active.as_mut()
            && gesture.number == event.windowNumber()
        {
            // DOM deltaX is a scroll offset; AppKit supplies content motion.
            gesture.dx -= event.scrollingDeltaX();
            if phase.intersects(NSEventPhase::Ended | NSEventPhase::Cancelled) {
                let kind = if phase.contains(NSEventPhase::Cancelled) {
                    "cancel"
                } else {
                    "end"
                };
                notify(&gesture.window, kind, Some(gesture.dx));
                active.take();
            }
        }
        ptr.as_ptr()
    });
    // SAFETY: the block has the local monitor signature, captures owned state
    // and runs on the app main thread. One monitor serves all main-window
    // recreations. AppKit keeps it registered for this application's lifetime.
    if unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::ScrollWheel, &block)
    }
    .is_some()
    {
        app.manage(TrackpadPhases);
    }
}
