//! Printing a scan of a real negative: Negs' own steps around upstream's
//! convert-film route ([`crate::convert`]).
//!
//! - [`detect_base`]: upstream's "Detect base" (sample the clear film, fit
//!   the base tuning and the exposure), with a verdict on whether clear film
//!   was really found, or the clear film picked from a point on the rebate.
//! - [`auto_print`]: a frame's print, as a minilab's auto printer makes it:
//!   the enlarger's magenta and yellow and the print exposure, from the
//!   frame metered in zones on the film's neutral axis ([`meter`]). Written
//!   to the visible enlarger settings, never applied hidden. What every
//!   negative is printed with when it's read, and again on a new film,
//!   base or paper.
//! - [`FrameReading`]: the frame read back to film density, which the cast
//!   fit, Auto and the meter share.
//! - [`meter_print_exposure`]: the print exposure alone, metered the same
//!   way, for a roll that shares its filtration (the darkroom way).
//! - [`neutral_print`]: the magenta and yellow that print one point of the
//!   frame neutral, keeping the exposure (a grey picker).
//!
//! The image-independent balance, for the film, base and paper alone, is
//! [`crate::print_balance`], unchanged.

use std::path::Path;

use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f64, to_f64};

use crate::convert::{base_verdict, fit_base_params, levenberg_marquardt_with_step, sample_point_rgb, BaseVerdict};
use crate::params::{ConvertCastChannel, ConvertCastFit, FilmBaseParams, RuntimeParams};
use crate::pipeline::Pipeline;
use crate::print_balance::MIDGRAY;
use crate::profile::Profile;
use crate::tone_curve::STOPS;

/// The square a click samples, as a fraction of the frame's long edge.
pub const POINT_SIZE: f64 = 0.015;
/// Without the picture's bounds, the frame's outer tenth on each side
/// isn't metered: the film holder, the rebate and light leaks live there.
pub const AUTO_MARGIN: f64 = 0.1;
/// Film this thin is clear film (the rebate), not picture.
const CLEAR_DENSITY: f64 = 0.06;

/// The longest side [`analysis_frame`] keeps: enough for a thin rebate.
pub const ANALYSIS_SIDE: u32 = 1024;

/// The whole photograph, reduced for detecting the base and the auto print.
pub fn analysis_frame(image: &ImageBuf) -> ImageBuf {
    analysis_frame_with_matrix(image, None)
}

/// [`analysis_frame`], optionally applying a 3×3 white-balance matrix per pixel
/// on the fly without allocating a full-resolution copy.
pub fn analysis_frame_with_matrix(image: &ImageBuf, matrix: Option<[[f64; 3]; 3]>) -> ImageBuf {
    let long = image.width.max(image.height);
    if long <= ANALYSIS_SIDE {
        return match matrix {
            Some(m) => spektrafilm_io::applied_wb_image(image, &m),
            None => image.clone(),
        };
    }
    let scale = ANALYSIS_SIDE as f64 / long as f64;
    let size = |v: u32| ((v as f64 * scale).round() as u32).max(1);
    crate::preview::downsample_area_with_matrix(image, (size(image.width), size(image.height)), matrix)
}

/// The base, as [`detect_base`] found it.
#[derive(Debug, Clone, PartialEq)]
pub struct DetectedBase {
    pub base: FilmBaseParams,
    /// `film_render.convert.exposure_compensation_ev`.
    pub exposure_ev: f64,
    pub verdict: BaseVerdict,
    /// Picked from a point rather than found.
    pub picked: bool,
    /// The scan looks like a colour negative ([`looks_negative`]).
    pub looks_negative: bool,
}

/// Finds the clear film in `frame` (the whole photograph, small, still in
/// its input CCTF), or reads it at `point` (fractions of the frame), and
/// fits the base to it. `film` is the resolved film profile.
pub fn detect_base(film: &Profile, params: &RuntimeParams, frame: &ImageBuf, point: Option<(f64, f64)>) -> Result<DetectedBase, String> {
    let mut linear = frame.clone();
    crate::stages::filming::decode_input_cctf(&mut linear, params);
    let verdict = base_verdict(&linear, params.film_render.convert.base_percentile);
    let target = match point {
        Some((x, y)) => sample_point_rgb(&linear, x, y, POINT_SIZE),
        None => verdict.rgb,
    };
    if !target.iter().all(|v| v.is_finite() && *v > 0.0) {
        return Err("The clear film is black: there's no light to read the base from.".into());
    }
    // Fitted from neutral, so detecting again gives the same base.
    let mut start = params.clone();
    start.film_render.base = FilmBaseParams { active: true, cyan: 1.0, magenta: 1.0, yellow: 1.0, ..params.film_render.base.clone() };
    let (base, exposure_ev) = fit_base_params(target, film, &start)?;
    let mut fitted = start;
    fitted.film_render.base = base.clone();
    fitted.film_render.convert.exposure_compensation_ev = exposure_ev;
    let converter = crate::convert::FilmConverter::new(film, &fitted)?;
    let looks_negative = looks_negative(&converter, target, &linear, &verdict_bounds(&verdict));
    Ok(DetectedBase { base, exposure_ev, verdict, picked: point.is_some(), looks_negative })
}

/// The clear film is orange at least this much: blue under red (log10) ...
const ORANGE_RED_BLUE: f64 = 0.2;
/// ... and green between them by this.
const ORANGE_STEP: f64 = 0.05;
/// A pixel the read film scans back off by more than this (log10) is
/// outside the film's colours ...
const GAMUT_OFF: f64 = 0.02;
/// ... and a negative has few of those.
const GAMUT_SHARE: f64 = 0.1;

/// Film within this of the clear film (log10, every channel) is clear film:
/// the light falling off across a deep shadow reads as thinner than it.
const NEAR_CLEAR: f64 = 0.1;
/// At least this share of what's checked has to be picture.
const PICTURE_SHARE: f64 = 0.05;

/// Negs' check that a scan looks like a colour negative: its clear film
/// (`base_rgb`, linear) is orange, red over green over blue, and the
/// picture (`linear` inside `bounds`) reads back as film density the film
/// can hold, scanning back to what was read. The holder is outside the
/// bounds (a scan can show more holder than picture); clear film inside
/// them says nothing either way and isn't counted.
///
/// The orange shows when the scan is white-balanced for the light (or
/// daylight); a scan white-balanced on the film base itself reads as not
/// a negative.
pub fn looks_negative(converter: &crate::convert::FilmConverter, base_rgb: [f64; 3], linear: &ImageBuf, bounds: &PictureBounds) -> bool {
    let l = base_rgb.map(|v| v.max(1e-9).log10());
    let orange = l[0] - l[2] >= ORANGE_RED_BLUE && l[0] - l[1] >= ORANGE_STEP && l[1] - l[2] >= ORANGE_STEP;
    if !orange {
        return false;
    }
    let (xs, ys) = bounds.pixels(linear.width as usize, linear.height as usize);
    // About 8000 pixels, evenly.
    let step = (((xs.len() * ys.len()) as f64 / 8000.0).sqrt().floor() as usize).max(1);
    let (mut n, mut picture, mut off) = (0usize, 0usize, 0usize);
    for y in ys.step_by(step) {
        for x in xs.clone().step_by(step) {
            let p = linear.get(x as u32, y as u32);
            let rgb = [to_f64(p[0]), to_f64(p[1]), to_f64(p[2])];
            if !rgb.iter().all(|v| v.is_finite()) {
                continue;
            }
            n += 1;
            if (0..3).all(|c| (rgb[c].max(1e-9).log10() - l[c]).abs() <= NEAR_CLEAR) {
                continue;
            }
            let wanted = converter.pretransform(rgb);
            let back = converter.forward(converter.convert(rgb));
            let worst = (0..3).map(|c| (back[c].max(1e-9).log10() - wanted[c].max(1e-9).log10()).abs()).fold(0.0, f64::max);
            picture += 1;
            off += (worst > GAMUT_OFF) as usize;
        }
    }
    picture as f64 > PICTURE_SHARE * n as f64 && (off as f64) <= GAMUT_SHARE * picture as f64
}

/// The enlarger's magenta and yellow shifts and its print exposure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PrintSettings {
    pub m_filter_shift: f64,
    pub y_filter_shift: f64,
    pub print_exposure: f64,
}

/// The pipeline the balances print with: as [`crate::print_balance`]'s,
/// the enlarger read directly, linear output with no gamut compressor, and
/// grain, glare and the crop and post edits off.
fn balance_pipeline(film: Profile, print: Profile, params: &RuntimeParams, data_dir: &Path) -> Result<Pipeline, String> {
    let mut p = params.clone();
    p.io.scan_film = false;
    // The enlarger's settings are a paper's: a lab scanner has none, and
    // solving through one finds nothing.
    p.lab_scan.active = false;
    p.settings.use_enlarger_lut = false;
    p.settings.use_scanner_lut = false;
    p.io.output_cctf_encoding = false;
    p.io.output_gamut_compress.algorithm = "off".into();
    p.io.output_gamut_compress.lightness_compression = None;
    p.film_render.grain.active = false;
    p.film_render.glare.active = false;
    p.print_render.glare.active = false;
    p.io.crop = false;
    p.io.photo_long_side_px = None;
    p.io.upscale_factor = 1.0;
    p.post = Default::default();
    p.vignette = Default::default();
    Pipeline::new_with_spectral(film, print, p, data_dir)
}

/// `frame` read back to film density.
fn frame_density(pipeline: &Pipeline, frame: &ImageBuf) -> ImageBuf {
    let mut density = frame.clone();
    pipeline.convert_film(&mut density);
    density
}

/// A frame read back to film density and its film's [`NeutralAxis`], once
/// for everything that meters it: the cast fit, Auto and the print exposure
/// on any paper. Almost all their time goes into these two.
#[derive(Debug, Clone)]
pub struct FrameReading {
    axis: NeutralAxis,
    /// Physical film density, before any cast removal.
    density: ImageBuf,
    density_range: [f64; 3],
}

