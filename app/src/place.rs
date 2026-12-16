//! The window's place across launches, in the preferences the Windows app
//! keeps (`window`: show command, left, top in pixels, width and height in
//! DIPs; `window_pixels`: the DPI it was saved at and the size in pixels),
//! so a profile from `windows/` reopens where it was. A place on no display
//! any more is dropped for the centred default.

use gpui::{Bounds, Pixels, WindowBounds, point, px, size};

const SW_SHOWNORMAL: i32 = 1;
const SW_SHOWMAXIMIZED: i32 = 3;

/// The preferences' two fields for `bounds` at `scale`.
pub fn to_prefs(bounds: WindowBounds, scale: f32) -> ([i32; 5], [i32; 3]) {
    let (show, b) = match bounds {
        WindowBounds::Maximized(b) => (SW_SHOWMAXIMIZED, b),
        WindowBounds::Windowed(b) | WindowBounds::Fullscreen(b) => (SW_SHOWNORMAL, b),
    };
    let s = scale.max(0.5);
    let (x, y) = (f32::from(b.origin.x), f32::from(b.origin.y));
    let (w, h) = (f32::from(b.size.width), f32::from(b.size.height));
    (
        [show, (x * s).round() as i32, (y * s).round() as i32, w.round() as i32, h.round() as i32],
        [(96.0 * s).round() as i32, (w * s).round() as i32, (h * s).round() as i32],
    )
}

/// The saved place, if it still lands on one of `displays` (their bounds
/// in DIPs). With no displays known, the size alone: GPUI on Wayland has
/// none yet when the window opens, and there the compositor places windows
/// itself, so the saved position never mattered.
pub fn from_prefs(window: Option<[i32; 5]>, pixels: Option<[i32; 3]>, displays: &[Bounds<Pixels>]) -> Option<WindowBounds> {
    let [show, x, y, w, h] = window?;
    let scale = pixels.map_or(1.0, |[dpi, ..]| (dpi as f32 / 96.0).max(0.5));
    if w < 200 || h < 150 {
        return None;
    }
    let b = Bounds { origin: point(px(x as f32 / scale), px(y as f32 / scale)), size: size(px(w as f32), px(h as f32)) };
    // At least a corner of the title bar on a display, or it can't be moved.
    let grab = point(b.origin.x + px(60.0), b.origin.y + px(16.0));
    if !displays.is_empty() && !displays.iter().any(|d| d.contains(&grab)) {
        return None;
    }
    Some(if show == SW_SHOWMAXIMIZED { WindowBounds::Maximized(b) } else { WindowBounds::Windowed(b) })
}

/// A window `bounds` moved, then made smaller, to lie inside `area`: the
/// screen less the menu bar and the Dock, so the tray's foot isn't under
/// the Dock. A window whose title bar is on another screen is left alone.
pub fn fit(bounds: WindowBounds, area: Bounds<Pixels>) -> WindowBounds {
    let WindowBounds::Windowed(b) = bounds else { return bounds };
    let grab = point(b.origin.x + px(60.0), b.origin.y + px(16.0));
    let screen = Bounds { origin: point(px(0.0), px(0.0)), size: size(area.right(), area.bottom()) };
    if !screen.contains(&grab) {
        return bounds;
    }
    let (w, h) = (b.size.width.min(area.size.width), b.size.height.min(area.size.height));
    let x = b.origin.x.clamp(area.left(), area.right() - w);
    let y = b.origin.y.clamp(area.top(), area.bottom() - h);
    WindowBounds::Windowed(Bounds { origin: point(x, y), size: size(w, h) })
}

/// `wanted` centred in `area`, no larger than it.
pub fn centred(wanted: gpui::Size<Pixels>, area: Bounds<Pixels>) -> WindowBounds {
    let (w, h) = (wanted.width.min(area.size.width), wanted.height.min(area.size.height));
    let origin = point(area.left() + (area.size.width - w) / 2.0, area.top() + (area.size.height - h) / 2.0);
    WindowBounds::Windowed(Bounds { origin, size: size(w, h) })
}

/// The primary screen less the menu bar and the Dock (`visibleFrame`), in
/// the DIPs GPUI places windows in: from the screen's top left, y down.
#[cfg(target_os = "macos")]
pub fn visible_area() -> Option<Bounds<Pixels>> {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    // SAFETY: AppKit class methods on the main thread, at launch; the
    // first screen is the one with the menu bar, GPUI's primary display.
    unsafe {
        let screens: *mut Object = msg_send![class!(NSScreen), screens];
        if screens.is_null() {
            return None;
        }
        let count: usize = msg_send![screens, count];
        if count == 0 {
            return None;
        }
        let screen: *mut Object = msg_send![screens, objectAtIndex: 0usize];
        let frame: NSRect = msg_send![screen, frame];
        let visible: NSRect = msg_send![screen, visibleFrame];
        if visible.w < 200.0 || visible.h < 150.0 {
            return None;
        }
        let top = frame.y + frame.h - (visible.y + visible.h);
        Some(Bounds {
            origin: point(px((visible.x - frame.x) as f32), px(top as f32)),
            size: size(px(visible.w as f32), px(visible.h as f32)),
        })
    }
}

