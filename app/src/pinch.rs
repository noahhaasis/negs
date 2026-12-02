//! A touchpad pinch on macOS. GPUI drops AppKit's magnify events, so a
//! local event monitor hears them on their way into the window and hands
//! them to the app, which sizes the grid's rows with them (as the Swift
//! app's `LibraryGrid` did).

use std::ffi::c_void;

use block::ConcreteBlock;
use objc::runtime::Object;
use objc::{class, msg_send, sel, sel_impl};

/// One magnify event: how much more to scale by, and where, in the
/// window's DIPs from its top left.
#[derive(Clone, Copy, Debug)]
pub struct Pinch {
    pub ended: bool,
    pub began: bool,
    pub magnification: f64,
    pub at: (f64, f64),
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct NSRect {
    origin: NSPoint,
    size: NSPoint,
}

const NS_EVENT_MASK_MAGNIFY: u64 = 1 << 30;
const PHASE_BEGAN: u64 = 1;
const PHASE_ENDED: u64 = 8;
const PHASE_CANCELLED: u64 = 16;

/// Sends the pinches over the window that holds `ns_view` down `sender`,
/// for as long as the app runs. The events go on to GPUI, which ignores them.
pub fn watch(ns_view: *mut c_void, sender: async_channel::Sender<Pinch>) {
    let view = ns_view as usize;
    let handler = ConcreteBlock::new(move |event: *mut Object| -> *mut Object {
        unsafe {
            let view = view as *mut Object;
            let window: *mut Object = msg_send![event, window];
            let mine: *mut Object = msg_send![view, window];
            if window.is_null() || window != mine {
                return event;
            }
            let phase: u64 = msg_send![event, phase];
            let magnification: f64 = msg_send![event, magnification];
            let in_window: NSPoint = msg_send![event, locationInWindow];
            let nil: *mut Object = std::ptr::null_mut();
            let p: NSPoint = msg_send![view, convertPoint: in_window fromView: nil];
            let flipped: bool = msg_send![view, isFlipped];
            let bounds: NSRect = msg_send![view, bounds];
            let y = if flipped { p.y - bounds.origin.y } else { bounds.origin.y + bounds.size.y - p.y };
            let _ = sender.try_send(Pinch {
                ended: phase & (PHASE_ENDED | PHASE_CANCELLED) != 0,
                began: phase & PHASE_BEGAN != 0,
                magnification,
                at: (p.x - bounds.origin.x, y),
            });
        }
        event
    })
    .copy();
    unsafe {
        let monitor: *mut Object =
            msg_send![class!(NSEvent), addLocalMonitorForEventsMatchingMask: NS_EVENT_MASK_MAGNIFY handler: &*handler];
        // Kept for the app's life: never removed.
        let _: *mut Object = msg_send![monitor, retain];
    }
    std::mem::forget(handler);
}