impl FrameReading {
    pub fn new(film: Profile, print: Profile, params: &RuntimeParams, data_dir: &Path, frame: &ImageBuf) -> Result<Self, String> {
        let mut params = params.clone();
        params.film_render.convert.cast_fit = None;
        let pipeline = balance_pipeline(film, print, &params, data_dir)?;
        Ok(Self {
            axis: NeutralAxis::new(&pipeline),
            density: frame_density(&pipeline, frame),
            density_range: pipeline.film_converter().density_range(),
        })
    }

    /// What a reading of one frame depends on besides its film: the same
    /// key, the same reading. A negative film is developed alike whatever
    /// paper it's printed on, so the paper, the enlarger, the output and
    /// the cast removal aren't in it.
    pub fn key(params: &RuntimeParams) -> String {
        let mut p = params.clone();
        p.film_render.convert.cast_fit = None;
        p.film_render.convert.cast_removal = 0.0;
        (p.enlarger, p.print_render, p.scanner) = Default::default();
        (p.prep, p.post, p.vignette, p.lab_scan) = Default::default();
        serde_json::to_string(&p).unwrap_or_default()
    }

    /// The film density `pipeline`'s converter reads, its cast removal included.
    fn density(&self, pipeline: &Pipeline) -> std::borrow::Cow<'_, ImageBuf> {
        let converter = pipeline.film_converter();
        if !converter.removes_cast() {
            return std::borrow::Cow::Borrowed(&self.density);
        }
        let mut density = self.density.clone();
        for p in density.data.chunks_exact_mut(3) {
            let cmy = converter.apply_cast([to_f64(p[0]), to_f64(p[1]), to_f64(p[2])]);
            for c in 0..3 {
                p[c] = from_f64(cmy[c]);
            }
        }
        std::borrow::Cow::Owned(density)
    }

    /// [`measure_cast`] on this reading.
    pub fn cast(&self, bounds: &PictureBounds) -> ConvertCastFit {
        fit_cast(&self.axis, &self.density, self.density_range, bounds)
    }

    /// [`meter`] as `pipeline` reads the frame.
    fn meter(&self, pipeline: &Pipeline, bounds: &PictureBounds) -> Result<Metered, String> {
        meter(&self.axis, &self.density(pipeline), self.density_range, bounds)
    }
}

/// The picture inside a scan, as fractions of the whole frame. A rebate
/// finder gives it; without one it's the frame less [`AUTO_MARGIN`] all
/// round, where the film holder, the rebate and light leaks live.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureBounds {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Default for PictureBounds {
    fn default() -> Self {
        Self { left: AUTO_MARGIN, top: AUTO_MARGIN, right: 1.0 - AUTO_MARGIN, bottom: 1.0 - AUTO_MARGIN }
    }
}

/// The picture `verdict` found, or the frame less its margin.
pub fn verdict_bounds(verdict: &BaseVerdict) -> PictureBounds {
    verdict.picture.as_ref().and_then(|p| PictureBounds::new([p.x0, p.y0, p.x1, p.y1]).ok()).unwrap_or_default()
}

impl PictureBounds {
    /// From `[left, top, right, bottom]`, checked.
    pub fn new([left, top, right, bottom]: [f64; 4]) -> Result<Self, String> {
        let ok = [left, top, right, bottom].iter().all(|v| (0.0..=1.0).contains(v)) && left < right && top < bottom;
        if !ok {
            return Err("The picture's bounds aren't inside the photograph".into());
        }
        Ok(Self { left, top, right, bottom })
    }

    /// The pixel rows and columns of a `width` × `height` frame inside the
    /// bounds; at least one of each.
    fn pixels(&self, width: usize, height: usize) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        let span = |lo: f64, hi: f64, n: usize| {
            let a = ((lo * n as f64).round() as usize).min(n.saturating_sub(1));
            let b = ((hi * n as f64).round() as usize).clamp(a + 1, n.max(a + 1));
            a..b
        };
        (span(self.left, self.right, width), span(self.top, self.bottom, height))
    }
}

/// How finely the film's greys are sampled, in stops.
const AXIS_STEP: f64 = 0.125;

/// The film's neutral axis: the density each dye takes for a grey scene,
/// from [`STOPS`]'s darkest to its brightest, as this film is filmed and
/// developed (its curves, couplers and halation). It reads a negative's
/// density back as the exposure that made it, in stops over the film's
/// mid-grey: a grey reads the same in the three layers whatever their
/// contrasts, and 0 is the grey Balance Print prints neutral.
#[derive(Debug, Clone)]
pub struct NeutralAxis {
    density: Vec<[f64; 3]>,
}

impl NeutralAxis {
    /// Films greys with `pipeline`'s film and settings, without the camera:
    /// a negative's exposure is in the film already. So are its couplers
    /// and halation: the film's own, not the settings a negative skips (a
    /// preset may bring some), which don't change what Auto prints.
    pub fn new(pipeline: &Pipeline) -> Self {
        let mut params = pipeline.params.clone();
        params.camera.auto_exposure = false;
        params.camera.exposure_compensation_ev = 0.0;
        params.prep = Default::default();
        params.io.input_cctf_decoding = false;
        params.io.crop = false;
        params.io.photo_long_side_px = None;
        params.io.upscale_factor = 1.0;
        params.film_render.dir_couplers = Default::default();
        params.film_render.halation = Default::default();
        params.film_render.grain.active = false;
        params.film_render.glare.active = false;
        let filming = pipeline.clone().with_params(params);
        let count = ((STOPS.1 - STOPS.0) / AXIS_STEP).round() as usize + 1;
        let mut density: Vec<[f64; 3]> = (0..count)
            .map(|i| {
                // Each grey its own patch: halation and the couplers' spread
                // would mix neighbouring greys in a ramp.
                let grey = from_f64(MIDGRAY * (STOPS.0 + i as f64 * AXIS_STEP).exp2());
                mean_rgb(&filming.film_scene(ImageBuf::from_data(2, 2, vec![grey; 12])))
            })
            .collect();
        // Never thinner for more light, so it inverts.
        for i in 1..count {
            for c in 0..3 {
                density[i][c] = density[i][c].max(density[i - 1][c]);
            }
        }
        Self { density }
    }

    /// The exposure, in stops, that gives each dye density `cmy` on a grey;
    /// clamped to [`STOPS`].
    pub fn stops(&self, cmy: [f64; 3]) -> [f64; 3] {
        let last = self.density.len() - 1;
        [0, 1, 2].map(|c| {
            let d = cmy[c];
            if !(d > self.density[0][c]) {
                return STOPS.0;
            }
            if d >= self.density[last][c] {
                return STOPS.1;
            }
            let i = self.density.partition_point(|row| row[c] < d).max(1);
            let (d0, d1) = (self.density[i - 1][c], self.density[i][c]);
            let t = if d1 > d0 { (d - d0) / (d1 - d0) } else { 0.0 };
            STOPS.0 + (i as f64 - 1.0 + t) * AXIS_STEP
        })
    }

    /// Each dye's density on a grey exposed `stops` (per layer) over mid-grey.
    pub fn density(&self, stops: [f64; 3]) -> [f64; 3] {
        let last = self.density.len() - 1;
        [0, 1, 2].map(|c| {
            let x = ((stops[c] - STOPS.0) / AXIS_STEP).clamp(0.0, last as f64);
            let i = (x.floor() as usize).min(last - 1);
            let t = x - i as f64;
            self.density[i][c] * (1.0 - t) + self.density[i + 1][c] * t
        })
    }

    /// `density` read as exposure, in stops per layer, inside `bounds`,
    /// leaving out clear film and film too dense to read: what the tone
    /// graph's histogram counts on a negative.
    pub fn picture_stops(&self, density: &ImageBuf, density_range: [f64; 3], bounds: &PictureBounds) -> Vec<[f32; 3]> {
        let (w, h) = (density.width as usize, density.height as usize);
        let (xs, ys) = bounds.pixels(w, h);
        let mut stops = Vec::with_capacity(xs.len() * ys.len());
        for y in ys {
            for x in xs.clone() {
                let i = (y * w + x) * 3;
                let cmy = [0, 1, 2].map(|c| to_f64(density.data[i + c]));
                if picture_density(cmy, density_range) {
                    stops.push(self.stops(cmy).map(|v| v as f32));
                }
            }
        }
        stops
    }
}

/// The tone graph's histogram on a negative: `frame` (small, in its input
/// CCTF) read back to film density by `pipeline`'s converter, and each
/// pixel's density read on the film's neutral axis as the exposure that
/// made it, in stops over mid-grey per layer, as
/// [`crate::tone_curve::raw_stops`] gives them for a photograph. The clear
/// film and the holder aren't counted. On the CPU.
pub fn film_stops(pipeline: &Pipeline, frame: &ImageBuf) -> Vec<[f32; 3]> {
    let axis = NeutralAxis::new(pipeline);
    let density = frame_density(pipeline, frame);
    let whole = PictureBounds { left: 0.0, top: 0.0, right: 1.0, bottom: 1.0 };
    axis.picture_stops(&density, pipeline.film_converter().density_range(), &whole)
}

/// Film with some density and still letting light through: not the clear
/// film of the rebate and not the dark holder (read as the densest film).
pub(crate) fn picture_density(cmy: [f64; 3], density_range: [f64; 3]) -> bool {
    cmy.iter().all(|v| v.is_finite())
        && cmy.iter().any(|v| *v > CLEAR_DENSITY)
        && (0..3).all(|c| cmy[c] < density_range[c] - OPAQUE_MARGIN)
}

// How the auto printer meters a frame ([`meter`]): Negs' own numbers,
// chosen on round trips of known scenes (normal, a stop under, under warm
// and under green light) through Portra 400; ticket 33 §9 item 7 asks for
// more negatives before they're final.
/// Zones along the picture's long side (a scanning printer's points).
const ZONES_LONG_SIDE: usize = 24;
/// How far from grey, in stops, a zone still counts fully for the colour:
/// one this far counts 0.6, twice as far 0.14, a lawn (1.5) almost nothing.
const COLOUR_SPREAD: f64 = 0.6;
/// The share of the frame's colour departure the auto printer corrects
/// (a lowered correction level, after Bartleson and Huboi, 1956).
const COLOUR_CORRECTION: f64 = 0.75;
/// The share of the frame's exposure departure it corrects: all of it
/// would print a dark interior or a snow scene mid-grey.
const DENSITY_CORRECTION: f64 = 0.75;
/// Zones further than this, in stops, from the frame's middle tone count
/// at this distance for the exposure: a window or a deep shadow can't
/// carry the frame.
const KEY_RANGE: f64 = 2.0;
/// Density units under the densest film the converter reads.
const OPAQUE_MARGIN: f64 = 0.02;