#[cfg(windows)]
pub fn visible_area() -> Option<Bounds<Pixels>> {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    unsafe {
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        if monitor.is_invalid() {
            return None;
        }
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let scale = (dpi_x as f32 / 96.0).max(0.5);
        let rc = info.rcWork;
        let w = (rc.right - rc.left) as f32 / scale;
        let h = (rc.bottom - rc.top) as f32 / scale;
        if w < 200.0 || h < 150.0 {
            return None;
        }
        Some(Bounds {
            origin: point(px(rc.left as f32 / scale), px(rc.top as f32 / scale)),
            size: size(px(w), px(h)),
        })
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn visible_area() -> Option<Bounds<Pixels>> {
    None
}

/// The available height (in DIPs) on `window`'s display, minus the taskbar/Dock
/// when known, so auto-sizing windows (Settings) never grow past the screen.
pub fn max_window_height(window: &gpui::Window, cx: &gpui::App) -> Option<f32> {
    #[cfg(windows)]
    {
        let _ = cx;
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
        use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
        if let Some(hwnd) = crate::win::hwnd(window) {
            unsafe {
                let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                if !monitor.is_invalid() {
                    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                    if GetMonitorInfoW(monitor, &mut info).as_bool() {
                        let mut dpi_x = 96u32;
                        let mut dpi_y = 96u32;
                        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
                        let scale = (dpi_x as f32 / 96.0).max(0.5);
                        let h = (info.rcWork.bottom - info.rcWork.top) as f32 / scale;
                        if h >= 200.0 {
                            return Some(h);
                        }
                    }
                }
            }
        }
        return visible_area().map(|a| f32::from(a.size.height));
    }
    #[cfg(not(windows))]
    {
        window
            .display(cx)
            .map(|d| f32::from(d.bounds().size.height))
            .or_else(|| visible_area().map(|a| f32::from(a.size.height)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_round_trips_and_one_off_screen_is_dropped() {
        let b = Bounds { origin: point(px(40.0), px(32.0)), size: size(px(1267.2), px(833.6)) };
        let (window, pixels) = to_prefs(WindowBounds::Windowed(b), 1.25);
        assert_eq!(window, [1, 50, 40, 1267, 834]);
        assert_eq!(pixels, [120, 1584, 1042]);
        let screen = [Bounds { origin: point(px(0.0), px(0.0)), size: size(px(2752.0), px(1152.0)) }];
        let back = from_prefs(Some(window), Some(pixels), &screen).unwrap();
        let WindowBounds::Windowed(r) = back else { panic!("windowed") };
        assert_eq!((f32::from(r.origin.x), f32::from(r.origin.y)), (40.0, 32.0));
        assert!(from_prefs(Some([3, 50, 40, 1267, 834]), Some(pixels), &screen).is_some_and(|b| matches!(b, WindowBounds::Maximized(_))));
        assert!(from_prefs(Some([1, -5000, 40, 1267, 834]), Some(pixels), &screen).is_none());
        assert!(from_prefs(None, None, &screen).is_none());
    }

    #[test]
    fn a_window_is_fitted_above_the_dock_and_below_the_menu_bar() {
        // 1512 × 982 with a 33 pt menu bar and a 70 pt Dock.
        let area = Bounds { origin: point(px(0.0), px(33.0)), size: size(px(1512.0), px(879.0)) };
        let WindowBounds::Windowed(c) = centred(size(px(1320.0), px(860.0)), area) else { panic!("windowed") };
        assert_eq!((f32::from(c.origin.x), f32::from(c.origin.y)), (96.0, 42.5));
        assert!(c.bottom() <= area.bottom());

        let low = Bounds { origin: point(px(100.0), px(80.0)), size: size(px(1300.0), px(900.0)) };
        let WindowBounds::Windowed(f) = fit(WindowBounds::Windowed(low), area) else { panic!("windowed") };
        assert_eq!((f32::from(f.origin.y), f32::from(f.size.height)), (33.0, 879.0));
        assert_eq!((f32::from(f.origin.x), f32::from(f.size.width)), (100.0, 1300.0));

        // Already inside: unchanged. Maximised, or on another screen: left alone.
        let inside = WindowBounds::Windowed(Bounds { origin: point(px(50.0), px(60.0)), size: size(px(800.0), px(600.0)) });
        assert_eq!(fit(inside, area), inside);
        let max = WindowBounds::Maximized(low);
        assert_eq!(fit(max, area), max);
        let elsewhere = WindowBounds::Windowed(Bounds { origin: point(px(1600.0), px(80.0)), size: size(px(800.0), px(900.0)) });
        assert_eq!(fit(elsewhere, area), elsewhere);
    }

    #[test]
    fn saved_size_kept_when_no_displays_are_known_yet() {
        let b = from_prefs(Some([1, 0, 0, 1280, 800]), Some([96, 1280, 800]), &[]);
        assert_eq!(b, Some(WindowBounds::Windowed(Bounds { origin: point(px(0.0), px(0.0)), size: size(px(1280.0), px(800.0)) })));
        let off = Bounds { origin: point(px(5000.0), px(0.0)), size: size(px(1920.0), px(1080.0)) };
        assert_eq!(from_prefs(Some([1, 0, 0, 1280, 800]), None, &[off]), None);
    }
}
