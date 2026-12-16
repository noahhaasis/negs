//! Linux X11: the monitor profile for a window, for Display profile ›
//! Automatic (`display_profile`). The output under the window's centre,
//! then its XRandR property `_ICC_PROFILE`, the root window's
//! `_ICC_PROFILE[_n]` ("ICC Profiles in X" 0.4), and colord's profile for
//! the output. XWayland is the compositor's to manage and gives sRGB.
//!
//! One X connection of our own, kept open (GPUI's is not ours to share),
//! and a short-lived D-Bus one for colord on a thread with a deadline: a
//! stuck colord must never hold up the window.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::Duration;

use x11rb::connection::{Connection as _, RequestConnection as _};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xinerama::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::display_profile::{self, Automatic, Desktop, ScreenRect};

/// Largest profile read from a property, in 32-bit units (16 MiB).
const MAX_PROPERTY_LONGS: u32 = 1 << 22;
/// How long colord may take before Automatic goes on without it.
const COLORD_DEADLINE: Duration = Duration::from_millis(500);

/// The output a window is on, as far as its profile goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct X11Output {
    /// Changes when the window moves to another output.
    pub key: u64,
    /// The XRandR output name ("DP-1"), or "screen" without XRandR.
    pub name: String,
    output: u32,
    xinerama_index: usize,
    /// XWayland: the compositor manages colour.
    pub xwayland: bool,
}

static CONNECTION: Mutex<Option<(RustConnection, usize)>> = Mutex::new(None);
static COLORD_BUSY: AtomicBool = AtomicBool::new(false);

/// Runs `f` on our X connection, opening it if need be; a failed request
/// drops it so the next call opens a fresh one.
fn with_connection<T>(f: impl FnOnce(&RustConnection, usize) -> Option<T>) -> Option<T> {
    let mut guard = CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = RustConnection::connect(None).ok();
    }
    let (conn, screen) = guard.as_ref()?;
    let out = f(conn, *screen);
    if out.is_none() {
        *guard = None;
    }
    out
}

/// Our top-level X11 window of `size` (physical pixels), found by the
/// `_NET_WM_PID` GPUI sets: GPUI 0.2.2 doesn't hand out its window handles
/// on X11 (`window_handle` is `unimplemented!`). Found at exactly `size`
/// it is remembered for good (the main window lives as long as the app);
/// otherwise until the size changes.
pub fn find_window(size: (u32, u32)) -> Option<u32> {
    static FOUND: Mutex<Option<(Option<u32>, bool, (u32, u32))>> = Mutex::new(None);
    let mut found = FOUND.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((xid, exact, seen)) = *found {
        if exact || seen == size {
            return xid;
        }
    }
    let pid = std::process::id();
    let xid = with_connection(|conn, screen| {
        let root = conn.setup().roots.get(screen)?.root;
        let pid_atom = conn.intern_atom(true, b"_NET_WM_PID").ok()?.reply().ok()?.atom;
        if pid_atom == 0 {
            return Some(None);
        }
        // Top-level windows sit at most a frame or two below the root.
        let mut level = vec![root];
        let mut best: Option<(u32, u64)> = None;
        for _ in 0..3 {
            let mut next = vec![];
            for parent in level {
                let Some(tree) = conn.query_tree(parent).ok().and_then(|c| c.reply().ok()) else { continue };
                for child in tree.children {
                    let ours = conn
                        .get_property(false, child, pid_atom, AtomEnum::CARDINAL, 0, 1)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .and_then(|r| r.value32().and_then(|mut v| v.next()))
                        == Some(pid);
                    if ours {
                        let Some(g) = conn.get_geometry(child).ok().and_then(|c| c.reply().ok()) else { continue };
                        let (w, h) = (u32::from(g.width), u32::from(g.height));
                        // The window of `size`; else the largest of ours.
                        let score = if (w, h) == size { u64::MAX } else { u64::from(w) * u64::from(h) };
                        if best.is_none_or(|(_, s)| score > s) {
                            best = Some((child, score));
                        }
                    } else {
                        next.push(child);
                    }
                }
            }
            level = next;
        }
        Some(best)
    })
    .flatten();
    *found = Some((xid.map(|x| x.0), xid.is_some_and(|x| x.1 == u64::MAX), size));
    xid.map(|x| x.0)
}

