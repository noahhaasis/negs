//! A touchpad pinch, which sizes the grid's rows or zooms the photograph (as
//! the Swift app's `LibraryGrid` and canvas did). GPUI reports pinches on
//! macOS (AppKit's magnify events) and Windows (Direct Manipulation); its
//! Linux platform doesn't yet.

/// One pinch step: how much more to scale by, and where, in the window's
/// DIPs from its top left.
#[derive(Clone, Copy, Debug)]
pub struct Pinch {
    pub ended: bool,
    pub began: bool,
    pub magnification: f64,
    pub at: (f64, f64),
}

impl Pinch {
    pub fn from_event(event: &gpui::PinchEvent) -> Self {
        Pinch {
            ended: matches!(event.phase, gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled),
            began: event.phase == gpui::TouchPhase::Started,
            magnification: f64::from(event.delta),
            at: (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y))),
        }
    }
}
