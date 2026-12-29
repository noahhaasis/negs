//! Read-only colour sampler for evaluating developed colours and skin tones.
//!
//! Samples an `N × N` averaged patch directly from the pre-display-ICC preview
//! buffer in linear light (applying the post-crop linear-light vignette to match
//! the canvas and export), then converts to:
//! - RGB (0–255), RGB %, and HSL in the active Preview/Export colour space;
//! - CIE `L* a* b*` and `L* C* h°` via Bradford D50 adaptation (space-independent).
//!
//! Pins are stored in normalized `[0, 1]` coordinates of the uncropped,
//! unrotated, unflipped photograph so they stick across zoom, pan, crop,
//! straightening, rotation, and flip.

use spektrafilm_io::vignette::{PreparedVignette, VignetteParams};
pub use spektrafilm_math::grain_loupe;
use spektrafilm_math::colorspace::{self, RgbColourspace, SRGB};

use crate::crop::{self, CropSettings, Orientation, Point, Size};
use crate::picture::Picture;

/// Maximum number of simultaneous pinned sample points (`1`–`4`).
pub const MAX_PINS: usize = 4;

/// Centre of the human skin-tone hue band in CIE LCh (D50), matching the
/// DaVinci Resolve vectorscope skin-tone I-line across all complexions
/// (`h° ≈ 45°–65°`).
pub const SKIN_HUE_CENTER_DEG: f64 = 55.0;
/// Half-width of the skin-tone hue band (`55° ± 10°` = `45°–65°`).
pub const SKIN_HUE_HALF_WIDTH_DEG: f64 = 10.0;
/// Half-span of the compact skin-tone hue bar (`55° ± 40°` = `15°–95°`,
/// red-magenta on the left to yellow-green on the right).
pub const SKIN_BAR_HALF_SPAN_DEG: f64 = 40.0;
/// Maximum angular distance from `SKIN_HUE_CENTER_DEG` still shown as a
/// directional cue (clamped to the left or right bar edge); beyond `±90°`
/// lies blue/cyan on the opposite side of the colour wheel.
pub const SKIN_ACTIVE_MAX_DEG: f64 = 90.0;
/// Minimum CIE `C*` chroma required for hue to be meaningful (below this the
/// colour is effectively neutral / achromatic).
pub const SKIN_MIN_CHROMA: f64 = 4.0;
/// Normalized `(start, end)` range of the `45°–65°` skin-tone target band
/// along the `15°–95°` bar (`0.375..=0.625`).
pub const SKIN_BAND_BAR_RANGE: (f32, f32) = (
    (0.5 - SKIN_HUE_HALF_WIDTH_DEG / (2.0 * SKIN_BAR_HALF_SPAN_DEG)) as f32,
    (0.5 + SKIN_HUE_HALF_WIDTH_DEG / (2.0 * SKIN_BAR_HALF_SPAN_DEG)) as f32,
);

/// Classification of a sampled colour relative to the human skin-tone hue band
/// (`CIE LCh h° ≈ 45°–65°`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkinToneZone {
    /// Chroma too low (`C* < 4`) for hue to be meaningful (grey / white / black).
    Neutral,
    /// Hue falls on the opposite side of the wheel (`|Δh°| > 90°`, blue / cyan).
    OutOfRange,
    /// Hue is below the skin band (`h° < 45°`): drifting red / magenta (`+a*`).
    TooRedMagenta,
    /// Hue sits inside the skin-tone band (`45° <= h° <= 65°`).
    InBand,
    /// Hue is above the skin band (`h° > 65°`): drifting yellow / green (`+b*` / `-a*`).
    TooYellowGreen,
}

/// Evaluation of a sampled colour's space-independent CIE LCh hue against the
/// human skin-tone band (`45°–65°`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinToneReading {
    /// Classification relative to the `45°–65°` skin-tone band.
    pub zone: SkinToneZone,
    /// CIE LCh hue angle in `0..360`.
    pub hue_deg: f64,
    /// CIE LCh chroma `C*`.
    pub chroma: f64,
    /// Signed shortest angular offset from `SKIN_HUE_CENTER_DEG` (`55°`) in
    /// `(-180°, +180°]`: negative = red/magenta, positive = yellow/green.
    pub delta_deg: f64,
    /// Normalized marker position along the `15°–95°` bar (`0.0..=1.0`,
    /// where `0.5` is `55°` and `0.375..=0.625` is `45°–65°`), or `None`
    /// when `Neutral` or `OutOfRange`.
    pub bar_pos: Option<f32>,
    /// True when `bar_pos` is active but clamped at the `0.0` or `1.0` edge
    /// (`40° < |delta_deg| <= 90°`).
    pub clamped: bool,
}

impl SkinToneReading {
    /// Human-readable description for the indicator tooltip.
    pub fn tooltip(&self) -> String {
        let h = self.hue_deg.round() as i32 % 360;
        let d = self.delta_deg.round() as i32;
        match self.zone {
            SkinToneZone::Neutral => format!("Skin hue: neutral (C* {:.1})", self.chroma),
            SkinToneZone::OutOfRange => format!("Skin hue: {h}° — outside warm range"),
            SkinToneZone::InBand => format!("Skin hue: {h}° — on skin band (45°–65°)"),
            SkinToneZone::TooRedMagenta => {
                format!("Skin hue: {h}° — red / magenta ({d}° from 55°)")
            }
            SkinToneZone::TooYellowGreen => {
                format!("Skin hue: {h}° — yellow / green (+{d}° from 55°)")
            }
        }
    }
}

/// One of Ansel Adams' print zones, `0` (black) to `X` (white), in even steps
/// of CIE `L*`: zone n is centred on `L* = 10 n`, so zone V is middle grey.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zone(u8);

impl Zone {
    /// The zone nearest to `lstar` (`45 <= L* < 55` is zone V).
    pub fn from_lstar(lstar: f64) -> Self {
        Self((lstar / 10.0).round().clamp(0.0, 10.0) as u8)
    }

    pub fn numeral(self) -> &'static str {
        const NUMERALS: [&str; 11] = ["0", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"];
        NUMERALS[usize::from(self.0)]
    }

