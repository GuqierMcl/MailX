use std::{cell::Cell, rc::Rc};

use gtk::{gdk, glib::Propagation, prelude::*};
use tauri::WebviewWindow;

pub(crate) fn attach(window: &WebviewWindow) {
    let target = window.clone();
    let _ = window.with_webview(move |platform| {
        let view = platform.inner();
        let active = Rc::new(Cell::new(false));
        let focus_active = active.clone();
        let focus_target = target.clone();
        view.connect_focus_out_event(move |_, _| {
            if focus_active.replace(false) {
                super::notify(&focus_target, "cancel", None);
            }
            Propagation::Proceed
        });
        // The generic event signal runs before WebKit's scroll-event handler.
        // Let WebKit keep every event for normal scrolling, zooming and DOM wheel deltas.
        view.connect_event(move |_, event| {
            if let Some(scroll) = event.downcast_ref::<gdk::EventScroll>() {
                if event
                    .source_device()
                    .is_some_and(|device| device.source() == gdk::InputSource::Touchpad)
                    && scroll.direction() == gdk::ScrollDirection::Smooth
                {
                    if scroll.is_stop() {
                        if active.replace(false) {
                            super::notify(&target, "end", None);
                        }
                    } else if scroll.delta() != (0.0, 0.0) && !active.replace(true) {
                        super::notify(&target, "begin", None);
                    }
                } else if active.replace(false) {
                    super::notify(&target, "cancel", None);
                }
            }
            Propagation::Proceed
        });
    });
}