/// The output under the centre of X11 window `xid`.
pub fn window_output(xid: u32) -> Option<X11Output> {
    with_connection(|conn, screen| {
        let root = conn.setup().roots.get(screen)?.root;
        let geometry = conn.get_geometry(xid).ok()?.reply().ok()?;
        let centre = conn.translate_coordinates(xid, root, (geometry.width / 2) as i16, (geometry.height / 2) as i16).ok()?.reply().ok()?;
        let point = (i32::from(centre.dst_x), i32::from(centre.dst_y));
        let xwayland = conn.extension_information("XWAYLAND").ok().flatten().is_some();

        let mut outputs: Vec<(u32, ScreenRect)> = vec![];
        let mut timestamp = 0;
        if conn.extension_information(x11rb::protocol::randr::X11_EXTENSION_NAME).ok().flatten().is_some() {
            if let Some(resources) = conn.randr_get_screen_resources_current(root).ok().and_then(|c| c.reply().ok()) {
                timestamp = resources.config_timestamp;
                for crtc in resources.crtcs {
                    let Some(info) = conn.randr_get_crtc_info(crtc, timestamp).ok().and_then(|c| c.reply().ok()) else { continue };
                    if info.mode == 0 || info.width == 0 {
                        continue;
                    }
                    if let Some(&output) = info.outputs.first() {
                        outputs.push((output, ScreenRect { x: info.x.into(), y: info.y.into(), width: info.width.into(), height: info.height.into() }));
                    }
                }
            }
        }
        let chosen = display_profile::rect_at(&outputs.iter().map(|o| o.1).collect::<Vec<_>>(), point).map(|i| outputs[i].0);
        let name = chosen
            .and_then(|output| conn.randr_get_output_info(output, timestamp).ok()?.reply().ok())
            .map(|info| String::from_utf8_lossy(&info.name).into_owned())
            .unwrap_or_else(|| "screen".into());

        let mut xinerama_index = 0;
        if conn.extension_information(x11rb::protocol::xinerama::X11_EXTENSION_NAME).ok().flatten().is_some() {
            let active = conn.xinerama_is_active().ok().and_then(|c| c.reply().ok()).is_some_and(|r| r.state != 0);
            if active {
                if let Some(screens) = conn.xinerama_query_screens().ok().and_then(|c| c.reply().ok()) {
                    let rects: Vec<ScreenRect> = screens.screen_info.iter().map(|s| ScreenRect { x: s.x_org.into(), y: s.y_org.into(), width: s.width.into(), height: s.height.into() }).collect();
                    xinerama_index = display_profile::rect_at(&rects, point).unwrap_or(0);
                }
            }
        }
        let output = chosen.unwrap_or(0);
        Some(X11Output { key: (u64::from(output) << 8) | xinerama_index as u64 | 1 << 63, name, output, xinerama_index, xwayland })
    })
}

/// Display profile › Automatic for a window on `output`.
pub fn automatic(output: &X11Output) -> Automatic {
    if output.xwayland {
        return Automatic::Desktop(Desktop::XWayland);
    }
    let read_output = || {
        (output.output != 0).then_some(())?;
        with_connection(|conn, _| {
            let atom = conn.intern_atom(true, b"_ICC_PROFILE").ok()?.reply().ok()?.atom;
            if atom == 0 {
                return Some(vec![]);
            }
            let reply = conn.randr_get_output_property(output.output, atom, AtomEnum::ANY, 0, MAX_PROPERTY_LONGS, false, false).ok()?.reply().ok()?;
            Some(reply.data)
        })
    };
    let read_root = || {
        let atom_name = display_profile::x11_root_atom_name(output.xinerama_index);
        with_connection(|conn, screen| {
            let root = conn.setup().roots.get(screen)?.root;
            let atom = conn.intern_atom(true, atom_name.as_bytes()).ok()?.reply().ok()?.atom;
            if atom == 0 {
                return Some(vec![]);
            }
            Some(conn.get_property(false, root, atom, AtomEnum::ANY, 0, MAX_PROPERTY_LONGS).ok()?.reply().ok()?.value)
        })
    };
    let name = output.name.clone();
    display_profile::x11_automatic(read_output, read_root, || colord_profile(&name), &output.name)
}

/// colord's first profile for the output named `output_name`, within
/// `COLORD_DEADLINE`. While an earlier lookup is still stuck, none.
fn colord_profile(output_name: &str) -> Option<PathBuf> {
    if COLORD_BUSY.swap(true, Ordering::AcqRel) {
        return None;
    }
    let (send, receive) = mpsc::channel();
    let name = output_name.to_string();
    let spawned = std::thread::Builder::new().name("negs-colord".into()).spawn(move || {
        let found = colord_lookup(&name);
        COLORD_BUSY.store(false, Ordering::Release);
        let _ = send.send(found);
    });
    if spawned.is_err() {
        COLORD_BUSY.store(false, Ordering::Release);
        return None;
    }
    receive.recv_timeout(COLORD_DEADLINE).ok().flatten()
}

fn colord_lookup(output_name: &str) -> Option<PathBuf> {
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::OwnedObjectPath;
    const SERVICE: &str = "org.freedesktop.ColorManager";
    let bus = Connection::system().ok()?;
    let manager = Proxy::new(&bus, SERVICE, "/org/freedesktop/ColorManager", SERVICE).ok()?;
    let device: OwnedObjectPath = manager.call("FindDeviceByProperty", &("XRANDR_name", output_name)).ok()?;
    let device = Proxy::new(&bus, SERVICE, device.as_str(), "org.freedesktop.ColorManager.Device").ok()?;
    let profiles: Vec<OwnedObjectPath> = device.get_property("Profiles").ok()?;
    let profile = Proxy::new(&bus, SERVICE, profiles.first()?.as_str(), "org.freedesktop.ColorManager.Profile").ok()?;
    let filename: String = profile.get_property("Filename").ok()?;
    (!filename.is_empty()).then(|| PathBuf::from(filename))
}