    /// How the zone looks in a print.
    pub fn description(self) -> &'static str {
        const DESCRIPTIONS: [&str; 11] = [
            "black",
            "nearly black, no texture",
            "first hint of texture",
            "dark, with full texture",
            "open shadow",
            "middle grey",
            "light midtone",
            "light, with full texture",
            "near white, slight texture",
            "nearly white, no texture",
            "white",
        ];
        DESCRIPTIONS[usize::from(self.0)]
    }

    /// The zone's own neutral grey, as an sRGB-encoded level in `[0, 1]`.
    pub fn grey(self) -> f32 {
        let lstar = f64::from(self.0) * 10.0;
        let y = if lstar > 8.0 { ((lstar + 16.0) / 116.0).powi(3) } else { lstar * 27.0 / 24389.0 };
        let encoded = if y <= 0.003_130_8 { 12.92 * y } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 };
        encoded.clamp(0.0, 1.0) as f32
    }

    /// Whether black ink reads better than white on [`Self::grey`].
    pub fn dark_ink(self) -> bool {
        self.0 >= 5
    }
}

/// Numeric readout colour model shown in the sampler card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SampleFormat {
    #[default]
    Rgb,
    RgbPercent,
    Lab,
    Lch,
    Hsl,
}

impl SampleFormat {
    pub const ALL: [SampleFormat; 5] = [
        Self::Rgb,
        Self::RgbPercent,
        Self::Lab,
        Self::Lch,
        Self::Hsl,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Rgb => "rgb",
            Self::RgbPercent => "rgbPercent",
            Self::Lab => "lab",
            Self::Lch => "lch",
            Self::Hsl => "hsl",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|f| f.key() == key)
            .unwrap_or_default()
    }

    /// Compact label for the readout card header button.
    pub fn short_title(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::RgbPercent => "RGB %",
            Self::Lab => "Lab",
            Self::Lch => "LCh",
            Self::Hsl => "HSL",
        }
    }

    /// Descriptive label for menus.
    pub fn menu_title(self) -> &'static str {
        match self {
            Self::Rgb => "RGB (0–255)",
            Self::RgbPercent => "RGB (%)",
            Self::Lab => "CIE Lab",
            Self::Lch => "CIE LCh",
            Self::Hsl => "HSL",
        }
    }

    /// Cycles to the next format in `ALL`.
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&f| f == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// Square averaging patch dimensions in preview pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PatchSize {
    Px5,
    #[default]
    Px11,
    Px25,
}

impl PatchSize {
    pub const ALL: [PatchSize; 3] = [Self::Px5, Self::Px11, Self::Px25];

    pub fn side(self) -> u32 {
        match self {
            Self::Px5 => 5,
            Self::Px11 => 11,
            Self::Px25 => 25,
        }
    }

    pub fn key(self) -> u32 {
        self.side()
    }

    pub fn from_key(side: u32) -> Self {
        match side {
            5 => Self::Px5,
            25 => Self::Px25,
            _ => Self::Px11,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Px5 => "5 × 5",
            Self::Px11 => "11 × 11",
            Self::Px25 => "25 × 25",
        }
    }
}

/// One numbered sample pin anchored to the photograph in normalized `[0, 1]`
/// coordinates of the uncropped, unrotated, unflipped frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SamplePin {
    /// Display number `1..=4`.
    pub id: u8,
    /// Normalized `[x, y]` in `[0.0, 1.0]` of the whole photograph.
    pub pos: [f64; 2],
}

/// Up to `MAX_PINS` numbered sample pins, kept ordered by `id`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PinSet {
    pins: Vec<SamplePin>,
}

impl PinSet {
    pub fn pins(&self) -> &[SamplePin] {
        &self.pins
    }

    pub fn is_empty(&self) -> bool {
        self.pins.is_empty()
    }

    pub fn len(&self) -> usize {
        self.pins.len()
    }

    pub fn is_full(&self) -> bool {
        self.pins.len() >= MAX_PINS
    }

    /// Places a new pin at `pos` using the lowest unused id in `1..=MAX_PINS`.
    /// Returns `None` if `MAX_PINS` are already placed.
    pub fn add(&mut self, pos: [f64; 2]) -> Option<u8> {
        let id = (1..=MAX_PINS as u8).find(|id| !self.pins.iter().any(|p| p.id == *id))?;
        let pos = [pos[0].clamp(0.0, 1.0), pos[1].clamp(0.0, 1.0)];
        self.pins.push(SamplePin { id, pos });
        self.pins.sort_by_key(|p| p.id);
        Some(id)
    }

    /// Moves pin `id` to `pos`. Returns true if found.
    pub fn move_pin(&mut self, id: u8, pos: [f64; 2]) -> bool {
        let Some(pin) = self.pins.iter_mut().find(|p| p.id == id) else {
            return false;
        };
        pin.pos = [pos[0].clamp(0.0, 1.0), pos[1].clamp(0.0, 1.0)];
        true
    }

    /// Removes pin `id`. Returns true if removed.
    pub fn remove(&mut self, id: u8) -> bool {
        let before = self.pins.len();
        self.pins.retain(|p| p.id != id);
        self.pins.len() != before
    }

    pub fn clear(&mut self) {
        self.pins.clear();
    }
}

/// A sampled colour with both space-independent CIE values and active
/// Preview/Export-space RGB/HSL values, plus linear proxy primaries for
/// display-ICC swatch rendering.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampledColor {
    /// Averaged linear-light RGB in the preview proxy's primaries (`sRGB` if
    /// `!wide`, `ITU-R BT.2020` if `wide`). Pass to display colour management
    /// so UI swatches visually match the canvas.
    pub proxy_linear: [f32; 3],
    pub wide: bool,
    /// Encoded `[0, 1]` RGB in the active Preview/Export colour space.
    pub rgb_encoded: [f64; 3],
    /// CIE 1976 `L* a* b*` adapted to ICC PCS D50 via Bradford.
    pub lab: [f64; 3],
    /// CIE `L* C* h°` (chroma and hue angle in `0..360`).
    pub lch: [f64; 3],
    /// HSL (`H` in `0..360`, `S` in `0..=100`, `L` in `0..=100`) of `rgb_encoded`.
    pub hsl: [f64; 3],
}

