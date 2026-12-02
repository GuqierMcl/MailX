use std::{cell::RefCell, collections::HashSet, rc::Rc, time::Duration};

use gtk::{gdk, glib, glib::Propagation, prelude::*};
use tauri::WebviewWindow;

// GDK drivers can emit smooth deltas without ever delivering a stop. Abandon
// that sequence, then use click-to-confirm on that device until we observe a stop.
const MISSING_STOP: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Scroll {
    active: Option<(gdk::Device, glib::SourceId)>,
    missing_stop: HashSet<gdk::Device>,
}

impl Scroll {
    fn clear_active(&mut self) -> bool {
        if let Some((_, timer)) = self.active.take() {
            timer.remove();
            return true;
        }
        false
    }
}

pub(crate) fn attach(window: &WebviewWindow) {
    let target = window.clone();
    let _ = window.with_webview(move |platform| {
        let view = platform.inner();
        let scroll = Rc::new(RefCell::new(Scroll::default()));
        let focus_scroll = scroll.clone();
        let focus_target = target.clone();
        view.connect_focus_out_event(move |_, _| {
            if focus_scroll.borrow_mut().clear_active() {
                super::notify(&focus_target, "cancel", None);
            }
            Propagation::Proceed
        });
        // Observe before WebKit's scroll-event handler, preserving its input stream.
        view.connect_event(move |_, event| {
            let Some(motion) = event.downcast_ref::<gdk::EventScroll>() else {
                return Propagation::Proceed;
            };
            let mut state = scroll.borrow_mut();
            let touchpad = event.source_device().filter(|device| {
                device.source() == gdk::InputSource::Touchpad
                    && motion.direction() == gdk::ScrollDirection::Smooth
            });
            if let Some(device) = touchpad {
                let same_device = state.active.as_ref().is_some_and(|(d, _)| d == &device);
                if motion.is_stop() {
                    state.missing_stop.remove(&device);
                    if same_device {
                        state.clear_active();
                        super::notify(&target, "end", None);
                    }
                } else if motion.delta() != (0.0, 0.0) {
                    if state.clear_active() && !same_device {
                        super::notify(&target, "cancel", None);
                    }
                    if state.missing_stop.contains(&device) {
                        return Propagation::Proceed;
                    }
                    if !same_device {
                        super::notify(&target, "begin", None);
                    }
                    let pending = Rc::downgrade(&scroll);
                    let target = target.clone();
                    let timeout = glib::timeout_add_local_once(MISSING_STOP, move || {
                        if let Some(pending) = pending.upgrade() {
                            let mut state = pending.borrow_mut();
                            if let Some((device, _)) = state.active.take() {
                                state.missing_stop.insert(device);
                                super::notify(&target, "cancel", None);
                            }
                        }
                    });
                    state.active = Some((device, timeout));
                }
            } else if state.clear_active() {
                super::notify(&target, "cancel", None);
            }
            Propagation::Proceed
        });
    });
}