/// What the auto printer reads in a frame, in film exposure stops over
/// the film's mid-grey ([`NeutralAxis`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Metered {
    /// The frame's middle tone.
    pub key: f64,
    /// Its colour away from grey, per layer (summing to 0).
    pub colour: [f64; 3],
    /// The zones read.
    pub zones: usize,
}

/// Meters `density` (a frame read back to film density) inside `bounds`.
///
/// After what minilab auto printers do, Negs' own sums: the picture is
/// measured in zones (a scanning printer's measuring points), each zone's
/// light added up as the printer's cells would (large-area transmission
/// density), and each zone read on the film's [`NeutralAxis`] as the
/// exposure that made it. The frame's middle tone is the mean of the
/// zones' exposures (a log average), with zones far from it held at
/// [`KEY_RANGE`]: a sky or a deep shadow weighs no more than that. A
/// zone's tone is its luminance. The colour is the zones' mean colour,
/// each zone weighed by how near grey it is ([`COLOUR_SPREAD`]), as Fuji's
/// printers weigh saturated points down (US 4,641,959): strongly coloured
/// subjects, a lawn or a blue sky, hardly move it (subject-failure
/// suppression), while a cast from the light, which shifts every zone,
/// still does. On the neutral axis a cast is the same shift in every zone
/// whatever its density, which it isn't in density.
pub fn meter(axis: &NeutralAxis, density: &ImageBuf, density_range: [f64; 3], bounds: &PictureBounds) -> Result<Metered, String> {
    let (w, h) = (density.width as usize, density.height as usize);
    let (xs, ys) = bounds.pixels(w, h);
    let side = (xs.len().max(ys.len()) / ZONES_LONG_SIDE).max(1);
    let (nx, ny) = (xs.len().div_ceil(side), ys.len().div_ceil(side));
    let mut light = vec![([0.0f64; 3], 0usize, 0usize); nx * ny];
    for y in ys.clone() {
        for x in xs.clone() {
            let i = (y * w + x) * 3;
            let cmy = [0, 1, 2].map(|c| to_f64(density.data[i + c]));
            let zone = &mut light[((y - ys.start) / side) * nx + (x - xs.start) / side];
            zone.2 += 1;
            if picture_density(cmy, density_range) {
                for c in 0..3 {
                    zone.0[c] += 10f64.powf(-cmy[c]);
                }
                zone.1 += 1;
            }
        }
    }
    // A zone half clear film or holder is left out.
    let zones: Vec<[f64; 3]> = light
        .iter()
        .filter(|(_, n, all)| *n > 0 && 2 * *n >= *all)
        .map(|(t, n, _)| axis.stops(t.map(|t| -(t / *n as f64).log10())))
        .collect();
    if zones.is_empty() {
        return Err("There's no picture to meter: the frame is clear film or black.".into());
    }
    // A zone's tone is its brightness, the exposures added up as light
    // weighed as the eye weighs them (Rec. 709 luminance): a green lawn is
    // as bright as it looks, not as dark as its red and blue.
    let tone = |s: &[f64; 3]| luminance(s[0].exp2(), s[1].exp2(), s[2].exp2()).log2();
    let mut tones: Vec<f64> = zones.iter().map(tone).collect();
    let mid = tones.len() / 2;
    let middle = *tones.select_nth_unstable_by(mid, f64::total_cmp).1;
    let key = zones.iter().map(|s| tone(s).clamp(middle - KEY_RANGE, middle + KEY_RANGE)).sum::<f64>() / zones.len() as f64;
    let (mut colour, mut weight) = ([0.0; 3], 0.0);
    for s in &zones {
        let grey = (s[0] + s[1] + s[2]) / 3.0;
        let off = s.map(|v| v - grey);
        let distance = (off[0] * off[0] + off[1] * off[1] + off[2] * off[2]).sqrt();
        let wz = (-0.5 * (distance / COLOUR_SPREAD).powi(2)).exp();
        for c in 0..3 {
            colour[c] += wz * off[c];
        }
        weight += wz;
    }
    let colour = colour.map(|v| if weight > 0.0 { v / weight } else { 0.0 });
    Ok(Metered { key, colour, zones: zones.len() })
}

fn patch(cmy: [f64; 3]) -> ImageBuf {
    ImageBuf::from_data(2, 2, [cmy; 4].iter().flatten().map(|v| from_f64(*v)).collect())
}

fn mean_rgb(image: &ImageBuf) -> [f64; 3] {
    let mut acc = [0.0; 3];
    for p in image.data.chunks_exact(3) {
        for c in 0..3 {
            acc[c] += to_f64(p[c]);
        }
    }
    let n = (image.data.len() / 3).max(1) as f64;
    acc.map(|v| v / n)
}

/// Long-edge grid size for 3-band cast-removal block-median analysis.
const CAST_GRID_LONG: usize = 64;
/// Minimum selected blocks required per band to trust a neutral reference.
const CAST_MIN_BAND_BLOCKS: usize = 12;
/// Lowest-chroma quantile kept per tonal band as near-neutral candidates.
const CAST_CHROMA_QUANTILE: f64 = 0.20;
/// Loose Pass-1 median chroma ceiling (stops) before rough affine alignment.
const CAST_PASS1_CHROMA_CAP: f64 = 1.15;
/// Strict Pass-2 median chroma ceiling (stops) after rough affine alignment.
const CAST_PASS2_CHROMA_CAP: f64 = 0.28;
/// Maximum clamped per-band crossover residual (density units).
const CAST_MAX_RESIDUAL: f64 = 0.35;
/// Allowed density-curve derivative range `[MIN_SLOPE, MAX_SLOPE]` guaranteeing
/// global monotonicity and safe clear-film bridging.
const CAST_MIN_SLOPE: f64 = 0.45;
const CAST_MAX_SLOPE: f64 = 1.80;

#[inline]
fn rms_chroma3(r: f64, g: f64, b: f64) -> f64 {
    let rg = r - g;
    let gb = g - b;
    let rb = r - b;
    ((rg * rg + gb * gb + rb * rb) / 3.0).sqrt()
}

fn median_f64(vals: &mut [f64]) -> f64 {
    let n = vals.len();
    if n == 0 {
        return 0.0;
    }
    let mid = n / 2;
    *vals.select_nth_unstable_by(mid, f64::total_cmp).1
}

fn quantile_f64(vals: &mut [f64], q: f64) -> f64 {
    let n = vals.len();
    if n == 0 {
        return 0.0;
    }
    let idx = ((q.clamp(0.0, 1.0) * (n - 1) as f64).round() as usize).min(n - 1);
    *vals.select_nth_unstable_by(idx, f64::total_cmp).1
}

struct CastBlock {
    cmy: [f64; 3],
    stops: [f64; 3],
    luma: f64,
}

struct BandSelection {
    indices: Vec<usize>,
    median_chroma: f64,
}

fn select_band(
    u_vals: &[f64],
    chroma: &[f64],
    lo: f64,
    hi: f64,
    cap: f64,
) -> Option<BandSelection> {
    let mut pairs: Vec<(f64, usize)> = Vec::new();
    for (i, (&u, &c)) in u_vals.iter().zip(chroma).enumerate() {
        if u >= lo && u <= hi {
            pairs.push((c, i));
        }
    }
    if pairs.len() < CAST_MIN_BAND_BLOCKS {
        return None;
    }
    let nsel = ((pairs.len() as f64 * CAST_CHROMA_QUANTILE).ceil() as usize)
        .max(CAST_MIN_BAND_BLOCKS)
        .min(pairs.len());
    pairs.select_nth_unstable_by(nsel - 1, |a, b| a.0.total_cmp(&b.0));
    pairs.truncate(nsel);
    let mut chs: Vec<f64> = pairs.iter().map(|(c, _)| *c).collect();
    let med = median_f64(&mut chs);
    if med > cap {
        return None;
    }
    Some(BandSelection {
        indices: pairs.into_iter().map(|(_, i)| i).collect(),
        median_chroma: med,
    })
}

fn band_median_stops(blocks: &[CastBlock], indices: &[usize]) -> [f64; 3] {
    let mut out = [0.0; 3];
    let mut buf = Vec::with_capacity(indices.len());
    for c in 0..3 {
        buf.clear();
        for &idx in indices {
            buf.push(blocks[idx].stops[c]);
        }
        out[c] = median_f64(&mut buf);
    }
    out
}

/// Per-block density and neutral-axis density error computed before taking
/// the band median so intra-band luminance spread never mixes bright R with dark G.
fn band_median_density_and_err(
    blocks: &[CastBlock],
    indices: &[usize],
    axis: &NeutralAxis,
    channel: usize,
) -> (f64, f64) {
    let mut ds = Vec::with_capacity(indices.len());
    let mut errs = Vec::with_capacity(indices.len());
    for &idx in indices {
        let b = &blocks[idx];
        let d_ideal = axis.density([b.stops[1]; 3])[channel];
        ds.push(b.cmy[channel]);
        errs.push(d_ideal - b.cmy[channel]);
    }
    (median_f64(&mut ds), median_f64(&mut errs))
}