impl SampledColor {
    /// 8-bit integer RGB (`0..=255`) in the active Preview/Export colour space.
    pub fn rgb8(&self) -> [u8; 3] {
        self.rgb_encoded
            .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// Percentage RGB (`0.0..=100.0`) in the active Preview/Export colour space.
    pub fn rgb_percent(&self) -> [f64; 3] {
        self.rgb_encoded.map(|v| v.clamp(0.0, 1.0) * 100.0)
    }

    /// The print zone of this colour's `L*`.
    pub fn zone(&self) -> Zone {
        Zone::from_lstar(self.lab[0])
    }

    /// Evaluates this colour's space-independent CIE LCh hue against the
    /// human skin-tone band (`45°–65°`).
    pub fn skin_tone(&self) -> SkinToneReading {
        let chroma = self.lch[1];
        let hue_deg = self.lch[2];
        let mut delta_deg = (hue_deg - SKIN_HUE_CENTER_DEG).rem_euclid(360.0);
        if delta_deg > 180.0 {
            delta_deg -= 360.0;
        }
        if chroma < SKIN_MIN_CHROMA {
            return SkinToneReading {
                zone: SkinToneZone::Neutral,
                hue_deg,
                chroma,
                delta_deg,
                bar_pos: None,
                clamped: false,
            };
        }
        if delta_deg.abs() > SKIN_ACTIVE_MAX_DEG {
            return SkinToneReading {
                zone: SkinToneZone::OutOfRange,
                hue_deg,
                chroma,
                delta_deg,
                bar_pos: None,
                clamped: false,
            };
        }
        let zone = if delta_deg < -SKIN_HUE_HALF_WIDTH_DEG {
            SkinToneZone::TooRedMagenta
        } else if delta_deg > SKIN_HUE_HALF_WIDTH_DEG {
            SkinToneZone::TooYellowGreen
        } else {
            SkinToneZone::InBand
        };
        let raw_pos = 0.5 + delta_deg / (2.0 * SKIN_BAR_HALF_SPAN_DEG);
        let clamped = !(0.0..=1.0).contains(&raw_pos);
        SkinToneReading {
            zone,
            hue_deg,
            chroma,
            delta_deg,
            bar_pos: Some(raw_pos.clamp(0.0, 1.0) as f32),
            clamped,
        }
    }

    /// Formatted `(channel_label, value_text)` triples for tabular display.
    pub fn channels(&self, format: SampleFormat) -> [(&'static str, String); 3] {
        match format {
            SampleFormat::Rgb => {
                let [r, g, b] = self.rgb8();
                [("R", format!("{r}")), ("G", format!("{g}")), ("B", format!("{b}"))]
            }
            SampleFormat::RgbPercent => {
                let [r, g, b] = self.rgb_percent();
                [
                    ("R", format_unsigned_1(r)),
                    ("G", format_unsigned_1(g)),
                    ("B", format_unsigned_1(b)),
                ]
            }
            SampleFormat::Lab => {
                let [l, a, b] = self.lab;
                [
                    ("L", format_unsigned_1(l)),
                    ("a", format_signed_1(a)),
                    ("b", format_signed_1(b)),
                ]
            }
            SampleFormat::Lch => {
                let [l, c, h] = self.lch;
                [
                    ("L", format_unsigned_1(l)),
                    ("C", format_unsigned_1(c)),
                    ("h", format!("{}°", h.round() as i32 % 360)),
                ]
            }
            SampleFormat::Hsl => {
                let [h, s, l] = self.hsl;
                [
                    ("H", format!("{}°", h.round() as i32 % 360)),
                    ("S", format!("{}%", s.round() as i32)),
                    ("L", format!("{}%", l.round() as i32)),
                ]
            }
        }
    }
}

fn format_unsigned_1(v: f64) -> String {
    let v = if v.abs() < 0.05 { 0.0 } else { v };
    format!("{v:.1}")
}

fn format_signed_1(v: f64) -> String {
    if v.abs() < 0.05 {
        "0.0".to_string()
    } else if v > 0.0 {
        format!("+{v:.1}")
    } else {
        format!("{v:.1}")
    }
}

/// Samples an averaged `patch` centred on `photo_pos` (normalized `[0, 1]` in
/// the uncropped, unrotated photograph) from `picture`.
///
/// Returns `None` if `picture` has no readable pixels or `photo_pos` falls
/// outside the active crop.
pub fn sample_picture(
    picture: &Picture,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: &VignetteParams,
    output_space: &str,
    photo_pos: [f64; 2],
    patch: PatchSize,
) -> Option<SampledColor> {
    picture
        .with_sampling_pixels(|rgba, w, h| {
            sample_rgba(rgba, w, h, picture.wide, orientation, crop, vignette, output_space, photo_pos, patch)
        })
        .flatten()
}

/// Pure RGBA buffer sampler: decodes sRGB-transfer pixels to linear light,
/// applies the post-crop linear-light vignette, averages the `N × N` patch in
/// linear light, and converts into `output_space` + CIE Lab/LCh.
#[allow(clippy::too_many_arguments)]
pub fn sample_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    wide: bool,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: &VignetteParams,
    output_space: &str,
    photo_pos: [f64; 2],
    patch: PatchSize,
) -> Option<SampledColor> {
    if width == 0 || height == 0 || rgba.len() < width as usize * height as usize * 4 {
        return None;
    }
    let odd = orientation.turns.rem_euclid(2) == 1;
    let turned = if odd {
        Size::new(height as f64, width as f64)
    } else {
        Size::new(width as f64, height as f64)
    };
    let [u, v] = crop::shown_point(orientation, crop, turned, Point { x: photo_pos[0], y: photo_pos[1] });
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }

