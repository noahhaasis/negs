//! Color-managed, exact-fit Lanczos-3 photographic display pipeline for GPUI.
//!
//! Solves both photographic quality hazards of stock GPUI:
//! 1. **1:1 Downscaling Sharpness:** Uses `negs_app::exact_fit::coefficients`
//!    (Lanczos-3 in linear light) to resample the photo to exact physical
//!    screen pixels (`(viewport_dips * scale_factor).round()`), eliminating
//!    bilinear grain shimmer and moiré.
//! 2. **Unified Color Management (macOS Display P3 & Windows/Linux ICC):**
//!    Transforms linear sRGB or unclipped Rec. 2020 proxies through the active
//!    display's ICC 3×3 matrix + 4096-entry tone-curve LUT into GPUI's BGRA8
//!    `RenderImage` format (`[b, g, r, 255]`).

use std::sync::Arc;

use gpui::{App, RenderImage, Window};
use negs_app::border::{BorderColor, BorderSettings, BorderStyle};
use negs_app::crop::{self, CropSettings, Orientation, Size as CropSize};
use negs_app::display_profile;
use negs_app::exact_fit;
use negs_app::icc;
use negs_app::picture::Picture;
use smallvec::smallvec;
use spektrafilm_io::vignette::{PreparedVignette, VignetteParams};

/// The canvas' colour transform (`None` = sRGB), from Settings › Look ›
/// Viewer › Display profile and the display the window is on.
#[derive(Clone, Debug)]
pub struct DisplayColorProfile {
    pub transform: Option<Arc<icc::Transform>>,
    /// What the canvas uses and where it came from ("Display P3, from
    /// macOS"), the line under the setting. Also the image caches' key.
    pub label: String,
    /// A warning under the line, when the desktop may convert too.
    pub note: Option<&'static str>,
    /// Platform display identifier (changes when the window moves monitors).
    pub display_key: u64,
}

impl Default for DisplayColorProfile {
    fn default() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self {
                transform: Some(macos_display_p3()),
                label: "Display P3".to_string(),
                note: None,
                display_key: 0,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self {
                transform: None,
                label: "sRGB".to_string(),
                note: None,
                display_key: 0,
            }
        }
    }
}

/// Shared constant sRGB → Display P3 transform used on macOS (the Metal layer
/// is tagged `kCGColorSpaceDisplayP3` and Core Animation converts once to the
/// physical display).
#[cfg(target_os = "macos")]
pub fn macos_display_p3() -> Arc<icc::Transform> {
    static P3: std::sync::OnceLock<Arc<icc::Transform>> = std::sync::OnceLock::new();
    P3.get_or_init(|| Arc::new(icc::display_p3_transform())).clone()
}

/// The window's native handle, as far as colour goes.
#[cfg(not(target_os = "macos"))]
enum NativeWindow {
    #[cfg(windows)]
    Win32(windows::Win32::Foundation::HWND),
    #[cfg(target_os = "linux")]
    X11(u32),
    #[cfg(target_os = "linux")]
    Wayland,
    #[cfg(target_os = "linux")]
    XWayland,
    #[allow(dead_code)]
    Other,
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn native_window(_window: &Window, _cx: &App) -> NativeWindow {
    NativeWindow::Other
}

/// Linux: GPUI 0.2.2's X11 window panics in `window_handle`, so ask GPUI
/// which backend it runs and find the X window ourselves.
///
/// XWayland in a Wayland session is the compositor's to colour-manage: no
/// X connection at all. On X11 none until the window has been active once:
/// a second connection while the window is being managed (it maps just
/// before `NegsApp::new`) kept Hyprland's XWayland from ever showing it.
/// The activation's recheck then finds the profile.
#[cfg(target_os = "linux")]
fn native_window(window: &Window, cx: &App) -> NativeWindow {
    use std::sync::atomic::{AtomicBool, Ordering};
    static WAS_ACTIVE: AtomicBool = AtomicBool::new(false);
    match cx.compositor_name() {
        "Wayland" => NativeWindow::Wayland,
        "X11" if std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland") => NativeWindow::XWayland,
        "X11" if !WAS_ACTIVE.load(Ordering::Relaxed) && !window.is_window_active() => NativeWindow::Other,
        "X11" => {
            WAS_ACTIVE.store(true, Ordering::Relaxed);
            let size = window.viewport_size();
            let scale = window.scale_factor();
            let physical = ((f32::from(size.width) * scale).round() as u32, (f32::from(size.height) * scale).round() as u32);
            negs_app::platform::x11_icc::find_window(physical).map_or(NativeWindow::Other, NativeWindow::X11)
        }
        _ => NativeWindow::Other,
    }
}

#[cfg(windows)]
fn native_window(window: &Window, _cx: &App) -> NativeWindow {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return NativeWindow::Other;
    };
    match handle.as_raw() {
        #[cfg(windows)]
        RawWindowHandle::Win32(win) => NativeWindow::Win32(windows::Win32::Foundation::HWND(win.hwnd.get() as *mut _)),
        _ => NativeWindow::Other,
    }
}

/// X11: the output under the window, asked again only when the window's
/// bounds change (the canvas asks on every paint).
#[cfg(target_os = "linux")]
fn x11_output(window: &Window, xid: u32) -> Option<negs_app::platform::x11_icc::X11Output> {
    use negs_app::platform::x11_icc::{X11Output, window_output};
    static CACHE: std::sync::Mutex<Option<(u32, gpui::Bounds<gpui::Pixels>, Option<X11Output>)>> = std::sync::Mutex::new(None);
    let bounds = window.bounds();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((id, seen, output)) = cache.as_ref() {
        if *id == xid && *seen == bounds {
            return output.clone();
        }
    }
    let output = window_output(xid);
    *cache = Some((xid, bounds, output.clone()));
    output
}

/// Changes when the window moves to a display that may have another
/// profile: cheap enough for every paint.
pub fn display_key(window: &Window, cx: &App) -> u64 {
    #[cfg(target_os = "linux")]
    match native_window(window, cx) {
        NativeWindow::X11(xid) => {
            if let Some(output) = x11_output(window, xid) {
                return output.key;
            }
        }
        // The compositor's description changes as the window moves.
        NativeWindow::Wayland => {
            if let Some(described) = crate::wayland_cm::described(window) {
                return described.identity | 1 << 62;
            }
        }
        _ => {}
    }
    window.display(cx).map(|d| u64::from(d.id())).unwrap_or(0)
}