fn max_safe_scale(a: f64, b: f64, d_mid: f64, u_lo: f64, u_hi: f64) -> f64 {
    let d_lo = (d_mid + u_lo).max(1e-4);
    let k_lo = a + 2.0 * b * u_lo;
    let k_hi = a + 2.0 * b * u_hi;
    // Endpoint derivative at d=0 of the C1 quadratic bridge on [0, d_lo]:
    //   m0(scale) = 2 * (y_lo / d_lo) - slope_lo = 1 + scale * k_m0
    // Bounding m0 in [0.35, 2.50] guarantees the bridge never amplifies thin
    // film fog/rebate noise above 2.5x or drops below 0.35x at any slider level.
    let k_m0 = 2.0 * (a * u_lo + b * u_lo * u_lo) / d_lo - k_lo;
    let mut alpha = 1.0f64;
    for k in [k_lo, k_hi] {
        if !k.is_finite() {
            return 0.0;
        }
        if k < -1e-9 {
            alpha = alpha.min((1.0 - CAST_MIN_SLOPE) / (-k));
        } else if k > 1e-9 {
            alpha = alpha.min((CAST_MAX_SLOPE - 1.0) / k);
        }
    }
    if !k_m0.is_finite() {
        return 0.0;
    }
    if k_m0 < -1e-9 {
        alpha = alpha.min((1.0 - 0.35) / (-k_m0));
    } else if k_m0 > 1e-9 {
        alpha = alpha.min((2.50 - 1.0) / k_m0);
    }
    alpha.clamp(0.0, 1.0)
}

fn fit_cast_channel(
    blocks: &[CastBlock],
    sh: &BandSelection,
    mid: &BandSelection,
    hl: Option<&BandSelection>,
    axis: &NeutralAxis,
    channel: usize,
) -> Option<(ConvertCastChannel, f64)> {
    let (d_mid, err_mid) = band_median_density_and_err(blocks, &mid.indices, axis, channel);
    if !(d_mid > 0.08) || !d_mid.is_finite() {
        return None;
    }
    let (d_sh, err_sh_raw) = band_median_density_and_err(blocks, &sh.indices, axis, channel);
    let u_sh = d_sh - d_mid;
    if !(u_sh <= -0.05) {
        return None;
    }
    let err_sh = (err_sh_raw - err_mid).clamp(-CAST_MAX_RESIDUAL, CAST_MAX_RESIDUAL);

    let hl_fit = hl.and_then(|sel| {
        let (d_hl, err_hl_raw) = band_median_density_and_err(blocks, &sel.indices, axis, channel);
        let u_hl = d_hl - d_mid;
        if u_hl >= 0.05 {
            let err_hl = (err_hl_raw - err_mid).clamp(-CAST_MAX_RESIDUAL, CAST_MAX_RESIDUAL);
            Some((u_hl, err_hl))
        } else {
            None
        }
    });

    let u_lo = u_sh.max(0.05 - d_mid).min(-0.05);
    let (mut a, mut b, u_hi) = if let Some((u_hl, err_hl)) = hl_fit {
        let det = u_sh * u_hl * (u_hl - u_sh);
        if u_sh <= -0.09 && u_hl >= 0.09 && det.abs() > 1e-9 {
            let b_raw = (err_hl * u_sh - err_sh * u_hl) / det;
            let b = b_raw.clamp(-0.65, 0.65);
            let a = if (b - b_raw).abs() < 1e-12 {
                (err_sh * u_hl * u_hl - err_hl * u_sh * u_sh) / det
            } else {
                (u_sh * (err_sh - b * u_sh * u_sh) + u_hl * (err_hl - b * u_hl * u_hl))
                    / (u_sh * u_sh + u_hl * u_hl)
            };
            (a, b, u_hl.max(0.05))
        } else {
            ((err_hl - err_sh) / (u_hl - u_sh), 0.0, u_hl.max(0.05))
        }
    } else {
        // Without neutral highlights, keep positive-side slope conservative so
        // shadow-only fits don't extrapolate aggressively into bright highlights.
        (err_sh / u_sh, 0.0, (-u_lo).max(0.15))
    };

    // Enforce global monotonicity and C1 clear-film bridge slope bounds.
    // If strong curvature forces excessive damping, relax quadratic curvature first.
    let mut alpha = max_safe_scale(a, b, d_mid, u_lo, u_hi);
    if b != 0.0 && alpha < 0.5 {
        let a_lin = if let Some((u_hl, err_hl)) = hl_fit {
            (err_hl - err_sh) / (u_hl - u_sh)
        } else {
            err_sh / u_sh
        };
        let b_half = 0.5 * b;
        let alpha_half = max_safe_scale(a, b_half, d_mid, u_lo, u_hi);
        if alpha_half >= 0.5 {
            b = b_half;
            alpha = alpha_half;
        } else {
            a = a_lin;
            b = 0.0;
            alpha = max_safe_scale(a, b, d_mid, u_lo, u_hi);
        }
    }
    a *= alpha;
    b *= alpha;

    if !a.is_finite() || !b.is_finite() {
        return None;
    }
    Some((ConvertCastChannel { d_mid, a, b, u_lo, u_hi }, -u_sh))
}

/// Measures per-channel 3-band neutral-axis colour crossover on a real negative
/// scan (`frame`, small, in its input CCTF) inside `bounds`.
///
/// Always reads raw physical densities (bypassing any existing `cast_fit` in
/// `params`) so re-detecting the base is idempotent. Returns a frozen
/// [`ConvertCastFit`] with `confidence` in `[0, 1]` that corrects red/cyan and
/// blue/yellow slope/curvature crossover relative to green while preserving
/// clear film (`d = 0 -> 0`) and anchoring midtones (`d = d_mid -> d_mid`).
pub fn measure_cast(
    film: Profile,
    print: Profile,
    params: &RuntimeParams,
    data_dir: &Path,
    frame: &ImageBuf,
    bounds: &PictureBounds,
) -> Result<ConvertCastFit, String> {
    Ok(FrameReading::new(film, print, params, data_dir, frame)?.cast(bounds))
}

/// [`measure_cast`] on a frame's physical `density`.
fn fit_cast(axis: &NeutralAxis, density: &ImageBuf, range: [f64; 3], bounds: &PictureBounds) -> ConvertCastFit {
    let (w, h) = (density.width as usize, density.height as usize);
    let (xs, ys) = bounds.pixels(w, h);
    let pw = xs.len();
    let ph = ys.len();
    let block_px = (pw.max(ph) / CAST_GRID_LONG).max(1);
    let gx = pw.div_ceil(block_px);
    let gy = ph.div_ceil(block_px);

    let mut blocks: Vec<CastBlock> = Vec::with_capacity(gx * gy);
    let mut ch_buf = [[0.0f64; 25]; 3];
    for by in 0..gy {
        let y0 = ys.start + by * block_px;
        let y1 = (y0 + block_px).min(ys.end);
        for bx in 0..gx {
            let x0 = xs.start + bx * block_px;
            let x1 = (x0 + block_px).min(xs.end);
            let bw = x1 - x0;
            let bh = y1 - y0;
            let sx_n = bw.min(5);
            let sy_n = bh.min(5);
            let mut total = 0usize;
            let mut valid = 0usize;
            for sy in 0..sy_n {
                let py = y0 + (sy * bh) / sy_n;
                for sx in 0..sx_n {
                    let px = x0 + (sx * bw) / sx_n;
                    let idx = (py * w + px) * 3;
                    let cmy = [0, 1, 2].map(|c| to_f64(density.data[idx + c]));
                    total += 1;
                    if picture_density(cmy, range) {
                        for c in 0..3 {
                            ch_buf[c][valid] = cmy[c];
                        }
                        valid += 1;
                    }
                }
            }
            if valid == 0 || 2 * valid < total {
                continue;
            }
            let cmy = [0, 1, 2].map(|c| median_f64(&mut ch_buf[c][..valid]));
            let stops = axis.stops(cmy);
            // Exclude blocks clipped at NeutralAxis's STOPS bounds (which report fake 0 chroma).
            if stops.iter().any(|&s| s <= STOPS.0 + 0.05 || s >= STOPS.1 - 0.05) {
                continue;
            }
            let luma = 0.2126 * stops[0] + 0.7152 * stops[1] + 0.0722 * stops[2];
            blocks.push(CastBlock { cmy, stops, luma });
        }
    }

    if blocks.len() < 48 {
        return ConvertCastFit::default();
    }

    let mut lumas: Vec<f64> = blocks.iter().map(|b| b.luma).collect();
    let p2 = quantile_f64(&mut lumas, 0.02);
    let p98 = quantile_f64(&mut lumas, 0.98);
    let span = p98 - p2;
    if !(span >= 0.8) {
        return ConvertCastFit::default();
    }

    let u_vals: Vec<f64> = blocks.iter().map(|b| (b.luma - p2) / span).collect();
    let chroma1: Vec<f64> = blocks
        .iter()
        .map(|b| rms_chroma3(b.stops[0], b.stops[1], b.stops[2]))
        .collect();

    // Pass 1: loose neutral selection in Shadow & Midtone bands.
    let Some(sh1) = select_band(&u_vals, &chroma1, 0.10, 0.30, CAST_PASS1_CHROMA_CAP) else {
        return ConvertCastFit::default();
    };
    let Some(mid1) = select_band(&u_vals, &chroma1, 0.40, 0.60, CAST_PASS1_CHROMA_CAP) else {
        return ConvertCastFit::default();
    };

    let sh1_s = band_median_stops(&blocks, &sh1.indices);
    let mid1_s = band_median_stops(&blocks, &mid1.indices);

    let mut p1_slope = [1.0f64; 3];
    let mut p1_off = [0.0f64; 3];
    for ch in [0usize, 2usize] {
        let du = mid1_s[ch] - sh1_s[ch];
        let s = if du.abs() >= 0.35 {
            ((mid1_s[1] - sh1_s[1]) / du).clamp(0.70, 1.45)
        } else {
            1.0
        };
        p1_slope[ch] = s;
        p1_off[ch] = mid1_s[1] - s * mid1_s[ch];
    }

    // Pass 2: re-measure chroma after Pass-1 rough alignment so strong global
    // casts or linear crossover don't disqualify genuine neutral surfaces.
    let chroma2: Vec<f64> = blocks
        .iter()
        .map(|b| {
            let sr = p1_slope[0] * b.stops[0] + p1_off[0];
            let sg = b.stops[1];
            let sb = p1_slope[2] * b.stops[2] + p1_off[2];
            rms_chroma3(sr, sg, sb)
        })
        .collect();

    let Some(sh2) = select_band(&u_vals, &chroma2, 0.10, 0.30, CAST_PASS2_CHROMA_CAP) else {
        return ConvertCastFit::default();
    };
    let Some(mid2) = select_band(&u_vals, &chroma2, 0.40, 0.60, CAST_PASS2_CHROMA_CAP) else {
        return ConvertCastFit::default();
    };
    let hl2 = select_band(&u_vals, &chroma2, 0.70, 0.90, CAST_PASS2_CHROMA_CAP);

    // Measure neutral-cluster tightness against Pass 2's own (sh2, mid2) line
    // so a rough Pass-1 pre-alignment never artificially depresses confidence.
    let sh2_s = band_median_stops(&blocks, &sh2.indices);
    let mid2_s = band_median_stops(&blocks, &mid2.indices);
    let mut p2_slope = [1.0f64; 3];
    let mut p2_off = [0.0f64; 3];
    for ch in [0usize, 2usize] {
        let du = mid2_s[ch] - sh2_s[ch];
        let s = if du.abs() >= 0.35 {
            ((mid2_s[1] - sh2_s[1]) / du).clamp(0.60, 1.65)
        } else {
            1.0
        };
        p2_slope[ch] = s;
        p2_off[ch] = mid2_s[1] - s * mid2_s[ch];
    }
    let band_residual_chroma = |indices: &[usize]| -> f64 {
        let mut res: Vec<f64> = indices
            .iter()
            .map(|&idx| {
                let b = &blocks[idx];
                rms_chroma3(
                    p2_slope[0] * b.stops[0] + p2_off[0],
                    b.stops[1],
                    p2_slope[2] * b.stops[2] + p2_off[2],
                )
            })
            .collect();
        median_f64(&mut res)
    };
    let c2_worst = band_residual_chroma(&sh2.indices).max(band_residual_chroma(&mid2.indices));
    let tight = (1.0 - ((c2_worst - 0.06).max(0.0)) / (CAST_PASS2_CHROMA_CAP - 0.06)).clamp(0.0, 1.0);
    let min_n = sh2.indices.len().min(mid2.indices.len()) as f64;
    let support = min_n / (min_n + 12.0);
    let min_c1 = sh1.median_chroma.min(mid1.median_chroma);
    let raw_sanity = 1.0 - 0.50 * ((min_c1 - 0.70) / 0.45).clamp(0.0, 1.0);

    // Compare shadow-vs-midtone neutral deviation in density units rather than
    // stops so curved film shoulders don't falsely penalize valid overexposed scans.
    let spread_d = [0usize, 2usize]
        .into_iter()
        .map(|c| {
            let (_, e_sh) = band_median_density_and_err(&blocks, &sh2.indices, axis, c);
            let (_, e_mid) = band_median_density_and_err(&blocks, &mid2.indices, axis, c);
            (e_mid - e_sh).abs()
        })
        .fold(0.0f64, f64::max);
    let agree = 1.0 - ((spread_d - 0.25) / 0.30).clamp(0.0, 1.0);

    // Fit both channels together so a degenerate baseline on one channel fades
    // both smoothly instead of correcting red while leaving blue untouched.
    let Some((r, base_r)) = fit_cast_channel(&blocks, &sh2, &mid2, hl2.as_ref(), axis, 0) else {
        return ConvertCastFit::default();
    };
    let Some((b, base_b)) = fit_cast_channel(&blocks, &sh2, &mid2, hl2.as_ref(), axis, 2) else {
        return ConvertCastFit::default();
    };
    // Portra/C-41 film gamma is ~0.55 (~0.16 density/stop), so 0.10 density is
    // already a ~0.6-stop shadow baseline; ramp smoothly over 0.04..0.10.
    let baseline_w = ((base_r.min(base_b) - 0.04) / 0.06).clamp(0.0, 1.0);
    let hl_w = match hl2.as_ref() {
        Some(sel) => {
            let n = sel.indices.len() as f64;
            0.75 + 0.25 * (n / (n + 8.0))
        }
        None => 0.75,
    };

    let confidence = (tight * support * raw_sanity * agree * baseline_w * hl_w).clamp(0.0, 1.0);
    if !(confidence > 1e-4) {
        return ConvertCastFit::default();
    }

    ConvertCastFit { confidence, r, b }
}