    let px_rect = crop.pixels(Size::new(width as f64, height as f64));
    let cw = (px_rect.width.round() as u32).clamp(1, width);
    let ch = (px_rect.height.round() as u32).clamp(1, height);
    let (ow, oh) = if odd { (ch, cw) } else { (cw, ch) };
    let vig = PreparedVignette::new(vignette, ow, oh);

    let cx_px = ((u * ow as f64).floor() as i32).clamp(0, ow as i32 - 1);
    let cy_px = ((v * oh as f64).floor() as i32).clamp(0, oh as i32 - 1);
    let half = (patch.side() as i32) / 2;

    let srgb_lut = srgb_decode_lut();
    let straightened = crop.angle.abs() > 1e-6;
    let (cx0, cy0, cw_box, ch_box) = axis_crop_box(width, height, crop);
    let turns = orientation.turns.rem_euclid(4);

    let mut sum = [0.0f64; 3];
    let mut count = 0u64;

    for dy in -half..=half {
        let oy = cy_px + dy;
        if oy < 0 || oy >= oh as i32 {
            continue;
        }
        let sv = (oy as f64 + 0.5) / oh as f64;
        for dx in -half..=half {
            let ox = cx_px + dx;
            if ox < 0 || ox >= ow as i32 {
                continue;
            }
            let su = (ox as f64 + 0.5) / ow as f64;
            let (sx, sy) = if straightened {
                let Some(pt) = crop::unshown_point(orientation, crop, turned, [su, sv]) else {
                    continue;
                };
                let sx = ((pt.x * width as f64).floor() as i64).clamp(0, width as i64 - 1) as u32;
                let sy = ((pt.y * height as f64).floor() as i64).clamp(0, height as i64 - 1) as u32;
                (sx, sy)
            } else {
                oriented_to_source(ox as u32, oy as u32, cx0, cy0, cw_box, ch_box, turns, orientation.flip)
            };

            let p = (sy as usize * width as usize + sx as usize) * 4;
            let mut lin = [
                srgb_lut[rgba[p] as usize],
                srgb_lut[rgba[p + 1] as usize],
                srgb_lut[rgba[p + 2] as usize],
            ];
            if let Some(ref vig) = vig {
                lin = vig.apply_linear_rgb(lin, su as f32, sv as f32);
            }
            sum[0] += lin[0] as f64;
            sum[1] += lin[1] as f64;
            sum[2] += lin[2] as f64;
            count += 1;
        }
    }

    if count == 0 {
        return None;
    }
    let inv = 1.0 / count as f64;
    let proxy_linear = [sum[0] * inv, sum[1] * inv, sum[2] * inv];
    Some(color_from_proxy_linear(proxy_linear, wide, output_space))
}

/// Extracts an exact integer-pixel `patch_side × patch_side` RGBA8 crop of the
/// displayed photograph around `photo_pos` (honoring crop, straighten,
/// rotation, flip, and post-crop vignette) for the rendered-grain loupe.
/// Uses nearest-neighbor integer indexing when unstraightened so no resampling
/// blur softens the grain.
pub fn sample_loupe_patch(
    picture: &Picture,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: &VignetteParams,
    photo_pos: [f64; 2],
    patch_side: u32,
) -> Option<spektrafilm_math::grain_loupe::LoupePatch> {
    picture
        .with_sampling_pixels(|rgba, w, h| {
            sample_rgba_loupe_patch(rgba, w, h, orientation, crop, vignette, photo_pos, patch_side)
        })
        .flatten()
}

/// Pure RGBA helper backing [`sample_loupe_patch`].
#[allow(clippy::too_many_arguments)]
pub fn sample_rgba_loupe_patch(
    rgba: &[u8],
    width: u32,
    height: u32,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: &VignetteParams,
    photo_pos: [f64; 2],
    patch_side: u32,
) -> Option<spektrafilm_math::grain_loupe::LoupePatch> {
    let side = patch_side.clamp(8, 256);
    if width == 0 || height == 0 || rgba.len() < width as usize * height as usize * 4 {
        return None;
    }
    let odd = orientation.turns.rem_euclid(2) == 1;
    let turned = if odd {
        Size::new(height as f64, width as f64)
    } else {
        Size::new(width as f64, height as f64)
    };
    let [u, v] = crop::shown_point(orientation, crop, turned, Point { x: photo_pos[0], y: photo_pos[1] });
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }

    let px_rect = crop.pixels(Size::new(width as f64, height as f64));
    let cw = (px_rect.width.round() as u32).clamp(1, width);
    let ch = (px_rect.height.round() as u32).clamp(1, height);
    let (ow, oh) = if odd { (ch, cw) } else { (cw, ch) };
    let vig = PreparedVignette::new(vignette, ow, oh);
    let srgb_lut = srgb_decode_lut();

    let cx_px = ((u * ow as f64).floor() as i32).clamp(0, ow as i32 - 1);
    let cy_px = ((v * oh as f64).floor() as i32).clamp(0, oh as i32 - 1);
    let half = (side / 2) as i32;
    let x0 = if side >= ow { 0 } else { (cx_px - half).clamp(0, (ow - side) as i32) };
    let y0 = if side >= oh { 0 } else { (cy_px - half).clamp(0, (oh - side) as i32) };

    let straightened = crop.angle.abs() > 1e-6;
    let (cx0, cy0, cw_box, ch_box) = axis_crop_box(width, height, crop);
    let turns = orientation.turns.rem_euclid(4);

    let mut out = vec![255u8; (side * side * 4) as usize];
    for py in 0..side {
        let oy = (y0 + py as i32).clamp(0, oh as i32 - 1) as u32;
        let sv = (oy as f64 + 0.5) / oh as f64;
        for px in 0..side {
            let ox = (x0 + px as i32).clamp(0, ow as i32 - 1) as u32;
            let su = (ox as f64 + 0.5) / ow as f64;
            let (sx, sy) = if straightened {
                match crop::unshown_point(orientation, crop, turned, [su, sv]) {
                    Some(pt) => (
                        ((pt.x * width as f64).floor() as i64).clamp(0, width as i64 - 1) as u32,
                        ((pt.y * height as f64).floor() as i64).clamp(0, height as i64 - 1) as u32,
                    ),
                    None => continue,
                }
            } else {
                oriented_to_source(ox, oy, cx0, cy0, cw_box, ch_box, turns, orientation.flip)
            };

            let si = (sy as usize * width as usize + sx as usize) * 4;
            let di = ((py * side + px) * 4) as usize;
            if let Some(ref vig) = vig {
                let lin = [
                    srgb_lut[rgba[si] as usize],
                    srgb_lut[rgba[si + 1] as usize],
                    srgb_lut[rgba[si + 2] as usize],
                ];
                let vlin = vig.apply_linear_rgb(lin, su as f32, sv as f32);
                out[di] = (SRGB.cctf.encode(vlin[0].clamp(0.0, 1.0) as f64) * 255.0 + 0.5) as u8;
                out[di + 1] = (SRGB.cctf.encode(vlin[1].clamp(0.0, 1.0) as f64) * 255.0 + 0.5) as u8;
                out[di + 2] = (SRGB.cctf.encode(vlin[2].clamp(0.0, 1.0) as f64) * 255.0 + 0.5) as u8;
            } else {
                out[di] = rgba[si];
                out[di + 1] = rgba[si + 1];
                out[di + 2] = rgba[si + 2];
            }
            out[di + 3] = 255;
        }
    }

    Some(spektrafilm_math::grain_loupe::LoupePatch {
        width: side,
        height: side,
        rgba: out,
    })
}

