//! What a Wayland compositor says the main window's display is
//! (`wp_color_management_v1`), on GPUI's own connection: GPUI 0.3.0
//! doesn't speak the protocol, so this binds it beside GPUI with its own
//! event queue (wayland-backend's foreign display, the way graphics
//! libraries share a connection).
//!
//! Only read, never tagged: the Vulkan driver's WSI claims the surface's
//! one `wp_color_management_surface_v1` when wgpu makes GPUI's swapchain,
//! and tags it sRGB (a second one is the protocol error `surface_exists`).
//! GPUI tries the adapter with a first swapchain, whose tag the driver
//! destroys before the real one claims the surface (seen on Hyprland with
//! NVIDIA 620). So the compositor converts the sRGB canvas to the display,
//! and drawing beyond sRGB would need GPUI to choose the swapchain's colour
//! space: it asks wgpu for `SurfaceColorSpace::Auto`.
//!
//! Everything runs on the main thread; the compositor answers
//! `get_preferred` at once, so the round trips are short and happen only
//! when the description changes.

use std::cell::RefCell;
use std::io::Read;

use gpui::Window;
use negs_app::display_profile::{NAMED_PRIMARIES, Preferred, WaylandTf};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::protocol::{wl_registry, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_surface_feedback_v1 as feedback, wp_color_manager_v1 as manager,
    wp_image_description_info_v1 as info, wp_image_description_v1 as description,
};

/// The compositor's description for the window: its identity (changes
/// when the window moves to another display) and what it says, `None` when
/// it failed or said nothing Negs reads.
pub struct Described {
    pub identity: u64,
    pub preferred: Option<Preferred>,
}

struct Cm {
    /// Kept for the life of the app, like the objects made on it.
    _conn: Connection,
    queue: EventQueue<State>,
    state: State,
    surface_ptr: usize,
    feedback: feedback::WpColorManagementSurfaceFeedbackV1,
    /// The ready preferred description, its identity and what it says.
    current: Option<(description::WpImageDescriptionV1, u64, Option<Preferred>)>,
}

#[derive(Default)]
struct State {
    manager: Option<(u32, u32)>,
    /// `preferred_changed`: fetch again.
    stale: bool,
    ready: Option<Option<u64>>,
    info: Info,
    info_done: bool,
}

#[derive(Default)]
struct Info {
    icc: Option<Vec<u8>>,
    primaries: Option<[[f64; 2]; 4]>,
    tf: Option<WaylandTf>,
}

thread_local! {
    /// `None` until first asked; then the state, or `None` inside when the
    /// compositor has no `wp_color_manager_v1` (never asked again).
    static CM: RefCell<Option<Option<Cm>>> = const { RefCell::new(None) };
}

/// The compositor's preferred description for `window`; `None` without
/// the protocol (or for another window than the first one asked).
pub fn described(window: &Window) -> Option<Described> {
    with_cm(window, |cm| {
        let _ = cm.queue.dispatch_pending(&mut cm.state);
        if cm.current.is_none() || cm.state.stale {
            cm.fetch();
        }
        cm.current.as_ref().map(|(_, identity, preferred)| Described { identity: *identity, preferred: preferred.clone() })
    })
    .flatten()
}

fn with_cm<T>(window: &Window, f: impl FnOnce(&mut Cm) -> T) -> Option<T> {
    let surface_ptr = surface_ptr(window)?;
    CM.with(|cell| {
        let mut cell = cell.borrow_mut();
        let cm = cell.get_or_insert_with(|| Cm::new(window, surface_ptr)).as_mut()?;
        (cm.surface_ptr == surface_ptr).then(|| f(cm))
    })
}

fn surface_ptr(window: &Window) -> Option<usize> {
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Wayland(handle) => Some(handle.surface.as_ptr() as usize),
        _ => None,
    }
}

impl Cm {
    fn new(window: &Window, surface_ptr: usize) -> Option<Cm> {
        let RawDisplayHandle::Wayland(display) = HasDisplayHandle::display_handle(window).ok()?.as_raw() else { return None };
        // Safety: GPUI's wl_display lives as long as the app, and this
        // backend never closes a display it doesn't own.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let mut queue = conn.new_event_queue::<State>();
        let qh = queue.handle();
        let registry = conn.display().get_registry(&qh, ());
        let mut state = State::default();
        queue.roundtrip(&mut state).ok()?;
        let (name, version) = state.manager?;
        let manager: manager::WpColorManagerV1 =
            registry.bind(name, version.min(manager::WpColorManagerV1::interface().version), &qh, ());
        // Safety: the pointer is GPUI's live wl_surface proxy for this window.
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface_ptr as *mut _) }.ok()?;
        let surface = WlSurface::from_id(&conn, id).ok()?;
        let feedback = manager.get_surface_feedback(&surface, &qh, ());
        Some(Cm { _conn: conn, queue, state, surface_ptr, feedback, current: None })
    }

    /// Asks for the preferred description and what it says (two round trips).
    fn fetch(&mut self) {
        let qh = self.queue.handle();
        self.state.stale = false;
        self.state.ready = None;
        let description = self.feedback.get_preferred(&qh, ());
        if self.queue.roundtrip(&mut self.state).is_err() {
            return;
        }
        let Some(Some(identity)) = self.state.ready.take() else {
            description.destroy();
            return;
        };
        self.state.info = Info::default();
        self.state.info_done = false;
        description.get_information(&qh, ());
        let preferred = (self.queue.roundtrip(&mut self.state).is_ok() && self.state.info_done)
            .then(|| preferred(std::mem::take(&mut self.state.info)))
            .flatten();
        if let Some((old, ..)) = self.current.replace((description, identity, preferred)) {
            old.destroy();
        }
    }
}