/// The grey the auto printer prints as mid-grey for `metered`: on the
/// film's neutral axis, moved by the corrected share of the frame's
/// exposure and colour.
fn printed_grey(axis: &NeutralAxis, metered: &Metered, colour: bool) -> [f64; 3] {
    let k = if colour { COLOUR_CORRECTION } else { 0.0 };
    axis.density([0, 1, 2].map(|c| DENSITY_CORRECTION * metered.key + k * metered.colour[c]))
}

/// A minilab's auto print of `frame` (the whole photograph, small, in its
/// input CCTF), metered inside `bounds` ([`meter`]): the magenta, yellow
/// and print exposure that print its metered grey as a neutral mid-grey.
/// Like [`neutral_balance`], it always starts from no filtration, so the
/// same frame on the same paper gets the same print whatever the enlarger
/// was set to: a new paper runs it again (the app), and a frame's history
/// of papers and filters doesn't follow it.
pub fn auto_print(
    film: Profile,
    print: Profile,
    params: &RuntimeParams,
    data_dir: &Path,
    frame: &ImageBuf,
    bounds: &PictureBounds,
) -> Result<PrintSettings, String> {
    FrameReading::new(film.clone(), print.clone(), params, data_dir, frame)?.auto_print(film, print, params, data_dir, bounds)
}

impl FrameReading {
    /// [`auto_print`] on this reading, for any paper.
    pub fn auto_print(&self, film: Profile, print: Profile, params: &RuntimeParams, data_dir: &Path, bounds: &PictureBounds) -> Result<PrintSettings, String> {
        let mut pipeline = balance_pipeline(film, print, params, data_dir)?;
        let metered = self.meter(&pipeline, bounds)?;
        let target = patch(printed_grey(&self.axis, &metered, true));
        print_grey(&mut pipeline, target)
    }
}

/// A negative read and printed as it first shows ([`read_and_print`]).
#[derive(Debug, Clone)]
pub struct ReadNegative {
    pub found: DetectedBase,
    /// The picture it was metered in.
    pub bounds: PictureBounds,
    pub cast_fit: ConvertCastFit,
    /// The enlarger as written to the params, unrounded.
    pub print: PrintSettings,
    /// Metered as Auto does; false when there was no picture to meter, and
    /// the print is the film's [`neutral_balance`] at the exposure it had.
    pub metered: bool,
    /// The frame's reading, for another paper after.
    pub reading: FrameReading,
}

/// What reading a negative does, everywhere it's done (the app, its tiles
/// and the CLI): finds the base (or reads it at `point`), fits the cast
/// removal and prints the frame as [`auto_print`] does, all written to
/// `params`.
pub fn read_and_print(
    film: Profile,
    print: Profile,
    params: &mut RuntimeParams,
    data_dir: &Path,
    frame: &ImageBuf,
    point: Option<(f64, f64)>,
) -> Result<ReadNegative, String> {
    let found = detect_base(&film, params, frame, point)?;
    params.film_render.base = found.base.clone();
    params.film_render.convert.exposure_compensation_ev = found.exposure_ev;
    let bounds = verdict_bounds(&found.verdict);
    let reading = FrameReading::new(film.clone(), print.clone(), params, data_dir, frame)?;
    let cast_fit = reading.cast(&bounds);
    params.film_render.convert.cast_fit = Some(cast_fit);
    let auto = reading.auto_print(film.clone(), print.clone(), params, data_dir, &bounds);
    let metered = auto.is_ok();
    let printed = match auto {
        Ok(auto) => auto,
        // The base is worth having even when no filtration is neutral.
        Err(_) => {
            let was = PrintSettings {
                m_filter_shift: params.enlarger.m_filter_shift as f64,
                y_filter_shift: params.enlarger.y_filter_shift as f64,
                print_exposure: params.enlarger.print_exposure as f64,
            };
            neutral_balance(film, print, params, data_dir).map_or(was, |n| PrintSettings { print_exposure: was.print_exposure, ..n })
        }
    };
    params.enlarger.m_filter_shift = printed.m_filter_shift as f32;
    params.enlarger.y_filter_shift = printed.y_filter_shift as f32;
    params.enlarger.print_exposure = printed.print_exposure as f32;
    Ok(ReadNegative { found, bounds, cast_fit, print: printed, metered, reading })
}

/// The negative's neutral print: the magenta, yellow and print exposure
/// that print the film's own mid-grey (0 on its [`NeutralAxis`]) as a
/// neutral mid-grey, for this film, base, reading and paper. Unlike
/// [`crate::print_balance`]'s grey card, which keeps the print exposure, the
/// exposure is found with the filtration, so the grey never sits in the
/// paper's toe or shoulder, where the paper's own white or black passes for
/// neutral at almost any filtration. It always starts from no filtration:
/// the answer doesn't depend on the frame's enlarger settings.
pub fn neutral_balance(film: Profile, print: Profile, params: &RuntimeParams, data_dir: &Path) -> Result<PrintSettings, String> {
    let mut pipeline = balance_pipeline(film, print, params, data_dir)?;
    let target = patch(NeutralAxis::new(&pipeline).density([0.0; 3]));
    print_grey(&mut pipeline, target)
}

/// How far from a neutral mid-grey (the residuals' root sum of squares) a
/// solved print may be: under what the eye sees.
const SOLVED: f64 = 1e-2;

/// The print exposure (in stops) that prints `target` nearest mid-grey with
/// the filtration `pipeline` has, to an eighth of a stop. Where a solve
/// starts: away from it the print lies on the paper's white or black, which
/// passes for neutral at any filtration and has no slope to follow.
fn grey_exposure(pipeline: &mut Pipeline, target: &ImageBuf) -> f64 {
    let mut lighter = |stops: f64| {
        pipeline.params.enlarger.print_exposure = stops.exp2() as f32;
        let [r, g, b] = mean_rgb(&pipeline.print_film_density(target.clone()));
        luminance(r, g, b) > MIDGRAY
    };
    // More exposure prints darker.
    let (mut lo, mut hi) = (-10.0, 10.0);
    while hi - lo > 0.125 {
        let mid = 0.5 * (lo + hi);
        if lighter(mid) { lo = mid } else { hi = mid }
    }
    0.5 * (lo + hi)
}