/// Converts a linear-light proxy triple (`sRGB` primaries if `!wide`,
/// `ITU-R BT.2020` primaries if `wide`) into all readout colour spaces.
pub fn color_from_proxy_linear(proxy_linear: [f64; 3], wide: bool, output_space: &str) -> SampledColor {
    let proxy_cs = if wide { bt2020() } else { &SRGB };
    let output_cs = RgbColourspace::output(output_space);

    let out_linear = if proxy_cs.name == output_cs.name {
        proxy_linear
    } else {
        let m = colorspace::icc_rgb_to_rgb(proxy_cs, output_cs);
        colorspace::mat3_vec_f64(&m, proxy_linear)
    };
    let rgb_encoded = out_linear.map(|v| output_cs.cctf.encode(v.clamp(0.0, 1.0)).clamp(0.0, 1.0));

    // CIE XYZ (D65) -> Bradford D50 -> CIE 1976 Lab -> LCh.
    let xyz_d65 = colorspace::mat3_vec_f64(&proxy_cs.rgb_to_xyz, proxy_linear);
    let adapt = colorspace::bradford_matrix(proxy_cs.whitepoint_xyz, colorspace::PCS_D50);
    let xyz_d50 = colorspace::mat3_vec_f64(&adapt, xyz_d65);
    let lab = xyz_d50_to_lab(xyz_d50);
    let lch = lab_to_lch(lab);
    let hsl = rgb_to_hsl(rgb_encoded);

    SampledColor {
        proxy_linear: [proxy_linear[0] as f32, proxy_linear[1] as f32, proxy_linear[2] as f32],
        wide,
        rgb_encoded,
        lab,
        lch,
        hsl,
    }
}

fn bt2020() -> &'static RgbColourspace {
    RgbColourspace::find("ITU-R BT.2020").expect("ITU-R BT.2020 colourspace")
}