fn preferred(info: Info) -> Option<Preferred> {
    if let Some(bytes) = info.icc {
        return Some(Preferred::Icc(bytes));
    }
    Some(Preferred::Parametric { primaries: info.primaries?, tf: info.tf? })
}

fn named(name: &str) -> Option<[[f64; 2]; 4]> {
    NAMED_PRIMARIES.iter().find(|(n, _)| *n == name).map(|(_, xy)| *xy)
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(state: &mut Self, _: &wl_registry::WlRegistry, event: wl_registry::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = event {
            if interface == manager::WpColorManagerV1::interface().name {
                state.manager = Some((name, version));
            }
        }
    }
}

impl Dispatch<manager::WpColorManagerV1, ()> for State {
    fn event(_: &mut Self, _: &manager::WpColorManagerV1, _: manager::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<feedback::WpColorManagementSurfaceFeedbackV1, ()> for State {
    fn event(state: &mut Self, _: &feedback::WpColorManagementSurfaceFeedbackV1, event: feedback::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if matches!(event, feedback::Event::PreferredChanged { .. } | feedback::Event::PreferredChanged2 { .. }) {
            state.stale = true;
        }
    }
}

impl Dispatch<description::WpImageDescriptionV1, ()> for State {
    fn event(state: &mut Self, _: &description::WpImageDescriptionV1, event: description::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        state.ready = match event {
            description::Event::Ready { identity } => Some(Some(u64::from(identity))),
            description::Event::Ready2 { identity_hi, identity_lo } => Some(Some((u64::from(identity_hi) << 32) | u64::from(identity_lo))),
            description::Event::Failed { .. } => Some(None),
            _ => return,
        };
    }
}

impl Dispatch<info::WpImageDescriptionInfoV1, ()> for State {
    fn event(state: &mut Self, _: &info::WpImageDescriptionInfoV1, event: info::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use manager::{Primaries as P, TransferFunction as Tf};
        let xy = |x: i32, y: i32| [f64::from(x) / 1e6, f64::from(y) / 1e6];
        match event {
            info::Event::IccFile { icc, icc_size } => {
                let mut bytes = Vec::new();
                if std::fs::File::from(icc).take(u64::from(icc_size)).read_to_end(&mut bytes).is_ok() {
                    state.info.icc = Some(bytes);
                }
            }
            info::Event::Primaries { r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y } => {
                state.info.primaries = Some([xy(r_x, r_y), xy(g_x, g_y), xy(b_x, b_y), xy(w_x, w_y)]);
            }
            info::Event::PrimariesNamed { primaries: WEnum::Value(named_primaries) } if state.info.primaries.is_none() => {
                state.info.primaries = named(match named_primaries {
                    P::Srgb => "sRGB",
                    P::DisplayP3 => "Display P3",
                    P::DciP3 => "DCI-P3",
                    P::AdobeRgb => "Adobe RGB",
                    P::Bt2020 => "BT.2020",
                    P::Pal => "PAL",
                    P::PalM | P::Ntsc => "NTSC",
                    P::GenericFilm => "Generic film",
                    P::Cie1931Xyz => "CIE XYZ",
                    _ => return,
                });
            }
            info::Event::TfPower { eexp } => state.info.tf = Some(WaylandTf::Power(f64::from(eexp) / 10_000.0)),
            info::Event::TfNamed { tf } => {
                state.info.tf = Some(match tf {
                    WEnum::Value(Tf::CompoundPower24 | Tf::Srgb | Tf::ExtSrgb) => WaylandTf::Srgb,
                    WEnum::Value(Tf::Gamma22) => WaylandTf::Power(2.2),
                    WEnum::Value(Tf::Gamma28) => WaylandTf::Power(2.8),
                    WEnum::Value(Tf::Bt1886) => WaylandTf::Power(2.4),
                    WEnum::Value(Tf::St2084Pq | Tf::Hlg) => WaylandTf::Hdr,
                    _ => WaylandTf::Other,
                });
            }
            info::Event::Done => state.info_done = true,
            _ => {}
        }
    }
}