/// The magenta, yellow and print exposure that print film density
/// `target` as a neutral mid-grey, whatever the enlarger was. An error when
/// nothing does.
fn print_grey(pipeline: &mut Pipeline, target: ImageBuf) -> Result<PrintSettings, String> {
    pipeline.set_print_filter_shifts(0.0, 0.0);
    let x0 = vec![0.0, 0.0, grey_exposure(pipeline, &target)];
    let mut off = |x: &[f64]| {
        pipeline.set_print_filter_shifts(x[0], x[1]);
        pipeline.params.enlarger.print_exposure = x[2].exp2() as f32;
        let [r, g, b] = mean_rgb(&pipeline.print_film_density(target.clone()));
        let g = g.max(1e-6);
        vec![(r - g) / g, (b - g) / g, (g / MIDGRAY).log2()]
    };
    let x = levenberg_marquardt_with_step(&mut off, x0, 1e-6, 50, Some(0.05));
    let left = off(&x).iter().map(|v| v * v).sum::<f64>().sqrt();
    if left.is_nan() || left > SOLVED {
        return Err("No filtration prints this film's grey neutral on this paper.".into());
    }
    Ok(PrintSettings { m_filter_shift: x[0], y_filter_shift: x[1], print_exposure: x[2].exp2() })
}

/// The print exposure for `frame`, metered inside `bounds` as
/// [`auto_print`] meters it, keeping the enlarger's filtration: a darkroom
/// roll shares its filtration, and each frame gets its own exposure.
pub fn meter_print_exposure(
    film: Profile,
    print: Profile,
    params: &RuntimeParams,
    data_dir: &Path,
    frame: &ImageBuf,
    bounds: &PictureBounds,
) -> Result<f64, String> {
    FrameReading::new(film.clone(), print.clone(), params, data_dir, frame)?.print_exposure(film, print, params, data_dir, bounds)
}

impl FrameReading {
    /// [`meter_print_exposure`] on this reading.
    pub fn print_exposure(&self, film: Profile, print: Profile, params: &RuntimeParams, data_dir: &Path, bounds: &PictureBounds) -> Result<f64, String> {
        let mut pipeline = balance_pipeline(film, print, params, data_dir)?;
        let metered = self.meter(&pipeline, bounds)?;
        let target = patch(printed_grey(&self.axis, &metered, false));
        let x0 = vec![grey_exposure(&mut pipeline, &target)];
        let x = levenberg_marquardt_with_step(
            |x| {
                pipeline.params.enlarger.print_exposure = x[0].exp2() as f32;
                let [r, g, b] = mean_rgb(&pipeline.print_film_density(target.clone()));
                vec![(luminance(r, g, b) / MIDGRAY).max(1e-9).log2()]
            },
            x0,
            1e-6,
            50,
            Some(0.05),
        );
        Ok(x[0].exp2())
    }
}