fn srgb_decode_lut() -> [f32; 256] {
    std::array::from_fn(|i| {
        let v = i as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn axis_crop_box(src_w: u32, src_h: u32, crop: &CropSettings) -> (u32, u32, u32, u32) {
    if !crop.cropped() || crop.angle != 0.0 {
        return (0, 0, src_w, src_h);
    }
    let r = crop.pixels(Size::new(src_w as f64, src_h as f64));
    let x0 = (r.x.round() as i64).clamp(0, (src_w - 1) as i64) as u32;
    let y0 = (r.y.round() as i64).clamp(0, (src_h - 1) as i64) as u32;
    let cw = (r.width.round() as u32).clamp(1, src_w - x0);
    let ch = (r.height.round() as u32).clamp(1, src_h - y0);
    (x0, y0, cw, ch)
}

#[inline]
fn oriented_to_source(
    ox: u32,
    oy: u32,
    cx0: u32,
    cy0: u32,
    cw: u32,
    ch: u32,
    turns: i32,
    flip: bool,
) -> (u32, u32) {
    let (fx, fy) = match turns {
        0 => (ox, oy),
        1 => (oy, ch - 1 - ox),
        2 => (cw - 1 - ox, ch - 1 - oy),
        _ => (cw - 1 - oy, ox),
    };
    let ux = if flip { cw - 1 - fx } else { fx };
    (cx0 + ux, cy0 + fy)
}

/// CIE 1976 `L* a* b*` relative to ICC `PCS_D50`.
fn xyz_d50_to_lab(xyz: [f64; 3]) -> [f64; 3] {
    const EPSILON: f64 = 216.0 / 24389.0; // (6/29)^3
    const KAPPA: f64 = 24389.0 / 27.0; // (29/3)^3
    let f = |t: f64| {
        let t = t.max(0.0);
        if t > EPSILON {
            t.cbrt()
        } else {
            (KAPPA * t + 16.0) / 116.0
        }
    };
    let fx = f(xyz[0] / colorspace::PCS_D50[0]);
    let fy = f(xyz[1] / colorspace::PCS_D50[1]);
    let fz = f(xyz[2] / colorspace::PCS_D50[2]);
    let l = (116.0 * fy - 16.0).clamp(0.0, 100.0);
    let a = 500.0 * (fx - fy);
    let b = 200.0 * (fy - fz);
    [l, a, b]
}

fn lab_to_lch(lab: [f64; 3]) -> [f64; 3] {
    let c = lab[1].hypot(lab[2]);
    let h = if c < 1e-4 {
        0.0
    } else {
        lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0)
    };
    [lab[0], c, h]
}

fn rgb_to_hsl(rgb: [f64; 3]) -> [f64; 3] {
    let [r, g, b] = rgb.map(|v| v.clamp(0.0, 1.0));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let l = (max + min) * 0.5;
    if delta < 1e-7 {
        return [0.0, 0.0, l * 100.0];
    }
    let s = delta / (1.0 - (2.0 * l - 1.0).abs());
    let h = if (max - r).abs() < 1e-12 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-12 {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    [h.rem_euclid(360.0), (s * 100.0).clamp(0.0, 100.0), (l * 100.0).clamp(0.0, 100.0)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crop::Rect;

    fn solid_rgba(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::with_capacity(w as usize * h as usize * 4);
        for _ in 0..(w * h) {
            out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        out
    }

    #[test]
    fn pin_set_enforces_limit_and_reuses_lowest_id() {
        let mut set = PinSet::default();
        assert_eq!(set.add([0.1, 0.2]), Some(1));
        assert_eq!(set.add([0.3, 0.4]), Some(2));
        assert_eq!(set.add([0.5, 0.6]), Some(3));
        assert_eq!(set.add([0.7, 0.8]), Some(4));
        assert_eq!(set.add([0.9, 0.9]), None);
        assert!(set.is_full());

        assert!(set.remove(2));
        assert!(!set.remove(2));
        assert_eq!(set.add([0.25, 0.35]), Some(2));
        let ids: Vec<u8> = set.pins().iter().map(|p| p.id).collect();
        assert_eq!(ids, vec![1, 2, 3, 4]);

        assert!(set.move_pin(3, [1.5, -0.2]));
        assert_eq!(set.pins()[2].pos, [1.0, 0.0]);
        set.clear();
        assert!(set.is_empty());
    }

    #[test]
    fn zones_are_even_steps_of_lstar() {
        let numeral = |l: f64| Zone::from_lstar(l).numeral();
        assert_eq!(
            [-0.1, 4.9, 5.0, 25.0, 34.9, 45.0, 54.9, 94.9, 95.0, 100.4].map(numeral),
            ["0", "0", "I", "III", "III", "V", "V", "IX", "X", "X"]
        );
        let zone = |v: f64| color_from_proxy_linear([v; 3], false, "sRGB").zone().numeral();
        assert_eq!([0.0, 0.18, 1.0].map(zone), ["0", "V", "X"]);
        // Each zone's grey reads back as that zone.
        for n in 0..=10u8 {
            let grey = f64::from(Zone(n).grey());
            let linear = if grey <= 0.04045 { grey / 12.92 } else { ((grey + 0.055) / 1.055).powf(2.4) };
            let back = color_from_proxy_linear([linear; 3], false, "sRGB");
            assert!((back.lab[0] - f64::from(n) * 10.0).abs() < 0.05, "zone {n}: {}", back.lab[0]);
        }
    }

    #[test]
    fn white_black_and_midgrey_produce_exact_readouts() {
        let white = color_from_proxy_linear([1.0, 1.0, 1.0], false, "sRGB");
        assert_eq!(white.rgb8(), [255, 255, 255]);
        assert!((white.lab[0] - 100.0).abs() < 1e-3);
        assert!(white.lab[1].abs() < 0.05 && white.lab[2].abs() < 0.05);
        assert!((white.hsl[2] - 100.0).abs() < 1e-3 && white.hsl[1].abs() < 1e-3);

        let black = color_from_proxy_linear([0.0, 0.0, 0.0], false, "sRGB");
        assert_eq!(black.rgb8(), [0, 0, 0]);
        assert!(black.lab[0].abs() < 1e-6);

        // sRGB 128, 128, 128 -> neutral grey, L* ≈ 53.59.
        let rgba = solid_rgba(16, 16, [128, 128, 128]);
        let grey = sample_rgba(
            &rgba,
            16,
            16,
            false,
            Orientation::default(),
            &CropSettings::default(),
            &VignetteParams::default(),
            "sRGB",
            [0.5, 0.5],
            PatchSize::Px11,
        )
        .unwrap();
        assert_eq!(grey.rgb8(), [128, 128, 128]);
        assert!((grey.lab[0] - 53.59).abs() < 0.1, "L* = {}", grey.lab[0]);
        assert!(grey.lab[1].abs() < 0.05 && grey.lab[2].abs() < 0.05);
    }

    #[test]
    fn patch_averages_in_linear_light_not_gamma_space() {
        // Checkerboard of pure black (0) and pure white (255):
        // Gamma-space mean would be 127.5; linear-light mean is 0.5 -> sRGB 188!
        let (w, h) = (32u32, 32u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let p = (y as usize * w as usize + x as usize) * 4;
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                rgba[p..p + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        // Use 25x25 patch: 625 pixels -> 313 white + 312 black (or vice versa), linear ≈ 0.500 -> sRGB 188.
        let s = sample_rgba(
            &rgba,
            w,
            h,
            false,
            Orientation::default(),
            &CropSettings::default(),
            &VignetteParams::default(),
            "sRGB",
            [0.5, 0.5],
            PatchSize::Px25,
        )
        .unwrap();
        assert!((s.rgb8()[0] as i32 - 188).abs() <= 1, "got {:?}", s.rgb8());
    }

    #[test]
    fn wide_bt2020_proxy_converts_to_display_p3_and_matches_lab_across_spaces() {
        // Take a known linear Display P3 skin-tone colour, encode into BT.2020 (sRGB transfer) proxy,
        // and verify sampling with output_space = "Display P3" recovers the Display P3 RGB values
        // and gives identical CIE Lab as an sRGB proxy of the same colour.
        let p3 = RgbColourspace::output("Display P3");
        let rec2020 = bt2020();
        let target_p3_encoded = [0.82, 0.64, 0.54];
        let target_p3_linear = target_p3_encoded.map(|v| p3.cctf.decode(v));
        let p3_to_2020 = colorspace::icc_rgb_to_rgb(p3, rec2020);
        let lin_2020 = colorspace::mat3_vec_f64(&p3_to_2020, target_p3_linear);
        let enc_2020 = lin_2020.map(|v| (SRGB.cctf.encode(v).clamp(0.0, 1.0) * 255.0).round() as u8);

        let rgba = solid_rgba(16, 16, enc_2020);
        let sampled_p3 = sample_rgba(
            &rgba,
            16,
            16,
            true,
            Orientation::default(),
            &CropSettings::default(),
            &VignetteParams::default(),
            "Display P3",
            [0.5, 0.5],
            PatchSize::Px5,
        )
        .unwrap();

        for c in 0..3 {
            let expected_u8 = (target_p3_encoded[c] * 255.0).round() as i32;
            assert!(
                (sampled_p3.rgb8()[c] as i32 - expected_u8).abs() <= 1,
                "channel {c}: got {}, expected {expected_u8}",
                sampled_p3.rgb8()[c]
            );
        }

        // Same colour in sRGB proxy should yield the same CIE Lab (within 8-bit quantization).
        let p3_to_srgb = colorspace::icc_rgb_to_rgb(p3, &SRGB);
        let lin_srgb = colorspace::mat3_vec_f64(&p3_to_srgb, target_p3_linear);
        let enc_srgb = lin_srgb.map(|v| (SRGB.cctf.encode(v).clamp(0.0, 1.0) * 255.0).round() as u8);
        let rgba_srgb = solid_rgba(16, 16, enc_srgb);
        let sampled_srgb = sample_rgba(
            &rgba_srgb,
            16,
            16,
            false,
            Orientation::default(),
            &CropSettings::default(),
            &VignetteParams::default(),
            "sRGB",
            [0.5, 0.5],
            PatchSize::Px5,
        )
        .unwrap();

        for c in 0..3 {
            assert!(
                (sampled_p3.lab[c] - sampled_srgb.lab[c]).abs() < 0.8,
                "Lab[{c}] mismatch: p3={} vs srgb={}",
                sampled_p3.lab[c],
                sampled_srgb.lab[c]
            );
        }
    }

    #[test]
    fn coordinates_stick_across_crop_rotation_flip_and_straighten() {
        // 40×40 image split into four distinct coloured quadrants:
        // TL: red, TR: green, BL: blue, BR: yellow.
        let (w, h) = (40u32, 40u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let p = (y as usize * w as usize + x as usize) * 4;
                let rgb: [u8; 3] = match (x < 20, y < 20) {
                    (true, true) => [220, 20, 20],
                    (false, true) => [20, 220, 20],
                    (true, false) => [20, 20, 220],
                    (false, false) => [220, 220, 20],
                };
                rgba[p..p + 3].copy_from_slice(&rgb);
                rgba[p + 3] = 255;
            }
        }
        // Pin in top-left (red) quadrant at [0.25, 0.25].
        let pin = [0.25, 0.25];
        for flip in [false, true] {
            for turns in 0..4 {
                let orient = Orientation::new(turns, flip);
                let s = sample_rgba(
                    &rgba,
                    w,
                    h,
                    false,
                    orient,
                    &CropSettings::default(),
                    &VignetteParams::default(),
                    "sRGB",
                    pin,
                    PatchSize::Px5,
                )
                .unwrap();
                assert_eq!(s.rgb8(), [220, 20, 20], "turns={turns} flip={flip}");
            }
        }
        // Cropped to left half: pin [0.25, 0.25] is still inside (red); pin [0.75, 0.25] is outside (None).
        let left_crop = CropSettings { rect: Rect::new(0.0, 0.0, 0.5, 1.0), ..Default::default() };
        assert_eq!(
            sample_rgba(&rgba, w, h, false, Orientation::default(), &left_crop, &VignetteParams::default(), "sRGB", [0.25, 0.25], PatchSize::Px5)
                .unwrap()
                .rgb8(),
            [220, 20, 20]
        );
        assert!(
            sample_rgba(&rgba, w, h, false, Orientation::default(), &left_crop, &VignetteParams::default(), "sRGB", [0.75, 0.25], PatchSize::Px5)
                .is_none()
        );
        // Straightened by 15 degrees: pin at [0.25, 0.25] stays in the red quadrant.
        let straight = CropSettings { angle: 15.0, ..Default::default() };
        let s = sample_rgba(&rgba, w, h, false, Orientation::default(), &straight, &VignetteParams::default(), "sRGB", [0.25, 0.25], PatchSize::Px5).unwrap();
        assert_eq!(s.rgb8(), [220, 20, 20]);
    }

    #[test]
    fn post_crop_vignette_affects_corner_samples() {
        let rgba = solid_rgba(64, 64, [200, 200, 200]);
        let vig = VignetteParams { amount: -80.0, midpoint: 30.0, roundness: 0.0, feather: 50.0 };
        let center = sample_rgba(&rgba, 64, 64, false, Orientation::default(), &CropSettings::default(), &vig, "sRGB", [0.5, 0.5], PatchSize::Px5).unwrap();
        let corner = sample_rgba(&rgba, 64, 64, false, Orientation::default(), &CropSettings::default(), &vig, "sRGB", [0.05, 0.05], PatchSize::Px5).unwrap();
        assert_eq!(center.rgb8(), [200, 200, 200]);
        assert!(corner.rgb8()[0] < 160, "expected darkened corner, got {:?}", corner.rgb8());
    }

    #[test]
    fn formatting_avoids_negative_zero_and_shows_signs_for_lab() {
        let neutral = color_from_proxy_linear([0.2, 0.2, 0.2], false, "sRGB");
        let lab = neutral.channels(SampleFormat::Lab);
        assert_eq!(lab[1], ("a", "0.0".to_string()));
        assert_eq!(lab[2], ("b", "0.0".to_string()));

        // Warm skin tone: positive a* and positive b*.
        let skin = color_from_proxy_linear([0.65, 0.36, 0.24], false, "sRGB");
        let lab = skin.channels(SampleFormat::Lab);
        assert!(lab[1].1.starts_with('+'), "expected +a*, got {}", lab[1].1);
        assert!(lab[2].1.starts_with('+'), "expected +b*, got {}", lab[2].1);
        let lch = skin.channels(SampleFormat::Lch);
        assert!(lch[2].1.ends_with('°'));
        let hsl = skin.channels(SampleFormat::Hsl);
        assert!(hsl[0].1.ends_with('°') && hsl[1].1.ends_with('%') && hsl[2].1.ends_with('%'));
    }

    fn srgb8(r: u8, g: u8, b: u8) -> SampledColor {
        let lin = [r, g, b].map(|v| SRGB.cctf.decode(v as f64 / 255.0));
        color_from_proxy_linear(lin, false, "sRGB")
    }

    #[test]
    fn skin_tone_band_matches_human_complexions_and_flags_casts() {
        // Real human complexions (ColorChecker light & dark skin, deep brown, golden tan)
        // all fall cleanly inside the 45°–65° CIE LCh skin-tone band.
        for [r, g, b] in [
            [194, 150, 130], // ColorChecker Light Skin
            [115, 82, 68],   // ColorChecker Dark Skin
            [90, 56, 40],    // Deep brown skin
            [214, 169, 132], // Warm golden / olive skin
            [165, 118, 86],  // Medium warm skin
        ] {
            let reading = srgb8(r, g, b).skin_tone();
            assert_eq!(
                reading.zone,
                SkinToneZone::InBand,
                "RGB({r},{g},{b}) -> h={:.1}°, C*={:.1}",
                reading.hue_deg,
                reading.chroma
            );
            let pos = reading.bar_pos.expect("in-band should have bar position");
            assert!(
                (SKIN_BAND_BAR_RANGE.0..=SKIN_BAND_BAR_RANGE.1).contains(&pos),
                "bar_pos {pos} outside band {:?}",
                SKIN_BAND_BAR_RANGE
            );
            assert!(!reading.clamped);
            assert!(reading.tooltip().contains("on skin band"));
        }

        // Red / magenta cast skin -> left of band.
        let rosy_cast = srgb8(205, 138, 138).skin_tone();
        assert_eq!(rosy_cast.zone, SkinToneZone::TooRedMagenta);
        assert!(rosy_cast.delta_deg < -SKIN_HUE_HALF_WIDTH_DEG);
        assert!(rosy_cast.bar_pos.unwrap() < SKIN_BAND_BAR_RANGE.0);
        assert!(!rosy_cast.clamped);
        assert!(rosy_cast.tooltip().contains("red / magenta"));

        // Heavy magenta cast wrapping past 0° (h° ≈ 350°) -> clamped to left edge.
        let magenta_cast = srgb8(210, 120, 165).skin_tone();
        assert_eq!(magenta_cast.zone, SkinToneZone::TooRedMagenta);
        assert!(magenta_cast.delta_deg < -SKIN_BAR_HALF_SPAN_DEG);
        assert_eq!(magenta_cast.bar_pos, Some(0.0));
        assert!(magenta_cast.clamped);

        // Yellow / green cast skin -> right of band.
        let sallow_cast = srgb8(185, 160, 120).skin_tone();
        assert_eq!(sallow_cast.zone, SkinToneZone::TooYellowGreen);
        assert!(sallow_cast.delta_deg > SKIN_HUE_HALF_WIDTH_DEG);
        assert!(sallow_cast.bar_pos.unwrap() > SKIN_BAND_BAR_RANGE.1);
        assert!(!sallow_cast.clamped);
        assert!(sallow_cast.tooltip().contains("yellow / green"));

        // Strong green cast -> clamped to right edge.
        let green_cast = srgb8(110, 180, 105).skin_tone();
        assert_eq!(green_cast.zone, SkinToneZone::TooYellowGreen);
        assert_eq!(green_cast.bar_pos, Some(1.0));
        assert!(green_cast.clamped);

        // Neutral grey / white / black -> Neutral, no needle.
        for [r, g, b] in [[0, 0, 0], [128, 128, 128], [255, 255, 255]] {
            let neutral = srgb8(r, g, b).skin_tone();
            assert_eq!(neutral.zone, SkinToneZone::Neutral);
            assert_eq!(neutral.bar_pos, None);
        }

        // Blue sky / cyan -> OutOfRange, no needle.
        for [r, g, b] in [[70, 130, 210], [40, 190, 200]] {
            let cool = srgb8(r, g, b).skin_tone();
            assert_eq!(cool.zone, SkinToneZone::OutOfRange);
            assert_eq!(cool.bar_pos, None);
        }
    }

    #[test]
    fn sample_rgba_loupe_patch_extracts_exact_pixels_and_respects_rotation_flip() {
        let (w, h) = (16u32, 16u32);
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                rgba[i] = (x * 16) as u8;
                rgba[i + 1] = (y * 16) as u8;
                rgba[i + 2] = 77;
                rgba[i + 3] = 255;
            }
        }
        let crop = CropSettings::default();
        let vig = VignetteParams::default();

        // Identity orientation: exact source pixel preserved.
        let p = sample_rgba_loupe_patch(&rgba, w, h, Orientation { turns: 0, flip: false }, &crop, &vig, [0.5, 0.5], 8).unwrap();
        assert_eq!(p.width, 8);
        assert_eq!(p.height, 8);
        // x0 = 8 - 4 = 4, y0 = 8 - 4 = 4 -> top-left is source (4, 4).
        assert_eq!(p.rgba[0], 4 * 16);
        assert_eq!(p.rgba[1], 4 * 16);
        assert_eq!(p.rgba[2], 77);

        // 90° CW rotation: top-right of unrotated image moves to bottom-right / bottom-left accordingly.
        let p90 = sample_rgba_loupe_patch(&rgba, w, h, Orientation { turns: 1, flip: false }, &crop, &vig, [0.5, 0.5], 8).unwrap();
        // For (ox=4, oy=4) under turns=1 -> oriented_to_source(4, 4, 0, 0, 16, 16, 1, false) = (4, 11).
        assert_eq!(p90.rgba[0], 4 * 16);
        assert_eq!(p90.rgba[1], 11 * 16);

        // Horizontal flip reverses X.
        let pflip = sample_rgba_loupe_patch(&rgba, w, h, Orientation { turns: 0, flip: true }, &crop, &vig, [0.5, 0.5], 8).unwrap();
        assert_eq!(pflip.rgba[0], 11 * 16);
        assert_eq!(pflip.rgba[1], 4 * 16);
    }
}