/// The canvas' profile for `window`, as `choice` (the setting) says.
pub fn active_display_profile(window: &Window, cx: &App, choice: &display_profile::Choice) -> DisplayColorProfile {
    use display_profile::{Automatic, Downstream};
    // CGDirectDisplayID on macOS, which monitor_icc_profile_bytes_for_display takes as u32.
    let display_id = window.display(cx).map(|d| u64::from(d.id()) as u32);
    let display_key = display_key(window, cx);

    // macOS: GPUI's CAMetalLayer is tagged kCGColorSpaceDisplayP3, so the app
    // always encodes its canvas in Display P3 and macOS converts once to the
    // active monitor's profile (including built-in Color LCD, external sRGB or
    // custom calibrated displays configured in System Settings › Displays).
    // Any stored pre-fix `srgb` or file preference migrates automatically.
    #[cfg(target_os = "macos")]
    {
        let _ = choice;
        let display_name = match display_id {
            Some(id) => negs_app::platform::monitor_icc_profile_bytes_for_display(id),
            None => negs_app::platform::monitor_icc_profile_bytes(),
        }
        .and_then(|(bytes, path)| {
            icc::profile_name(&bytes).or_else(|| {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
        });
        let resolved = display_profile::resolve(
            &display_profile::Choice::Automatic,
            Downstream::Converts,
            || Automatic::MacOs(display_name),
        );
        return DisplayColorProfile {
            transform: Some(macos_display_p3()),
            label: resolved.line,
            note: resolved.note,
            display_key,
        };
    }

    #[cfg(not(target_os = "macos"))]
    {
        use display_profile::{Found, Source};
        let native = native_window(window, cx);
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
        let mut downstream = Downstream::Nothing;
        let automatic: Box<dyn FnOnce() -> Automatic> = match native {
            #[cfg(windows)]
            NativeWindow::Win32(hwnd) => Box::new(move || {
                let found = icc::monitor_profile(hwnd)
                    .and_then(|path| Some((std::fs::read(&path).ok()?, path)))
                    .or_else(negs_app::platform::monitor_icc_profile_bytes);
                match found {
                    Some((bytes, path)) => Automatic::Found(Found { bytes, path, source: Source::Windows }),
                    None => Automatic::Nothing,
                }
            }),
            #[cfg(target_os = "linux")]
            NativeWindow::X11(xid) => match x11_output(window, xid) {
                Some(output) => {
                    if output.xwayland {
                        downstream = Downstream::MayConvert;
                    }
                    Box::new(move || negs_app::platform::x11_icc::automatic(&output))
                }
                None => Box::new(|| Automatic::Nothing),
            },
            #[cfg(target_os = "linux")]
            // With wp_color_management_v1 the compositor says what the display
            // is. The canvas stays sRGB: the Vulkan driver tags the surface
            // sRGB and the compositor converts it (see wayland_cm).
            NativeWindow::Wayland => match crate::wayland_cm::described(window).and_then(|d| d.preferred) {
                Some(preferred) => {
                    downstream = display_profile::downstream_of(&preferred);
                    Box::new(move || Automatic::Compositor(preferred))
                }
                None => {
                    downstream = Downstream::MayConvert;
                    Box::new(|| Automatic::Desktop(display_profile::Desktop::Wayland))
                }
            },
            #[cfg(target_os = "linux")]
            NativeWindow::XWayland => {
                downstream = Downstream::MayConvert;
                Box::new(|| Automatic::Desktop(display_profile::Desktop::XWayland))
            }
            _ => Box::new(move || {
                let loaded = match display_id {
                    Some(id) => negs_app::platform::monitor_icc_profile_bytes_for_display(id),
                    None => negs_app::platform::monitor_icc_profile_bytes(),
                };
                let source = if cfg!(windows) { Source::Windows } else { Source::MacOs };
                match loaded {
                    Some((bytes, path)) => Automatic::Found(Found { bytes, path, source }),
                    None => Automatic::Nothing,
                }
            }),
        };
        let resolved = display_profile::resolve(choice, downstream, automatic);
        DisplayColorProfile {
            transform: resolved.transform.map(Arc::new),
            label: resolved.line,
            note: resolved.note,
            display_key,
        }
    }
}

/// A pixel rectangle within the oriented, cropped source photograph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Ready-to-paint BGRA8 display image, plus the source region it covers (for zoomed tiles).
#[derive(Clone)]
pub struct PreparedImage {
    pub render_image: Arc<RenderImage>,
    /// If `Some`, this image is a native-resolution crop of the oriented photo
    /// covering `region` (in oriented photo pixels); otherwise it covers the full photo/document.
    pub region: Option<SourceRegion>,
}

/// Converts a raw BGRA8 buffer (`width * height * 4`) into a GPUI `RenderImage`.
pub fn bgra_to_render_image(bgra: Vec<u8>, width: u32, height: u32) -> Arc<RenderImage> {
    let img = image::RgbaImage::from_raw(width, height, bgra)
        .expect("BGRA buffer length must match width * height * 4");
    Arc::new(RenderImage::new(smallvec![image::Frame::new(img)]))
}

#[inline]
pub fn srgb_decode(x: f32) -> f32 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn srgb_encode(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.0031308 {
        x * 12.92
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_decode_lut() -> [f32; 256] {
    std::array::from_fn(|i| srgb_decode(i as f32 / 255.0))
}

/// Converts linear RGB (sRGB primaries, or Rec. 2020 primaries if `wide`)
/// into color-managed BGRA8 (`[b, g, r, 255]`) for GPUI `RenderImage`.
#[inline]
pub fn color_manage_linear_to_bgra(
    mut rgb: [f32; 3],
    wide: bool,
    cm: Option<&icc::Transform>,
) -> [u8; 4] {
    if wide {
        let m = icc::REC2020_TO_SRGB;
        let s = rgb;
        // Unclipped Rec. 2020 -> linear sRGB so wide-gamut displays keep out-of-sRGB colors.
        rgb = [
            m[0][0] * s[0] + m[0][1] * s[1] + m[0][2] * s[2],
            m[1][0] * s[0] + m[1][1] * s[1] + m[1][2] * s[2],
            m[2][0] * s[0] + m[2][1] * s[1] + m[2][2] * s[2],
        ];
    }
    let encoded = match cm {
        Some(t) => {
            let max_idx = t.lut.len() - 1;
            let last = max_idx as f32;
            std::array::from_fn(|c| {
                let m = t.matrix[c][0] * rgb[0]
                    + t.matrix[c][1] * rgb[1]
                    + t.matrix[c][2] * rgb[2];
                let p = srgb_encode(m) * last;
                let i = (p.floor() as usize).min(max_idx);
                let j = (i + 1).min(max_idx);
                let frac = p - i as f32;
                t.lut[i][c] + (t.lut[j][c] - t.lut[i][c]) * frac
            })
        }
        None => rgb.map(srgb_encode),
    };
    let r = (encoded[0].clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (encoded[1].clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (encoded[2].clamp(0.0, 1.0) * 255.0).round() as u8;
    [b, g, r, 255]
}

/// Converts a single sRGB 8-bit color (such as a border mat) through the display ICC transform.
pub fn color_manage_srgb_to_bgra(rgb8: [u8; 3], cm: Option<&icc::Transform>) -> [u8; 4] {
    let linear = [
        srgb_decode(rgb8[0] as f32 / 255.0),
        srgb_decode(rgb8[1] as f32 / 255.0),
        srgb_decode(rgb8[2] as f32 / 255.0),
    ];
    color_manage_linear_to_bgra(linear, false, cm)
}

/// Converts a color-managed sRGB border color to GPUI `Hsla` (for zoomed-in mat backgrounds).
///
/// On macOS, GPUI's Metal shader converts `Hsla` from sRGB to Display P3, so
/// returning plain sRGB avoids converting twice.
pub fn color_manage_border_hsla(color: BorderColor, cm: Option<&icc::Transform>) -> gpui::Hsla {
    #[cfg(target_os = "macos")]
    {
        let _ = cm;
        let hex = ((color.0[0] as u32) << 16) | ((color.0[1] as u32) << 8) | (color.0[2] as u32);
        gpui::rgb(hex).into()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let bgra = color_manage_srgb_to_bgra(color.0, cm);
        let hex = ((bgra[2] as u32) << 16) | ((bgra[1] as u32) << 8) | (bgra[0] as u32);
        gpui::rgb(hex).into()
    }
}

/// Converts a non-linear sRGB `[0..1]` UI colour to the GPUI surface's native
/// RGB encoding for bitmaps (`RenderImage`) that bypass GPUI's `hsla_to_rgba`
/// shader (e.g., mark sprites, dodge/burn masks).
/// On macOS this converts sRGB → Display P3; elsewhere it is identity.
#[inline]
pub fn srgb_to_surface_f32(rgb: [f32; 3]) -> [f32; 3] {
    #[cfg(target_os = "macos")]
    {
        let lin = [srgb_decode(rgb[0].clamp(0.0, 1.0)), srgb_decode(rgb[1].clamp(0.0, 1.0)), srgb_decode(rgb[2].clamp(0.0, 1.0))];
        let m = icc::SRGB_TO_DISPLAY_P3;
        [
            srgb_encode(m[0][0] * lin[0] + m[0][1] * lin[1] + m[0][2] * lin[2]),
            srgb_encode(m[1][0] * lin[0] + m[1][1] * lin[1] + m[1][2] * lin[2]),
            srgb_encode(m[2][0] * lin[0] + m[2][1] * lin[1] + m[2][2] * lin[2]),
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        rgb
    }
}

/// Converts an 8-bit sRGB UI pixel + alpha to BGRA8 in the GPUI surface's
/// native encoding (Display P3 on macOS, sRGB elsewhere), preserving `alpha`.
#[inline]
pub fn srgb_to_surface_bgra8(rgb: [u8; 3], alpha: u8) -> [u8; 4] {
    #[cfg(target_os = "macos")]
    {
        if alpha == 0 {
            return [0, 0, 0, 0];
        }
        let p3 = srgb_to_surface_f32([rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0]);
        [
            (p3[2].clamp(0.0, 1.0) * 255.0).round() as u8,
            (p3[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (p3[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            alpha,
        ]
    }
    #[cfg(not(target_os = "macos"))]
    {
        [rgb[2], rgb[1], rgb[0], alpha]
    }
}

/// Computes the oriented, cropped dimensions `(width, height)` in source pixels.
pub fn oriented_cropped_dimensions(
    src_w: u32,
    src_h: u32,
    orientation: Orientation,
    crop: &CropSettings,
) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (1, 1);
    }
    let px_rect = crop.pixels(CropSize::new(src_w as f64, src_h as f64));
    let cw = (px_rect.width.round() as u32).clamp(1, src_w);
    let ch = (px_rect.height.round() as u32).clamp(1, src_h);
    if orientation.turns.rem_euclid(2) == 1 {
        (ch, cw)
    } else {
        (cw, ch)
    }
}

/// Computes the axis-aligned crop box `(x0, y0, cw, ch)` in unrotated source pixels.
fn axis_crop_box(src_w: u32, src_h: u32, crop: &CropSettings) -> (u32, u32, u32, u32) {
    if !crop.cropped() || crop.angle != 0.0 {
        return (0, 0, src_w, src_h);
    }
    let r = crop.pixels(CropSize::new(src_w as f64, src_h as f64));
    let x0 = (r.x.round() as i64).clamp(0, (src_w - 1) as i64) as u32;
    let y0 = (r.y.round() as i64).clamp(0, (src_h - 1) as i64) as u32;
    let cw = (r.width.round() as u32).clamp(1, src_w - x0);
    let ch = (r.height.round() as u32).clamp(1, src_h - y0);
    (x0, y0, cw, ch)
}

/// Maps an oriented cropped pixel `(ox, oy)` back to an unrotated, unflipped source pixel `(sx, sy)`.
#[inline]
pub fn oriented_to_source(
    ox: u32,
    oy: u32,
    cx0: u32,
    cy0: u32,
    cw: u32,
    ch: u32,
    orientation: Orientation,
) -> (u32, u32) {
    let turns = orientation.turns.rem_euclid(4);
    let (fx, fy) = match turns {
        0 => (ox, oy),
        1 => (oy, ch - 1 - ox),
        2 => (cw - 1 - ox, ch - 1 - oy),
        _ => (cw - 1 - oy, ox),
    };
    let ux = if orientation.flip { cw - 1 - fx } else { fx };
    (cx0 + ux, cy0 + fy)
}

/// Fused linear-light Lanczos-3 downscale + orientation + crop + color management -> BGRA8.
///
/// Produces exact `target_w × target_h` physical pixels packed as `[b, g, r, 255]`.
pub fn resample_and_color_manage_bgra(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    wide: bool,
    orientation: Orientation,
    crop: &CropSettings,
    target_w: u32,
    target_h: u32,
    cm: Option<&icc::Transform>,
) -> Vec<u8> {
    resample_and_color_manage_bgra_with_vignette(
        rgba,
        src_w,
        src_h,
        wide,
        orientation,
        crop,
        VignetteParams::default(),
        target_w,
        target_h,
        cm,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn resample_and_color_manage_bgra_with_vignette(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    wide: bool,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    target_w: u32,
    target_h: u32,
    cm: Option<&icc::Transform>,
) -> Vec<u8> {
    let (oriented_w, oriented_h) = oriented_cropped_dimensions(src_w, src_h, orientation, crop);
    resample_region_and_color_manage_bgra_with_vignette(
        rgba,
        src_w,
        src_h,
        wide,
        orientation,
        crop,
        vignette,
        SourceRegion {
            x: 0,
            y: 0,
            width: oriented_w,
            height: oriented_h,
        },
        target_w,
        target_h,
        cm,
    )
}

/// Fused linear-light Lanczos-3 downscale of a `region` of the oriented, cropped
/// photograph into exact `target_w × target_h` color-managed BGRA8 pixels, with
/// optional post-crop linear-light vignette.
#[allow(clippy::too_many_arguments)]
pub fn resample_region_and_color_manage_bgra_with_vignette(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    wide: bool,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    region: SourceRegion,
    target_w: u32,
    target_h: u32,
    cm: Option<&icc::Transform>,
) -> Vec<u8> {
    let target_w = target_w.max(1);
    let target_h = target_h.max(1);
    let lut = srgb_decode_lut();

    let (oriented_w, oriented_h) = oriented_cropped_dimensions(src_w, src_h, orientation, crop);
    let vig = PreparedVignette::new(&vignette, oriented_w, oriented_h);
    let rx = region.x.min(oriented_w.saturating_sub(1));
    let ry = region.y.min(oriented_h.saturating_sub(1));
    let rw = region.width.clamp(1, oriented_w - rx);
    let rh = region.height.clamp(1, oriented_h - ry);
    let clamped = SourceRegion {
        x: rx,
        y: ry,
        width: rw,
        height: rh,
    };

    if crop.angle.abs() > 1e-6 {
        return render_straightened_region_bgra(
            rgba,
            src_w,
            src_h,
            wide,
            orientation,
            crop,
            vig.as_ref(),
            oriented_w,
            oriented_h,
            clamped,
            target_w,
            target_h,
            cm,
            &lut,
        );
    }

    let (cx0, cy0, cw, ch) = axis_crop_box(src_w, src_h, crop);
    let turns = orientation.turns.rem_euclid(4);

    // Fast path: exact 1:1 size with no resampling needed.
    if target_w == rw && target_h == rh {
        return extract_region_color_managed_bgra_with_vignette(
            rgba,
            src_w,
            src_h,
            wide,
            orientation,
            crop,
            vignette,
            clamped,
            cm,
        );
    }

    let across = exact_fit::coefficients(rw, target_w);
    let down = exact_fit::coefficients(rh, target_h);
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16);

    // Pass 1 (Horizontal): decode sRGB -> linear light, resample across to `target_w × rh`.
    let mut middle = vec![0.0f32; target_w as usize * rh as usize * 3];
    let rows_each = (rh as usize).div_ceil(threads).max(1);
    let identity_orient = turns == 0 && !orientation.flip;

    std::thread::scope(|scope| {
        for (chunk, out_chunk) in middle
            .chunks_mut(rows_each * target_w as usize * 3)
            .enumerate()
        {
            let across = &across;
            let lut = &lut;
            scope.spawn(move || {
                for (r, row) in out_chunk.chunks_mut(target_w as usize * 3).enumerate() {
                    let oy = ry + (chunk * rows_each + r) as u32;
                    if identity_orient {
                        let src_row_off = (cy0 + oy) as usize * src_w as usize * 4;
                        for (x, (start, weights)) in across.iter().enumerate() {
                            let mut sum = [0.0f32; 3];
                            let base_x = (cx0 + rx + *start) as usize;
                            for (k, &weight) in weights.iter().enumerate() {
                                let p = src_row_off + (base_x + k) * 4;
                                sum[0] += weight * lut[rgba[p] as usize];
                                sum[1] += weight * lut[rgba[p + 1] as usize];
                                sum[2] += weight * lut[rgba[p + 2] as usize];
                            }
                            let dst = x * 3;
                            row[dst] = sum[0];
                            row[dst + 1] = sum[1];
                            row[dst + 2] = sum[2];
                        }
                    } else {
                        for (x, (start, weights)) in across.iter().enumerate() {
                            let mut sum = [0.0f32; 3];
                            for (k, &weight) in weights.iter().enumerate() {
                                let ox = rx + *start + k as u32;
                                let (sx, sy) =
                                    oriented_to_source(ox, oy, cx0, cy0, cw, ch, orientation);
                                let p = (sy as usize * src_w as usize + sx as usize) * 4;
                                sum[0] += weight * lut[rgba[p] as usize];
                                sum[1] += weight * lut[rgba[p + 1] as usize];
                                sum[2] += weight * lut[rgba[p + 2] as usize];
                            }
                            let dst = x * 3;
                            row[dst] = sum[0];
                            row[dst + 1] = sum[1];
                            row[dst + 2] = sum[2];
                        }
                    }
                }
            });
        }
    });

    // Pass 2 (Vertical + Color Management + BGRA8 pack): `target_w × target_h`.
    let mut out = vec![0u8; target_w as usize * target_h as usize * 4];
    let out_rows_each = (target_h as usize).div_ceil(threads).max(1);

    let vig_ref = vig.as_ref();
    std::thread::scope(|scope| {
        for (chunk, out_chunk) in out
            .chunks_mut(out_rows_each * target_w as usize * 4)
            .enumerate()
        {
            let down = &down;
            let middle = &middle;
            scope.spawn(move || {
                let tw = target_w as usize;
                let inv_ow = 1.0 / oriented_w.max(1) as f32;
                let inv_oh = 1.0 / oriented_h.max(1) as f32;
                let sx_step = clamped.width as f32 / target_w as f32;
                let sy_step = clamped.height as f32 / target_h as f32;
                for (r, row) in out_chunk.chunks_mut(tw * 4).enumerate() {
                    let y = chunk * out_rows_each + r;
                    let (start, weights) = &down[y];
                    let start = *start as usize;
                    let v = (clamped.y as f32 + (y as f32 + 0.5) * sy_step) * inv_oh;
                    for x in 0..tw {
                        let mut sum = [0.0f32; 3];
                        for (k, &weight) in weights.iter().enumerate() {
                            let p = ((start + k) * tw + x) * 3;
                            sum[0] += weight * middle[p];
                            sum[1] += weight * middle[p + 1];
                            sum[2] += weight * middle[p + 2];
                        }
                        let rgb = if let Some(vig) = vig_ref {
                            let u = (clamped.x as f32 + (x as f32 + 0.5) * sx_step) * inv_ow;
                            vig.apply_linear_rgb(sum, u, v)
                        } else {
                            sum
                        };
                        let bgra = color_manage_linear_to_bgra(rgb, wide, cm);
                        let dst = x * 4;
                        row[dst..dst + 4].copy_from_slice(&bgra);
                    }
                }
            });
        }
    });

    out
}

/// Extracts a native-resolution `region` of the oriented, cropped photograph and applies
/// linear-light color management into BGRA8 (`[b, g, r, 255]`). Used for zoom >= 100%.
pub fn extract_region_color_managed_bgra(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    wide: bool,
    orientation: Orientation,
    crop: &CropSettings,
    region: SourceRegion,
    cm: Option<&icc::Transform>,
) -> Vec<u8> {
    extract_region_color_managed_bgra_with_vignette(
        rgba,
        src_w,
        src_h,
        wide,
        orientation,
        crop,
        VignetteParams::default(),
        region,
        cm,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn extract_region_color_managed_bgra_with_vignette(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    wide: bool,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    region: SourceRegion,
    cm: Option<&icc::Transform>,
) -> Vec<u8> {
    let lut = srgb_decode_lut();
    let (cx0, cy0, cw, ch) = axis_crop_box(src_w, src_h, crop);
    let turns = orientation.turns.rem_euclid(4);
    let (oriented_w, oriented_h) = if turns % 2 == 1 { (ch, cw) } else { (cw, ch) };
    let vig = PreparedVignette::new(&vignette, oriented_w, oriented_h);

    let rx = region.x.min(oriented_w.saturating_sub(1));
    let ry = region.y.min(oriented_h.saturating_sub(1));
    let rw = region.width.clamp(1, oriented_w - rx);
    let rh = region.height.clamp(1, oriented_h - ry);

    let mut out = vec![0u8; rw as usize * rh as usize * 4];
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16);
    let rows_each = (rh as usize).div_ceil(threads).max(1);
    let identity_orient = turns == 0 && !orientation.flip;

    let vig_ref = vig.as_ref();
    std::thread::scope(|scope| {
        for (chunk, out_chunk) in out.chunks_mut(rows_each * rw as usize * 4).enumerate() {
            let lut = &lut;
            scope.spawn(move || {
                for (r, row) in out_chunk.chunks_mut(rw as usize * 4).enumerate() {
                    let oy = ry + (chunk * rows_each + r) as u32;
                    if identity_orient {
                        let src_row_off = (cy0 + oy) as usize * src_w as usize * 4;
                        let base_x = (cx0 + rx) as usize;
                        for tx in 0..rw as usize {
                            let p = src_row_off + (base_x + tx) * 4;
                            let mut rgb = [
                                lut[rgba[p] as usize],
                                lut[rgba[p + 1] as usize],
                                lut[rgba[p + 2] as usize],
                            ];
                            if let Some(vig) = vig_ref {
                                rgb = vig.apply_linear_rgb_at(rgb, rx + tx as u32, oy);
                            }
                            let bgra = color_manage_linear_to_bgra(rgb, wide, cm);
                            let dst = tx * 4;
                            row[dst..dst + 4].copy_from_slice(&bgra);
                        }
                    } else {
                        for tx in 0..rw as u32 {
                            let ox = rx + tx;
                            let (sx, sy) =
                                oriented_to_source(ox, oy, cx0, cy0, cw, ch, orientation);
                            let p = (sy as usize * src_w as usize + sx as usize) * 4;
                            let mut rgb = [
                                lut[rgba[p] as usize],
                                lut[rgba[p + 1] as usize],
                                lut[rgba[p + 2] as usize],
                            ];
                            if let Some(vig) = vig_ref {
                                rgb = vig.apply_linear_rgb_at(rgb, ox, oy);
                            }
                            let bgra = color_manage_linear_to_bgra(rgb, wide, cm);
                            let dst = tx as usize * 4;
                            row[dst..dst + 4].copy_from_slice(&bgra);
                        }
                    }
                }
            });
        }
    });

    out
}

/// Straightened (non-zero `crop.angle`) region resample + color management in linear light.
#[allow(clippy::too_many_arguments)]
fn render_straightened_region_bgra(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    wide: bool,
    orientation: Orientation,
    crop: &CropSettings,
    vig: Option<&PreparedVignette>,
    oriented_w: u32,
    oriented_h: u32,
    region: SourceRegion,
    target_w: u32,
    target_h: u32,
    cm: Option<&icc::Transform>,
    lut: &[f32; 256],
) -> Vec<u8> {
    let turned = if orientation.turns.rem_euclid(2) == 1 {
        CropSize::new(src_h as f64, src_w as f64)
    } else {
        CropSize::new(src_w as f64, src_h as f64)
    };
    let mut out = vec![0u8; target_w as usize * target_h as usize * 4];
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16);
    let rows_each = (target_h as usize).div_ceil(threads).max(1);
    let ow = oriented_w.max(1) as f64;
    let oh = oriented_h.max(1) as f64;

    std::thread::scope(|scope| {
        for (chunk, out_chunk) in out
            .chunks_mut(rows_each * target_w as usize * 4)
            .enumerate()
        {
            scope.spawn(move || {
                for (r, row) in out_chunk.chunks_mut(target_w as usize * 4).enumerate() {
                    let y = chunk * rows_each + r;
                    let v = (region.y as f64 + (y as f64 + 0.5) * region.height as f64 / target_h as f64) / oh;
                    for x in 0..target_w as usize {
                        let u = (region.x as f64 + (x as f64 + 0.5) * region.width as f64 / target_w as f64) / ow;
                        let mut rgb = match crop::unshown_point(orientation, crop, turned, [u, v]) {
                            Some(pt) => sample_bilinear_linear(
                                rgba,
                                src_w,
                                src_h,
                                pt.x as f32,
                                pt.y as f32,
                                lut,
                            ),
                            None => [0.0, 0.0, 0.0],
                        };
                        if let Some(vig) = vig {
                            rgb = vig.apply_linear_rgb(rgb, u as f32, v as f32);
                        }
                        let bgra = color_manage_linear_to_bgra(rgb, wide, cm);
                        let dst = x * 4;
                        row[dst..dst + 4].copy_from_slice(&bgra);
                    }
                }
            });
        }
    });

    out
}

#[inline]
fn sample_bilinear_linear(
    rgba: &[u8],
    w: u32,
    h: u32,
    u: f32,
    v: f32,
    lut: &[f32; 256],
) -> [f32; 3] {
    let fx = (u * w as f32 - 0.5).clamp(0.0, (w.saturating_sub(1)) as f32);
    let fy = (v * h as f32 - 0.5).clamp(0.0, (h.saturating_sub(1)) as f32);
    let x0 = fx.floor() as u32;
    let y0 = fy.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;

    let mut sum = [0.0f32; 3];
    let weights = [
        (x0, y0, (1.0 - tx) * (1.0 - ty)),
        (x1, y0, tx * (1.0 - ty)),
        (x0, y1, (1.0 - tx) * ty),
        (x1, y1, tx * ty),
    ];
    for (sx, sy, weight) in weights {
        let p = (sy as usize * w as usize + sx as usize) * 4;
        sum[0] += weight * lut[rgba[p] as usize];
        sum[1] += weight * lut[rgba[p + 1] as usize];
        sum[2] += weight * lut[rgba[p + 2] as usize];
    }
    sum
}

/// Composites a Solid or Keyline border around an already color-managed BGRA8 photo
/// at exact physical dimensions `(doc_tw, doc_th)`.
fn composite_solid_border(
    photo_bgra: &[u8],
    photo_tw: u32,
    photo_th: u32,
    doc_tw: u32,
    doc_th: u32,
    border: BorderSettings,
    oriented_w: u32,
    oriented_h: u32,
    cm: Option<&icc::Transform>,
) -> Vec<u8> {
    let mat = color_manage_srgb_to_bgra(border.color.0, cm);
    let mut out = vec![0u8; doc_tw as usize * doc_th as usize * 4];
    for px in out.chunks_exact_mut(4) {
        px.copy_from_slice(&mat);
    }

    let pad_x = (doc_tw.saturating_sub(photo_tw)) / 2;
    let pad_y = (doc_th.saturating_sub(photo_th)) / 2;

    if border.style == BorderStyle::Keyline {
        let keyline_photo = border.keyline(oriented_w, oriented_h) as f64;
        let scale = photo_tw as f64 / oriented_w.max(1) as f64;
        let k_px = (keyline_photo * scale).round().max(1.0) as u32;
        let line_col = color_manage_srgb_to_bgra(border.line_color.0, cm);
        let kx0 = pad_x.saturating_sub(k_px);
        let ky0 = pad_y.saturating_sub(k_px);
        let kx1 = (pad_x + photo_tw + k_px).min(doc_tw);
        let ky1 = (pad_y + photo_th + k_px).min(doc_th);
        for y in ky0..ky1 {
            let row_off = y as usize * doc_tw as usize * 4;
            for x in kx0..kx1 {
                let dst = row_off + x as usize * 4;
                out[dst..dst + 4].copy_from_slice(&line_col);
            }
        }
    }

    for y in 0..photo_th.min(doc_th.saturating_sub(pad_y)) {
        let src_row = y as usize * photo_tw as usize * 4;
        let dst_row = ((pad_y + y) as usize * doc_tw as usize + pad_x as usize) * 4;
        let copy_len = photo_tw.min(doc_tw.saturating_sub(pad_x)) as usize * 4;
        out[dst_row..dst_row + copy_len].copy_from_slice(&photo_bgra[src_row..src_row + copy_len]);
    }
    out
}

/// Prepares an exact-fit (downscaled) color-managed `RenderImage` from a `Picture`.
///
/// `target_w × target_h` are the exact physical screen pixels of the displayed document
/// (including solid/keyline border if enabled).
#[allow(clippy::too_many_arguments)]
pub fn prepare_exact_fit(
    picture: &Picture,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    border: Option<BorderSettings>,
    film: &str,
    target_w: u32,
    target_h: u32,
    cm: Option<&icc::Transform>,
) -> Option<PreparedImage> {
    let target_w = target_w.max(1);
    let target_h = target_h.max(1);
    let (oriented_w, oriented_h) =
        oriented_cropped_dimensions(picture.width, picture.height, orientation, crop);

    let active_border = border.and_then(|b| {
        b.shown(oriented_w, oriented_h)
            .filter(|s| matches!(s.style, BorderStyle::Solid | BorderStyle::Keyline))
    });

    let bgra = picture.with_pixels(|rgba| {
        if let Some(b) = active_border {
            let (doc_w, doc_h) = b.document(oriented_w, oriented_h, film);
            let photo_tw = ((oriented_w as f64 / doc_w.max(1) as f64) * target_w as f64)
                .round()
                .clamp(1.0, target_w as f64) as u32;
            let photo_th = ((oriented_h as f64 / doc_h.max(1) as f64) * target_h as f64)
                .round()
                .clamp(1.0, target_h as f64) as u32;
            let photo_bgra = resample_and_color_manage_bgra_with_vignette(
                rgba,
                picture.width,
                picture.height,
                picture.wide,
                orientation,
                crop,
                vignette,
                photo_tw,
                photo_th,
                cm,
            );
            composite_solid_border(
                &photo_bgra,
                photo_tw,
                photo_th,
                target_w,
                target_h,
                b,
                oriented_w,
                oriented_h,
                cm,
            )
        } else {
            resample_and_color_manage_bgra_with_vignette(
                rgba,
                picture.width,
                picture.height,
                picture.wide,
                orientation,
                crop,
                vignette,
                target_w,
                target_h,
                cm,
            )
        }
    })?;

    Some(PreparedImage {
        render_image: bgra_to_render_image(bgra, target_w, target_h),
        region: None,
    })
}

/// Prepares an exact-fit (downscaled) color-managed tile covering `region` of the
/// oriented photograph at exact physical dimensions `target_w × target_h`.
///
/// Used when zoomed `< 100%` on large photographs whose whole zoomed document would
/// exceed the viewport, so only the visible tile (+ pan margin) is resampled.
#[allow(clippy::too_many_arguments)]
pub fn prepare_exact_fit_region(
    picture: &Picture,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    region: SourceRegion,
    target_w: u32,
    target_h: u32,
    cm: Option<&icc::Transform>,
) -> Option<PreparedImage> {
    let target_w = target_w.max(1);
    let target_h = target_h.max(1);
    let (oriented_w, oriented_h) =
        oriented_cropped_dimensions(picture.width, picture.height, orientation, crop);
    let rx = region.x.min(oriented_w.saturating_sub(1));
    let ry = region.y.min(oriented_h.saturating_sub(1));
    let rw = region.width.clamp(1, oriented_w - rx);
    let rh = region.height.clamp(1, oriented_h - ry);
    let clamped = SourceRegion {
        x: rx,
        y: ry,
        width: rw,
        height: rh,
    };

    let bgra = picture.with_pixels(|rgba| {
        resample_region_and_color_manage_bgra_with_vignette(
            rgba,
            picture.width,
            picture.height,
            picture.wide,
            orientation,
            crop,
            vignette,
            clamped,
            target_w,
            target_h,
            cm,
        )
    })?;

    Some(PreparedImage {
        render_image: bgra_to_render_image(bgra, target_w, target_h),
        region: Some(clamped),
    })
}

/// Prepares a native-resolution visible tile for zoomed views (`zoom >= 1.0`).
pub fn prepare_zoomed_tile(
    picture: &Picture,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    region: SourceRegion,
    cm: Option<&icc::Transform>,
) -> Option<PreparedImage> {
    let (oriented_w, oriented_h) =
        oriented_cropped_dimensions(picture.width, picture.height, orientation, crop);
    let vig = PreparedVignette::new(&vignette, oriented_w, oriented_h);
    let rx = region.x.min(oriented_w.saturating_sub(1));
    let ry = region.y.min(oriented_h.saturating_sub(1));
    let rw = region.width.clamp(1, oriented_w - rx);
    let rh = region.height.clamp(1, oriented_h - ry);
    let clamped = SourceRegion {
        x: rx,
        y: ry,
        width: rw,
        height: rh,
    };

    let bgra = picture.with_pixels(|rgba| {
        if crop.angle.abs() > 1e-6 {
            let lut = srgb_decode_lut();
            render_straightened_region_bgra(
                rgba,
                picture.width,
                picture.height,
                picture.wide,
                orientation,
                crop,
                vig.as_ref(),
                oriented_w,
                oriented_h,
                clamped,
                rw,
                rh,
                cm,
                &lut,
            )
        } else {
            extract_region_color_managed_bgra_with_vignette(
                rgba,
                picture.width,
                picture.height,
                picture.wide,
                orientation,
                crop,
                vignette,
                clamped,
                cm,
            )
        }
    })?;

    Some(PreparedImage {
        render_image: bgra_to_render_image(bgra, rw, rh),
        region: Some(clamped),
    })
}

/// The film borders (Film, 35mm) drawn over the photograph: the exporter's
/// own border (`spektrafilm-io::border`) around a stand-in photograph whose
/// whole document is about `target_w × target_h`, as straight-alpha BGRA. It
/// is clear where the photograph shows and opaque where the frame covers it.
/// Bordering an all-black and an all-white stand-in gives the frame's
/// colour and alpha exactly, since the textures blend over the photograph
/// linearly in their 8-bit values. None for Solid and Keyline (drawn as
/// mats), or when the border or its textures can't be had.
#[allow(clippy::too_many_arguments)]
pub fn prepare_film_frame_overlay(
    border: BorderSettings,
    film: &str,
    film_seed: u32,
    oriented_w: u32,
    oriented_h: u32,
    target_w: u32,
    target_h: u32,
    data: &std::path::Path,
    cm: Option<&icc::Transform>,
) -> Option<(Arc<RenderImage>, (u32, u32))> {
    use spektrafilm_io::border::{self as io_border, BorderOptions, FilmFormat, Rgb};
    if !matches!(border.style, BorderStyle::Film | BorderStyle::Film35) {
        return None;
    }
    let (doc_w, doc_h) = border.document(oriented_w, oriented_h, film);
    let scale = (target_w.max(1) as f64 / doc_w.max(1) as f64).min(target_h.max(1) as f64 / doc_h.max(1) as f64);
    let mut pw = ((oriented_w as f64 * scale).round() as u32).max(16);
    let mut ph = ((oriented_h as f64 * scale).round() as u32).max(16);
    // The strip needs its frame's shape, which rounding can just miss.
    if border.style == BorderStyle::Film35 && FilmFormat::of(pw, ph).is_none() {
        let ratio = match FilmFormat::of(oriented_w, oriented_h)? {
            FilmFormat::Full => 1.5,
            FilmFormat::Half => 4.0 / 3.0,
        };
        if pw >= ph {
            ph = ((pw as f64 / ratio).round() as u32).max(1);
        } else {
            pw = ((ph as f64 / ratio).round() as u32).max(1);
        }
    }
    let options = BorderOptions {
        width: border.style_width(),
        line: border.line,
        color: Rgb(border.color.0),
        line_color: Rgb(border.line_color.0),
        seed: film_seed,
    };
    let load = |name: &str| -> anyhow::Result<image::DynamicImage> { Ok(image::open(data.join(name))?) };
    let bordered = |value: u8| -> Option<(Vec<u8>, u32, u32)> {
        let photo = vec![value; pw as usize * ph as usize * 3];
        let (out, w, h) = io_border::add_border_rgb8_with(&photo, pw, ph, border.style, &options, film, &load).ok()?;
        Some(if border.instagram {
            io_border::extend_for_instagram_rgb8(&out, w, h, border.style, &options)
        } else {
            (out, w, h)
        })
    };
    let (on_black, on_white) = std::thread::scope(|scope| {
        let white = scope.spawn(|| bordered(255));
        (bordered(0), white.join().ok().flatten())
    });
    let ((on_black, w, h), (on_white, w2, h2)) = (on_black?, on_white?);
    if (w, h) != (w2, h2) {
        return None;
    }
    let mut managed: std::collections::HashMap<[u8; 3], [u8; 4]> = std::collections::HashMap::new();
    let mut bgra = vec![0u8; w as usize * h as usize * 4];
    for ((out, b), wh) in bgra.chunks_exact_mut(4).zip(on_black.chunks_exact(3)).zip(on_white.chunks_exact(3)) {
        // out = colour × a + photo × (1 − a), so white − black = 255 × (1 − a).
        let clear = (0..3).map(|c| wh[c].saturating_sub(b[c]) as u32).sum::<u32>() as f32 / (3.0 * 255.0);
        let alpha = 1.0 - clear;
        if alpha <= 0.5 / 255.0 {
            continue;
        }
        let colour: [u8; 3] = std::array::from_fn(|c| (b[c] as f32 / alpha).round().clamp(0.0, 255.0) as u8);
        let mut px = *managed.entry(colour).or_insert_with(|| color_manage_srgb_to_bgra(colour, cm));
        px[3] = (alpha * 255.0).round() as u8;
        out.copy_from_slice(&px);
    }
    Some((bgra_to_render_image(bgra, w, h), (w, h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use negs_app::crop::Rect as CropRect;
    use std::path::Path;

    /// Display P3 D50 colorants matching `negs_app::icc::tests`.
    const P3_COLORANTS: [[f64; 3]; 3] = [
        [0.5151, 0.2920, 0.1571],
        [0.2412, 0.6922, 0.0666],
        [-0.0011, 0.0419, 0.7841],
    ];

    fn display_p3_transform() -> icc::Transform {
        let srgb_curve = icc::Curve::Parametric(
            3,
            vec![2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045],
        );
        let profile = icc::MatrixProfile {
            colorants: P3_COLORANTS,
            curves: [srgb_curve.clone(), srgb_curve.clone(), srgb_curve],
        };
        profile
            .transform(Path::new("Display P3"))
            .expect("Display P3 transform")
    }

    #[test]
    fn bgra_channel_order_on_srgb() {
        // Pure sRGB red [255, 0, 0, 255] -> GPUI BGRA [0, 0, 255, 255].
        let red_rgba = vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255];
        let out = resample_and_color_manage_bgra(
            &red_rgba,
            4,
            1,
            false,
            Orientation::default(),
            &CropSettings::default(),
            4,
            1,
            None,
        );
        assert_eq!(&out[0..4], &[0, 0, 255, 255], "red must pack as BGRA [0,0,255,255]");
        assert_eq!(&out[4..8], &[0, 255, 0, 255], "green must pack as BGRA [0,255,0,255]");
        assert_eq!(&out[8..12], &[255, 0, 0, 255], "blue must pack as BGRA [255,0,0,255]");
        assert_eq!(&out[12..16], &[255, 255, 255, 255], "white stays white");
    }

    #[test]
    fn display_p3_desaturates_srgb_red() {
        let p3 = display_p3_transform();
        let red_rgba = vec![255, 0, 0, 255];
        let out = resample_and_color_manage_bgra(
            &red_rgba,
            1,
            1,
            false,
            Orientation::default(),
            &CropSettings::default(),
            1,
            1,
            Some(&p3),
        );
        let (b, g, r, a) = (out[0], out[1], out[2], out[3]);
        assert_eq!(a, 255);
        assert!(r < 240 && r > 220, "sRGB red on P3 should have R < 240, got R={r} G={g} B={b}");
        assert!(g > 30 && g < 70, "sRGB red on P3 should add green > 30, got R={r} G={g} B={b}");
    }

    #[test]
    fn rec2020_wide_gamut_on_display_p3_preserves_out_of_srgb_saturation() {
        let p3 = display_p3_transform();
        // Pure Rec. 2020 red is far outside sRGB; unclipped Rec.2020->sRGB->P3
        // must NOT clip at sRGB red (~234) and must saturate P3 red (R > 250, G == 0).
        let rec2020_red = vec![255, 0, 0, 255];
        let out_wide = resample_and_color_manage_bgra(
            &rec2020_red,
            1,
            1,
            true,
            Orientation::default(),
            &CropSettings::default(),
            1,
            1,
            Some(&p3),
        );
        let out_srgb = resample_and_color_manage_bgra(
            &rec2020_red,
            1,
            1,
            false,
            Orientation::default(),
            &CropSettings::default(),
            1,
            1,
            Some(&p3),
        );
        // BGRA: index 2 = R, index 1 = G
        assert!(
            out_wide[2] > out_srgb[2] + 15 && out_wide[2] == 255 && out_wide[1] == 0,
            "Rec.2020 red on P3 should preserve saturation: wide={out_wide:?}, srgb={out_srgb:?}"
        );
    }

    #[test]
    fn exact_fit_lanczos_flat_grey_and_3px_stripe_sharpness() {
        let (w, h) = (97u32, 61u32);
        let grey = vec![128u8; (w * h * 4) as usize];
        let out = resample_and_color_manage_bgra(
            &grey,
            w,
            h,
            false,
            Orientation::default(),
            &CropSettings::default(),
            40,
            25,
            None,
        );
        assert!(
            out.chunks_exact(4)
                .all(|p| p[0] == 128 && p[1] == 128 && p[2] == 128 && p[3] == 255),
            "flat grey must stay flat"
        );

        let stripes: Vec<u8> = (0..h)
            .flat_map(|_| {
                (0..w).flat_map(|x| {
                    if (x / 3) % 2 == 0 {
                        [255, 255, 255, 255]
                    } else {
                        [0, 0, 0, 255]
                    }
                })
            })
            .collect();
        let out = resample_and_color_manage_bgra(
            &stripes,
            w,
            h,
            false,
            Orientation::default(),
            &CropSettings::default(),
            58,
            37,
            None,
        );
        let row: Vec<u8> = out[12 * 58 * 4..13 * 58 * 4]
            .chunks_exact(4)
            .map(|p| p[2])
            .collect();
        let lo = *row[4..54].iter().min().unwrap();
        let hi = *row[4..54].iter().max().unwrap();
        assert!(hi > 200 && lo < 60, "3px stripes must remain crisp: {lo}..{hi}");
    }

    #[test]
    fn orientation_and_crop_match_negs_app_crop_math() {
        // 4x2 source where every pixel has a unique (x, y) signature in R=x*50, G=y*100.
        let (w, h) = (4u32, 2u32);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 50) as u8, (y * 100) as u8, 200, 255]);
            }
        }

        // Check all 8 orientations (turns 0..4, flip false/true).
        for flip in [false, true] {
            for turns in 0..4 {
                let orient = Orientation::new(turns, flip);
                let (ow, oh) = oriented_cropped_dimensions(w, h, orient, &CropSettings::default());
                let out = resample_and_color_manage_bgra(
                    &rgba,
                    w,
                    h,
                    false,
                    orient,
                    &CropSettings::default(),
                    ow,
                    oh,
                    None,
                );
                for oy in 0..oh {
                    for ox in 0..ow {
                        let shown_pt = crop::Point {
                            x: (ox as f64 + 0.5) / ow as f64,
                            y: (oy as f64 + 0.5) / oh as f64,
                        };
                        let src_pt = orient.unshown(shown_pt);
                        let expected_sx = (src_pt.x * w as f64).floor() as u32;
                        let expected_sy = (src_pt.y * h as f64).floor() as u32;
                        let idx = (oy as usize * ow as usize + ox as usize) * 4;
                        // BGRA: [2] is R (= sx*50), [1] is G (= sy*100)
                        assert_eq!(
                            (out[idx + 2], out[idx + 1]),
                            ((expected_sx * 50) as u8, (expected_sy * 100) as u8),
                            "mismatch at turns={turns} flip={flip} ({ox},{oy})"
                        );
                    }
                }
            }
        }

        // Check crop: right half (x = 0.5..1.0, y = 0.0..1.0) -> 2x2 pixels x in {2, 3}.
        let crop = CropSettings {
            rect: CropRect::new(0.5, 0.0, 0.5, 1.0),
            ..Default::default()
        };
        let (ow, oh) = oriented_cropped_dimensions(w, h, Orientation::default(), &crop);
        assert_eq!((ow, oh), (2, 2));
        let out = resample_and_color_manage_bgra(
            &rgba,
            w,
            h,
            false,
            Orientation::default(),
            &crop,
            ow,
            oh,
            None,
        );
        // Top-left of cropped image should be source (2, 0) -> R=100, G=0.
        assert_eq!((out[2], out[1]), (100, 0));
        // Bottom-right of cropped image should be source (3, 1) -> R=150, G=100.
        let br = (1 * 2 + 1) * 4;
        assert_eq!((out[br + 2], out[br + 1]), (150, 100));
    }

    #[test]
    fn resample_region_extracts_and_downscales_subregion() {
        // 40×20 image: left half solid red, right half solid blue.
        let (w, h) = (40u32, 20u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = (y as usize * w as usize + x as usize) * 4;
                if x < 20 {
                    rgba[idx..idx + 4].copy_from_slice(&[220, 20, 30, 255]);
                } else {
                    rgba[idx..idx + 4].copy_from_slice(&[30, 40, 210, 255]);
                }
            }
        }
        // Downscale only the right half (x=20..40, y=0..20) to 10×10.
        let region = SourceRegion {
            x: 20,
            y: 0,
            width: 20,
            height: 20,
        };
        let out = resample_region_and_color_manage_bgra_with_vignette(
            &rgba,
            w,
            h,
            false,
            Orientation::default(),
            &CropSettings::default(),
            VignetteParams::default(),
            region,
            10,
            10,
            None,
        );
        assert_eq!(out.len(), 10 * 10 * 4);
        for px in out.chunks_exact(4) {
            // BGRA of [30, 40, 210, 255] -> [210, 40, 30, 255].
            assert_eq!(px, &[210, 40, 30, 255]);
        }

        // Verify rotated 90° CW sub-region downscaling produces uniform valid BGRA8 output.
        let rot = Orientation::new(1, false);
        let (ow, oh) = oriented_cropped_dimensions(w, h, rot, &CropSettings::default());
        assert_eq!((ow, oh), (20, 40));
        // After 90° CW turn, source left half (red, x<20) moves to top half (oy<20).
        let top = SourceRegion {
            x: 0,
            y: 0,
            width: 20,
            height: 20,
        };
        let out_rot = resample_region_and_color_manage_bgra_with_vignette(
            &rgba,
            w,
            h,
            false,
            rot,
            &CropSettings::default(),
            VignetteParams::default(),
            top,
            10,
            10,
            None,
        );
        for px in out_rot.chunks_exact(4) {
            assert_eq!(px, &[30, 20, 220, 255]);
        }
    }

    /// The film borders' overlay: clear over the photograph's middle,
    /// opaque at the document's corners, and the document's shape.
    #[test]
    fn film_frame_overlay_frames_the_photograph() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data");
        for style in [BorderStyle::Film, BorderStyle::Film35] {
            for instagram in [false, true] {
                let border = BorderSettings { enabled: true, style, instagram, ..Default::default() };
                let (ow, oh) = (6000, 4000);
                let (dw, dh) = border.document(ow, oh, "kodak_portra_400");
                let started = std::time::Instant::now();
                let (image, (w, h)) =
                    prepare_film_frame_overlay(border, "kodak_portra_400", 42, ow, oh, 2400, 2400, &data, None).expect("overlay");
                eprintln!("{style:?} instagram {instagram}: {w}×{h} in {:?}", started.elapsed());
                let doc_aspect = dw as f64 / dh as f64;
                assert!(((w as f64 / h as f64) / doc_aspect - 1.0).abs() < 0.01, "{style:?} {w}×{h} vs {dw}×{dh}");
                let frame = image.as_bytes(0).unwrap();
                let alpha = |x: u32, y: u32| frame[(y as usize * w as usize + x as usize) * 4 + 3];
                assert_eq!(alpha(w / 2, h / 2), 0, "{style:?}: the photograph shows");
                assert_eq!(alpha(0, 0), 255, "{style:?}: the corner is covered");
                assert_eq!(alpha(w - 1, h - 1), 255, "{style:?}: the corner is covered");
            }
        }
        let solid = BorderSettings { enabled: true, ..Default::default() };
        assert!(prepare_film_frame_overlay(solid, "", 0, 600, 400, 300, 200, &data, None).is_none());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_surface_helpers_convert_srgb_to_p3_and_preserve_alpha_and_greys() {
        let red = srgb_to_surface_bgra8([255, 0, 0], 180);
        assert_eq!(red, [35, 51, 234, 180]);
        let green = srgb_to_surface_bgra8([0, 255, 0], 255);
        assert_eq!(green, [76, 251, 117, 255]);
        let blue = srgb_to_surface_bgra8([0, 0, 255], 90);
        assert_eq!(blue, [245, 0, 0, 90]);
        for g in 0..=255u8 {
            assert_eq!(srgb_to_surface_bgra8([g, g, g], 200), [g, g, g, 200], "grey {g} shifted");
        }
        // DisplayColorProfile::default() must never be None on macOS.
        assert!(DisplayColorProfile::default().transform.is_some());
    }
}