/// Rec. 709 luminance of linear RGB.
fn luminance(r: f64, g: f64, b: f64) -> f64 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// The magenta and yellow that print the film at `point` (fractions of
/// `frame`) neutral: something that should be grey. The print exposure
/// stays as it was. Like [`auto_print`], it's solved with the picked tone
/// printed mid-grey and from no filtration: at the frame's own exposure a
/// white wall prints near the paper's white, which passes for neutral at
/// almost any filtration.
pub fn neutral_print(
    film: Profile,
    print: Profile,
    params: &RuntimeParams,
    data_dir: &Path,
    frame: &ImageBuf,
    point: (f64, f64),
) -> Result<PrintSettings, String> {
    let mut pipeline = balance_pipeline(film, print, params, data_dir)?;
    let density = frame_density(&pipeline, frame);
    let picked = sample_point_rgb(&density, point.0, point.1, POINT_SIZE);
    let range = pipeline.film_converter().density_range();
    if !(0..3).all(|c| picked[c] < range[c] - OPAQUE_MARGIN) {
        return Err("No light came through the film there: pick something grey in the picture.".into());
    }
    let neutral = print_grey(&mut pipeline, patch(picked))?;
    Ok(PrintSettings { print_exposure: params.enlarger.print_exposure as f64, ..neutral })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::ROUTE_CONVERT_PRINT;

    fn data() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")
    }
    fn load(name: &str) -> Profile {
        crate::profile::load_profile_by_name(&data(), name).unwrap()
    }

    /// A synthetic scan: Portra 400 density through the scan model, with a
    /// strip of clear film down the left.
    fn scanned_negative(params: &RuntimeParams) -> ImageBuf {
        let film = load("kodak_portra_400");
        let converter = crate::convert::FilmConverter::new(&film, params).unwrap();
        let (w, h) = (80u32, 50u32);
        let mut image = ImageBuf::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let cmy = if x < 5 {
                    [0.0; 3]
                } else {
                    let t = x as f64 / w as f64;
                    [0.5 + 0.6 * t, 0.7 + 0.3 * (y as f64 / h as f64), 0.9 - 0.2 * t]
                };
                let rgb = converter.forward(cmy).map(|v| v * 0.6);
                let i = ((y * w + x) * 3) as usize;
                for c in 0..3 {
                    image.data[i + c] = from_f64(rgb[c]);
                }
            }
        }
        image
    }

    fn linear_params() -> RuntimeParams {
        let mut params = RuntimeParams::default();
        params.workflow.route = ROUTE_CONVERT_PRINT.into();
        params.io.input_cctf_decoding = false;
        params
    }

    #[test]
    fn detecting_finds_the_strip_and_reads_it_as_clear_film() {
        let params = linear_params();
        let frame = scanned_negative(&params);
        let film = load("kodak_portra_400");
        let found = detect_base(&film, &params, &frame, None).unwrap();
        assert!(found.verdict.found, "{:?}", found.verdict);
        assert_eq!(found.verdict.edge, Some(crate::convert::Edge::Left));
        // The scan was 0.6 of the model's light: about +0.74 EV.
        assert!((found.exposure_ev - (1.0f64 / 0.6).log2()).abs() < 0.02, "{}", found.exposure_ev);
        let picked = detect_base(&film, &params, &frame, Some((0.02, 0.5))).unwrap();
        assert!(picked.picked);
        assert!((picked.exposure_ev - found.exposure_ev).abs() < 0.02);
        // The strip bounds the picture on the left, cut a little inside.
        let picture = found.verdict.picture.expect("picture");
        assert_eq!(picture.edges, vec![crate::convert::Edge::Left]);
        assert!((picture.x0 - (5.0 / 80.0 + crate::film_edge::INSET)).abs() < 0.003, "{picture:?}");
    }

    #[test]
    fn a_scanned_negative_looks_like_one_and_a_photograph_does_not() {
        let params = linear_params();
        let film = load("kodak_portra_400");
        assert!(detect_base(&film, &params, &scanned_negative(&params), None).unwrap().looks_negative);
        // A photograph: white highlights over coloured, darker parts.
        let (w, h) = (80u32, 50u32);
        let mut photo = ImageBuf::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let (t, s) = (x as f64 / w as f64, y as f64 / h as f64);
                let rgb = if t > 0.9 { [0.95, 0.95, 0.95] } else { [0.05 + 0.6 * t, 0.1 + 0.5 * s, 0.4 - 0.3 * t * s] };
                let i = ((y * w + x) * 3) as usize;
                for c in 0..3 {
                    photo.data[i + c] = from_f64(rgb[c]);
                }
            }
        }
        assert!(!detect_base(&film, &params, &photo, None).unwrap().looks_negative);
    }

    fn portra(params: &RuntimeParams) -> Pipeline {
        balance_pipeline(load("kodak_portra_400"), load("kodak_portra_endura"), params, &data()).unwrap()
    }

    /// A scene (linear RGB per pixel) filmed on Portra 400 and scanned back
    /// through the scan model: a negative whose true scene is known. Clear
    /// film down the left fifth when `rebate`.
    fn negative_of(params: &RuntimeParams, w: u32, h: u32, rebate: bool, scene: impl Fn(u32, u32) -> [f64; 3]) -> ImageBuf {
        let pipeline = portra(params);
        let mut rgb = ImageBuf::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                let v = scene(x, y);
                for c in 0..3 {
                    rgb.data[i + c] = from_f64(v[c]);
                }
            }
        }
        let density = pipeline.film_scene(rgb);
        let converter = pipeline.film_converter();
        let mut image = ImageBuf::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                let cmy = if rebate && x < w / 5 { [0.0; 3] } else { [0, 1, 2].map(|c| to_f64(density.data[i + c])) };
                let scan = converter.forward(cmy);
                for c in 0..3 {
                    image.data[i + c] = from_f64(scan[c]);
                }
            }
        }
        image
    }

    /// Greys from a stop under to a stop over `stops`, in a checkerboard.
    fn greys(stops: f64) -> impl Fn(u32, u32) -> [f64; 3] {
        move |x, y| [MIDGRAY * (stops + [-1.0, 0.0, 1.0][((x / 4 + y / 4) % 3) as usize]).exp2(); 3]
    }

    fn auto(params: &RuntimeParams, frame: &ImageBuf) -> PrintSettings {
        auto_print(load("kodak_portra_400"), load("kodak_portra_endura"), params, &data(), frame, &PictureBounds::default()).unwrap()
    }

    /// The print's RGB of film density `cmy` with `settings`.
    fn printed(params: &RuntimeParams, settings: &PrintSettings, cmy: [f64; 3]) -> [f64; 3] {
        let mut params = params.clone();
        params.enlarger.m_filter_shift = settings.m_filter_shift as f32;
        params.enlarger.y_filter_shift = settings.y_filter_shift as f32;
        params.enlarger.print_exposure = settings.print_exposure as f32;
        mean_rgb(&portra(&params).print_film_density(patch(cmy)))
    }

    #[test]
    fn the_neutral_axis_reads_a_grey_back_as_its_exposure() {
        let params = linear_params();
        let pipeline = portra(&params);
        let axis = NeutralAxis::new(&pipeline);
        for stops in [-3.0, -1.3, 0.0, 0.7, 2.5] {
            let grey = from_f64(MIDGRAY * f64::exp2(stops));
            let density = mean_rgb(&pipeline.film_scene(ImageBuf::from_data(2, 2, vec![grey; 12])));
            let read = axis.stops(density);
            assert!(read.iter().all(|s| (s - stops).abs() < 0.01), "{stops}: {read:?}");
            let back = axis.density([stops; 3]);
            assert!((0..3).all(|c| (back[c] - density[c]).abs() < 0.005), "{back:?} {density:?}");
        }
        assert_eq!(axis.stops([0.0; 3]), [STOPS.0; 3]);
        assert_eq!(axis.stops([10.0; 3]), [STOPS.1; 3]);
    }

    #[test]
    fn auto_leaves_a_normal_frame_as_the_balanced_print_prints_it() {
        let mut params = linear_params();
        let (m, y) = crate::print_balance::solve_neutral_filter_shifts(
            load("kodak_portra_400"),
            load("kodak_portra_endura"),
            &params,
            &data(),
            MIDGRAY,
        )
        .unwrap();
        params.enlarger.m_filter_shift = m as f32;
        params.enlarger.y_filter_shift = y as f32;
        let frame = negative_of(&params, 60, 40, false, greys(0.0));
        let settings = auto(&params, &frame);
        assert!((settings.m_filter_shift - m).abs() < 0.3 && (settings.y_filter_shift - y).abs() < 0.3, "{settings:?} {m} {y}");
        assert!((settings.print_exposure - 1.0).abs() < 0.03, "{settings:?}");
    }

    #[test]
    fn a_lawn_doesnt_turn_auto_magenta() {
        // A green lawn with a grey card: a printer integrating to grey
        // prints the lawn grey and the card magenta (subject failure).
        let params = linear_params();
        let neutral = auto(&params, &negative_of(&params, 60, 40, false, greys(0.0)));
        let lawn = negative_of(&params, 60, 40, false, |x, y| {
            if (10..20).contains(&x) && (10..20).contains(&y) {
                [MIDGRAY; 3]
            } else {
                let b = [0.7, 1.0, 1.4][((x / 3 + y / 2) % 3) as usize];
                [0.06 * b, 0.16 * b, 0.035 * b]
            }
        });
        let settings = auto(&params, &lawn);
        let card = printed(&params, &settings, NeutralAxis::new(&portra(&params)).density([0.0; 3]));
        let cast = [(card[0] / card[1]).log2(), (card[2] / card[1]).log2()];
        assert!(cast.iter().all(|c| c.abs() < 0.1), "the grey card prints {cast:?} with {settings:?}");
        assert!((settings.print_exposure / neutral.print_exposure).log2().abs() < 0.35, "{settings:?} {neutral:?}");
    }

    #[test]
    fn auto_corrects_most_of_a_cast_from_the_light() {
        let params = linear_params();
        let neutral = auto(&params, &negative_of(&params, 60, 40, false, greys(0.0)));
        let warm = |x, y| {
            let [r, g, b] = greys(0.0)(x, y);
            [r * 1.4, g, b * 0.7]
        };
        let settings = auto(&params, &negative_of(&params, 60, 40, false, warm));
        // A grey card under the warm light, printed as balanced and by Auto.
        let warm_card = [MIDGRAY * 1.4, MIDGRAY, MIDGRAY * 0.7].map(from_f64);
        let card = mean_rgb(&portra(&params).film_scene(ImageBuf::from_data(2, 2, warm_card.repeat(4))));
        let cast = |rgb: [f64; 3]| [(rgb[0] / rgb[1]).log2(), (rgb[2] / rgb[1]).log2()];
        let before = cast(printed(&params, &neutral, card));
        let after = cast(printed(&params, &settings, card));
        assert!(before[0] > 0.2 && before[1] < -0.2, "{before:?}");
        for c in 0..2 {
            assert!(after[c].abs() < 0.5 * before[c].abs(), "{before:?} → {after:?}");
        }
    }

    const PAPERS: [&str; 5] =
        ["kodak_portra_endura", "kodak_endura_premier", "kodak_ultra_endura", "kodak_supra_endura", "fujifilm_crystal_archive_typeii"];

    /// The print's RGB of film density `cmy` on `paper` with `settings`.
    fn printed_on(paper: &str, params: &RuntimeParams, settings: &PrintSettings, cmy: [f64; 3]) -> [f64; 3] {
        let mut params = params.clone();
        params.enlarger.m_filter_shift = settings.m_filter_shift as f32;
        params.enlarger.y_filter_shift = settings.y_filter_shift as f32;
        params.enlarger.print_exposure = settings.print_exposure as f32;
        let pipeline = balance_pipeline(load("kodak_portra_400"), load(paper), &params, &data()).unwrap();
        mean_rgb(&pipeline.print_film_density(patch(cmy)))
    }

    #[test]
    fn the_neutral_balance_prints_the_films_grey_neutral_whatever_the_enlarger_was() {
        // A frame's own exposure can put the grey card of a plain print
        // balance in the paper's shoulder, where its white passes for
        // neutral: there the solve wandered to −55 M −81 Y on Endura Premier.
        let params = linear_params();
        let grey = NeutralAxis::new(&portra(&params)).density([0.0; 3]);
        for paper in PAPERS {
            let neutral = neutral_balance(load("kodak_portra_400"), load(paper), &params, &data()).unwrap();
            let rgb = printed_on(paper, &params, &neutral, grey);
            let cast = [(rgb[0] / rgb[1]).log2(), (rgb[2] / rgb[1]).log2()];
            assert!(cast.iter().all(|c| c.abs() < 0.005), "{paper}: {cast:?} with {neutral:?}");
            assert!(((rgb[1] / MIDGRAY).log2()).abs() < 0.01, "{paper}: {rgb:?}");
            assert!(neutral.m_filter_shift.abs() < 20.0 && neutral.y_filter_shift.abs() < 20.0, "{paper}: {neutral:?}");
            for (m, y, exposure) in [(-60.0, -87.0, 0.51), (84.0, -44.0, 0.64), (0.0, 0.0, 3.0)] {
                let mut from = params.clone();
                (from.enlarger.m_filter_shift, from.enlarger.y_filter_shift, from.enlarger.print_exposure) = (m, y, exposure);
                let again = neutral_balance(load("kodak_portra_400"), load(paper), &from, &data()).unwrap();
                assert_eq!(again, neutral, "{paper} from {m} {y} {exposure}");
            }
        }
    }

    #[test]
    fn auto_prints_a_frame_alike_on_each_paper_whatever_the_enlarger_was() {
        // A new paper runs Auto again: from the last paper's filtration,
        // or a bad one (−60 M −87 Y), it must find the same print, and
        // paper after paper must come back to where it was.
        let params = linear_params();
        let warm = |x, y| {
            let [r, g, b] = greys(0.3)(x, y);
            [r * 1.2, g, b * 0.85]
        };
        let frame = negative_of(&params, 60, 40, false, warm);
        let auto_on = |paper: &str, params: &RuntimeParams| {
            auto_print(load("kodak_portra_400"), load(paper), params, &data(), &frame, &PictureBounds::default()).unwrap()
        };
        for paper in PAPERS {
            let own = auto_on(paper, &params);
            assert!(own.m_filter_shift.abs() < 40.0 && own.y_filter_shift.abs() < 40.0, "{paper}: {own:?}");
            for (m, y, exposure) in [(-60.0, -87.0, 0.51), (84.0, -44.0, 0.64), (0.0, 0.0, 3.0)] {
                let mut from = params.clone();
                (from.enlarger.m_filter_shift, from.enlarger.y_filter_shift, from.enlarger.print_exposure) = (m, y, exposure);
                assert_eq!(auto_on(paper, &from), own, "{paper} from {m} {y} {exposure}");
            }
        }
    }

    #[test]
    fn picking_a_grey_finds_its_filtration_however_bright_it_prints() {
        // A wall under a slightly warm light, from deep shadow to blown out,
        // printed short (dense negative) or not, from any filtration: the
        // solve at the frame's exposure gave Y +96 and M -52 Y -76 here.
        let params = linear_params();
        let axis = NeutralAxis::new(&portra(&params));
        let converter = portra(&params).film_converter();
        for paper in PAPERS {
            let mut first: Option<PrintSettings> = None;
            for stops in [0.0, -1.5, 1.5, 3.0] {
                let wall = converter.forward(axis.density([stops + 0.15, stops, stops - 0.2]));
                let frame = ImageBuf::from_data(20, 20, wall.repeat(400).iter().map(|v| from_f64(*v)).collect());
                for (m, y, exposure) in [(0.0, 0.0, 1.0), (-60.0, -87.0, 0.36)] {
                    let mut from = params.clone();
                    (from.enlarger.m_filter_shift, from.enlarger.y_filter_shift, from.enlarger.print_exposure) = (m, y, exposure);
                    let found = neutral_print(load("kodak_portra_400"), load(paper), &from, &data(), &frame, (0.5, 0.5)).unwrap();
                    assert_eq!(found.print_exposure, exposure as f64, "the exposure is metered, not picked");
                    let at = first.get_or_insert(found);
                    // The film's layers differ in contrast a little along the scale.
                    let off = (found.m_filter_shift - at.m_filter_shift).abs().max((found.y_filter_shift - at.y_filter_shift).abs());
                    assert!(off < 3.0, "{paper} {stops} stops from {m}/{y}: {found:?} {at:?}");
                }
            }
        }
        let black = ImageBuf::from_data(20, 20, vec![from_f64(1e-7); 1200]);
        assert!(neutral_print(load("kodak_portra_400"), load("kodak_portra_endura"), &params, &data(), &black, (0.5, 0.5)).is_err());
    }

    #[test]
    fn a_dense_negative_prints_alike_on_every_paper() {
        // Overexposed by stops, it prints at a third of the usual exposure
        // or less: solved from the usual one, some papers' white passed for
        // neutral and the filtration ran off into the hundreds.
        let params = linear_params();
        for film in ["kodak_gold_200", "fujifilm_superia_200", "harman_phoenix_200"] {
            let at = |paper: &str, stops: f64| {
                let mut pipeline = balance_pipeline(load(film), load(paper), &params, &data()).unwrap();
                let target = patch(NeutralAxis::new(&pipeline).density([stops; 3]));
                print_grey(&mut pipeline, target).unwrap()
            };
            for paper in PAPERS {
                let normal = at(paper, 0.0);
                for stops in [-3.0, 2.0, 4.0] {
                    let found = at(paper, stops);
                    let off = (found.m_filter_shift - normal.m_filter_shift).abs().max((found.y_filter_shift - normal.y_filter_shift).abs());
                    assert!(off < 40.0, "{film} {paper} {stops}: {found:?} {normal:?}");
                }
            }
        }
    }

    #[test]
    fn a_lab_scanner_as_the_output_doesnt_change_the_papers_balance() {
        let params = linear_params();
        let frame = negative_of(&params, 60, 40, false, |x, y| {
            let [r, g, b] = greys(0.3)(x, y);
            [r * 1.2, g, b * 0.85]
        });
        let mut scanning = params.clone();
        scanning.lab_scan.active = true;
        assert_eq!(auto(&scanning, &frame), auto(&params, &frame));
        let neutral = |p: &RuntimeParams| neutral_balance(load("kodak_portra_400"), load("kodak_portra_endura"), p, &data()).unwrap();
        assert_eq!(neutral(&scanning), neutral(&params));
    }

    #[test]
    fn the_lab_scanner_meters_the_picture_not_the_holder() {
        let mut params = linear_params();
        params.lab_scan.active = true;
        let picture = negative_of(&params, 80, 60, false, greys(0.3));
        let pipeline = portra(&params);
        let alone = pipeline.meter_lab_scan(&picture, 0.0);
        let (w, h) = (120u32, 100u32);
        let mut held = ImageBuf::new(w, h);
        held.data.iter_mut().for_each(|v| *v = from_f64(1e-5));
        for y in 0..60 {
            for x in 0..80 {
                let i = (((y + 20) * w + x + 20) * 3) as usize;
                held.data[i..i + 3].copy_from_slice(&picture.get(x, y));
            }
        }
        let held = pipeline.meter_lab_scan(&held, 0.0);
        assert!((held.density_stops - alone.density_stops).abs() < 0.15, "{} {}", held.density_stops, alone.density_stops);
        for c in 0..3 {
            assert!((held.color_stops[c] - alone.color_stops[c]).abs() < 0.05, "{:?} {:?}", held.color_stops, alone.color_stops);
        }
        assert!(held.guide.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn one_reading_serves_every_paper() {
        let mut params = linear_params();
        let frame = negative_of(&params, 60, 40, false, greys(0.3));
        let film = || load("kodak_portra_400");
        let bounds = PictureBounds::default();
        let reading = FrameReading::new(film(), load("kodak_portra_endura"), &params, &data(), &frame).unwrap();
        let key = FrameReading::key(&params);
        params.film_render.convert.cast_fit = Some(ConvertCastFit { confidence: 1.0, ..reading.cast(&bounds) });
        params.enlarger.m_filter_shift = 12.0;
        assert_eq!(FrameReading::key(&params), key);
        for paper in PAPERS {
            let fresh = auto_print(film(), load(paper), &params, &data(), &frame, &bounds).unwrap();
            assert_eq!(reading.auto_print(film(), load(paper), &params, &data(), &bounds).unwrap(), fresh, "{paper}");
            let exposure = meter_print_exposure(film(), load(paper), &params, &data(), &frame, &bounds).unwrap();
            assert_eq!(reading.print_exposure(film(), load(paper), &params, &data(), &bounds).unwrap(), exposure, "{paper}");
        }
        // The couplers a negative skips don't change it (a preset's, say).
        let before = auto_print(film(), load(PAPERS[0]), &params, &data(), &frame, &bounds).unwrap();
        params.film_render.dir_couplers.amount = 2.0;
        assert_eq!(auto_print(film(), load(PAPERS[0]), &params, &data(), &frame, &bounds).unwrap(), before);
        params.film_render.base.cyan = 1.1;
        assert_ne!(FrameReading::key(&params), key, "another base is another reading");
    }

    #[test]
    fn reading_a_negative_prints_it_as_auto_does() {
        let params = linear_params();
        let frame = negative_of(&params, 100, 60, true, |x, y| {
            let [r, g, b] = greys(0.3)(x, y);
            [r * 1.2, g, b * 0.85]
        });
        let (film, paper) = (|| load("kodak_portra_400"), || load("kodak_portra_endura"));
        let mut read = params.clone();
        // Whatever the enlarger and the last cast fit were.
        (read.enlarger.m_filter_shift, read.enlarger.y_filter_shift, read.enlarger.print_exposure) = (-60.0, -87.0, 0.36);
        let found = read_and_print(film(), paper(), &mut read, &data(), &frame, None).unwrap();
        assert!(found.metered && found.found.verdict.found);
        let auto = auto_print(film(), paper(), &read, &data(), &frame, &found.bounds).unwrap();
        assert_eq!(read.enlarger.m_filter_shift, auto.m_filter_shift as f32);
        assert_eq!(read.enlarger.y_filter_shift, auto.y_filter_shift as f32);
        assert_eq!(read.enlarger.print_exposure, auto.print_exposure as f32);
        let mut again = read.clone();
        read_and_print(film(), paper(), &mut again, &data(), &frame, None).unwrap();
        assert_eq!(serde_json::to_string(&again).unwrap(), serde_json::to_string(&read).unwrap(), "reading again changes nothing");
        // Clear film alone: nothing to meter, so the film's neutral print
        // at the exposure it had.
        let converter = portra(&params).film_converter();
        let clear = ImageBuf::from_data(60, 40, converter.forward([0.0; 3]).repeat(2400).iter().map(|v| from_f64(*v)).collect());
        let mut blank = params.clone();
        blank.enlarger.print_exposure = 0.7;
        assert!(!read_and_print(film(), paper(), &mut blank, &data(), &clear, None).unwrap().metered);
        assert!(blank.enlarger.print_exposure == 0.7 && blank.enlarger.m_filter_shift.abs() < 20.0);
    }

    #[test]
    fn a_holder_wider_than_the_picture_doesnt_hide_a_negative() {
        // A 6x6 frame in a wide mask: inside the margin a fifth is holder.
        let params = linear_params();
        let film = load("kodak_portra_400");
        let scan = scanned_negative(&params);
        let (w, h) = (200u32, 120u32);
        let mut held = ImageBuf::new(w, h);
        held.data.iter_mut().for_each(|v| *v = from_f64(1e-5));
        let converter = crate::convert::FilmConverter::new(&film, &params).unwrap();
        let clear = converter.forward([0.0; 3]).map(|v| v * 0.6);
        for y in 6..114 {
            for x in 36..164 {
                // Clear film all round, the picture inside it.
                let p = if (46..154).contains(&x) && (20..100).contains(&y) { scan.get(10 + (x - 46) / 2, (y - 20) / 2) } else { clear.map(from_f64) };
                let i = ((y * w + x) * 3) as usize;
                held.data[i..i + 3].copy_from_slice(&p);
            }
        }
        let found = detect_base(&film, &params, &held, None).unwrap();
        assert!(found.verdict.found && found.looks_negative, "{:?}", found.verdict);
    }

    #[test]
    fn metering_follows_the_frame_inside_its_bounds() {
        let mut params = linear_params();
        params.enlarger.m_filter_shift = 3.0;
        params.enlarger.y_filter_shift = -2.0;
        let meter = |frame: &ImageBuf, bounds: &PictureBounds| {
            meter_print_exposure(load("kodak_portra_400"), load("kodak_portra_endura"), &params, &data(), frame, bounds).unwrap()
        };
        let at = |frame: &ImageBuf| meter(frame, &PictureBounds::default());
        let normal = negative_of(&params, 60, 40, true, greys(0.0));
        let over = negative_of(&params, 60, 40, true, greys(1.0));
        // A stop over: a denser negative, more print exposure, by the
        // corrected share of the stop as the paper sees it.
        let ratio = (at(&over) / at(&normal)).log2();
        assert!(ratio > 0.4 && ratio < 1.2, "{ratio}");
        // Auto meters the same exposure when the frame has no colour.
        let auto = auto(&params, &normal);
        assert!((auto.print_exposure / at(&normal) - 1.0).abs() < 0.03, "{auto:?} {}", at(&normal));
        // Outside the bounds doesn't count: a bright left half is left out.
        let half = negative_of(&params, 60, 40, false, |x, y| greys(if x < 30 { 3.0 } else { 0.0 })(x, y));
        let plain = negative_of(&params, 60, 40, false, greys(0.0));
        let right = PictureBounds::new([0.55, 0.1, 0.95, 0.9]).unwrap();
        assert!((meter(&half, &right) / meter(&plain, &right) - 1.0).abs() < 1e-6);
        assert!(at(&half) > 1.2 * at(&plain));
        assert!(PictureBounds::new([0.6, 0.1, 0.4, 0.9]).is_err());
        assert!(PictureBounds::new([0.0, 0.0, 1.1, 1.0]).is_err());
    }

    #[test]
    fn the_histogram_reads_a_negative_as_the_exposure_that_made_it() {
        let params = linear_params();
        let pipeline = portra(&params);
        // Greys from three stops under to three over, left to right, after
        // a strip of clear film.
        let (w, h) = (70u32, 10u32);
        let scene_stops = |x: u32| -3.0 + 6.0 * (x.max(w / 5) - w / 5) as f64 / (w - w / 5 - 1) as f64;
        let negative = negative_of(&params, w, h, true, |x, _| [MIDGRAY * scene_stops(x).exp2(); 3]);
        let stops = film_stops(&pipeline, &negative);
        assert_eq!(stops.len(), ((w - w / 5) * h) as usize, "the clear film isn't counted");
        for (i, s) in stops.iter().enumerate() {
            let want = scene_stops(w / 5 + i as u32 % (w - w / 5));
            assert!(s.iter().all(|v| (*v as f64 - want).abs() < 0.02), "{i}: {s:?} want {want}");
        }
    }
}
