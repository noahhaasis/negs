//! Highlight reconstruction on the sensor data, before demosaic: darktable's
//! "inpaint opposed" (src/iop/hlreconstruct/opposed.c, by the darktable
//! developers with the G'MIC team; GPLv3 like Negs), its default.
//!
//! A clipped photosite only says the light was at least that bright. Its
//! value is estimated from the two other colours in its 3×3 neighbourhood
//! (the mean of their cube roots, cubed), plus a per-colour chrominance
//! correction learned from the unclipped photosites bordering clipped
//! regions, and never lowered. Unclipped photosites are left exactly as they
//! were. Issue #49: blending whole pixels toward grey after demosaic turned
//! clipped blue lights black and blown colours grey.
//!
//! Where it differs from darktable, each for a reason darktable's pipeline
//! does not have:
//! - The clip level is read off the pile clipped photosites make, where it
//!   is not where the metadata's white level says ([`clip_level`]), and at most a DNG's
//!   `LinearResponseLimit`: darktable leaves a wrong white level to a slider.
//! - Once a second colour of a neighbourhood clips, its colour is no longer
//!   known: a clipped value is only a lower bound, and darktable's estimate,
//!   which takes it as the value, leaves overcast skies peach and fully
//!   clipped areas tinted by the white balance gains. There the estimate
//!   blends, as the second colour nears clipping ([`unknown`]), toward the
//!   colour left known when it is brighter ([`brightest_known`]): neutral,
//!   which every bound allows; neutral at the brightest where all three
//!   clipped.
//! - Clipping is detected before the DNG gain maps (OpcodeList2), the
//!   estimate made after them, in the white-balanced space they and the
//!   white balance define.
//! - The estimate is made in the white balance the user chose; darktable
//!   corrects only the channel means for it ("late correction") and lets the
//!   chrominance correction absorb the difference.
//!
//! The white balance is applied here, before demosaic, as darktable, dcraw
//! and RawTherapee do: demosaicing differences of unbalanced channels drew
//! coloured fringes along every reconstructed edge.

use std::ops::Range;
use std::sync::atomic::{AtomicU8, Ordering};

use rawler::{
    CFA, RawImage,
    imgop::{Dim2, Point, Rect},
    rawimage::{RawImageData, RawPhotometricInterpretation},
};
use rayon::prelude::*;

use crate::{RawWhiteBalance, gain_map::GainMap, white_balance};

/// darktable's clip level for inpaint opposed (`highlights_clip_magics`), as
/// a fraction of the sensor's saturation.
const CLIP: f32 = 0.987;
/// Photosites the chrominance correction learns from are above this
/// fraction of the clip level (darktable's `lo_clips`).
const LEARN_FROM: f32 = 0.2;
/// darktable's least sample counts for a chrominance correction.
const MIN_SAMPLES_CFA: u64 = 100;
const MIN_SAMPLES_LINEAR: u64 = 30;
/// Histogram of the top of the range (white level 1), for [`clip_level`]:
/// bins of 0.001, reaching past the white level, which some metadata puts
/// below the sensor's saturation.
const HIST_FROM: f32 = 0.5;
const HIST_TO: f32 = 1.25;
const HIST_BINS: usize = 750;
/// The pile of clipped photosites, in bins of the histogram smoothed over
/// `SMOOTH` bins either side: at least `SPIKE_MIN` photosites, `SPIKE_RATIO`
/// times the level `SPIKE_BELOW` bins (4 %) lower, with at most a
/// `1 / SPIKE_RATIO` of it from `SPIKE_ABOVE` bins (2 %) higher up (few lie
/// above a clip, some in Lightroom's DNGs), from `SPIKE_FLOOR` up. Resampled and lossy data
/// spread the pile over a percent or more.
const SMOOTH: usize = 3;
const SPIKE_MIN: u32 = 64;
const SPIKE_RATIO: u32 = 4;
const SPIKE_BELOW: usize = 40;
const SPIKE_ABOVE: usize = 20;
const SPIKE_FLOOR: f32 = 0.75;
/// From this fraction of its clip level a second colour counts as clipping
/// ([`unknown`]).
const UNKNOWN_FROM: f32 = 0.9;
/// Rows per strip of the analysis passes (even: the scaling works in pairs).
const STRIP: usize = 64;
/// Rows reconstructed at a time: only the row above a band is copied.
const BAND: usize = 32;
const LINEAR_RESPONSE_LIMIT: u16 = 50734;

/// What one RAW needs to reconstruct its highlights and balance its
/// channels, the same for every path that develops it (whole frame, bands,
/// tiles): the analysis reads the whole sensor once.
pub(crate) struct Highlights {
    wb: [f32; 4],
    /// Scaled sensor level (white level 1) from which a photosite (or a
    /// linear pixel's channel) counts as clipped, per colour.
    clip: [f32; 3],
    kind: Kind,
    recon: Option<Recon>,
}

enum Kind {
    /// A 2×2 Bayer or 6×6 X-Trans RGB mosaic; `area` is where it is scaled
    /// and developed (the active area).
    Cfa { cfa: CFA, area: Rect },
    /// Three channels a pixel (linear DNG); `area` is the default crop.
    Linear { area: Rect },
    /// Monochrome, four-colour and other sensors: balanced by `calibrate`.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Recon {
    chroma: [f32; 3],
    /// The clip level in the white-balanced space, per colour.
    white: [f32; 3],
    /// darktable's late correction: what makes the user's white neutral in
    /// the balanced camera space, per colour.
    correction: [f32; 3],
}

/// Which photosites of a strip were clipped before the gain maps.
pub(crate) struct Clipped {
    y0: usize,
    width: usize,
    bits: Vec<u64>,
}

impl Clipped {
    fn new(y0: usize, rows: usize, width: usize) -> Self {
        Self { y0, width, bits: vec![0; (rows * width).div_ceil(64)] }
    }

    #[inline]
    fn get(&self, y: usize, x: usize) -> bool {
        let i = (y - self.y0) * self.width + x;
        self.bits[i / 64] >> (i % 64) & 1 == 1
    }
}

impl Highlights {
    /// Analyse `raw`: unscaled, its white balance prepared
    /// (`white_balance::prepare`).
    pub(crate) fn new(raw: &RawImage, settings: RawWhiteBalance, gain_maps: &[GainMap]) -> Self {
        let wb = raw.wb_coeffs.map(|v| if v.is_finite() && v > 0.0 { v } else { 1.0 });
        let kind = kind(raw);
        let mut hl = Self { wb, clip: [CLIP; 3], kind, recon: None };
        let (area, linear) = match &hl.kind {
            Kind::Cfa { area, .. } => (*area, false),
            Kind::Linear { area } => (*area, true),
            Kind::Other => return hl,
        };
        if area.d.w == 0 || area.d.h == 0 {
            return hl;
        }
        let (hist, max) = hl.histogram(raw, area);
        let limit = linear_response_limit(raw);
        // A colour's own spike, else one the colours show together (one may
        // clip too rarely to show it alone).
        let mut all = [0u32; HIST_BINS];
        for h in &hist {
            for (a, b) in all.iter_mut().zip(h) {
                *a += b;
            }
        }
        let shared = clip_level(&all);
        for c in 0..3 {
            hl.clip[c] = clip_level(&hist[c]).or(shared).unwrap_or(CLIP).min(limit);
        }
        // Fuji's rotated SuperCCD mosaic is not a 3×3 neighbourhood away from
        // its edges: balanced only.
        let anything_clipped = (0..3).any(|c| max[c] >= hl.clip[c]);
        if !anything_clipped || raw.fuji_rotation_width.is_some() {
            return hl;
        }
        let correction = correction(raw, settings);
        let mask = dilate(&hl.mask(raw, area), area.d.w.div_ceil(3), area.d.h.div_ceil(3));
        let chroma = hl.chroma(raw, area, gain_maps, &mask, correction);
        let min = if linear { MIN_SAMPLES_LINEAR } else { MIN_SAMPLES_CFA };
        let chroma = std::array::from_fn(|c| if chroma.1[c] > min { (chroma.0[c] / chroma.1[c] as f64) as f32 } else { 0.0 });
        let white = std::array::from_fn(|c| hl.clip[c] * hl.wb[c]);
        hl.recon = Some(Recon { chroma, white, correction });
        hl
    }

    /// Prepare scaled mosaic rows `y0..` (full sensor width) for demosaic:
    /// apply the gain maps (`gain`), the white balance and, for the rows in
    /// `rows` and columns in `cols`, the reconstruction. The window of a
    /// reconstructed photosite reaches one row and column further (within
    /// the area), so those must be loaded and gained.
    pub(crate) fn develop_cfa(
        &self,
        data: &mut [f32],
        width: usize,
        y0: usize,
        rows: Range<usize>,
        cols: Range<usize>,
        gain: impl FnOnce(&mut [f32]),
    ) {
        let Kind::Cfa { cfa, area } = &self.kind else {
            gain(data);
            return;
        };
        let height = data.len() / width;
        let clipped = self.recon.map(|_| self.clipped_cfa(cfa, data, width, y0));
        gain(data);
        data.par_chunks_exact_mut(width).enumerate().for_each(|(i, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                *v *= self.wb[cfa.color_at(y0 + i, x).min(3)];
            }
        });
        if let (Some(recon), Some(clipped)) = (self.recon, clipped) {
            let rows = rows.start.max(area.p.y).max(y0)..rows.end.min(area.p.y + area.d.h).min(y0 + height);
            let cols = cols.start.max(area.p.x)..cols.end.min(area.p.x + area.d.w);
            reconstruct_cfa(data, width, y0, cfa, *area, &clipped, recon, rows, cols);
        }
    }

    /// True when highlight reconstruction will run (which depends on the chosen
    /// white balance temperature/tint via [`correction`]).
    pub(crate) fn has_reconstruction(&self) -> bool {
        self.recon.is_some()
    }

    /// The learned chrominance correction, when anything is reconstructed.
    #[cfg(test)]
    pub(crate) fn learned_chroma(&self) -> Option<[f32; 3]> {
        self.recon.map(|r| r.chroma)
    }

    /// Which photosites of scaled mosaic rows `y0..` reach the clip level.
    fn clipped_cfa(&self, cfa: &CFA, data: &[f32], width: usize, y0: usize) -> Clipped {
        let mut clipped = Clipped::new(y0, data.len() / width, width);
        clipped.bits.par_iter_mut().enumerate().for_each(|(word, bits)| {
            for i in word * 64..(word * 64 + 64).min(data.len()) {
                if data[i] >= self.clip[cfa.color_at(y0 + i / width, i % width).min(2)] {
                    *bits |= 1 << (i % 64);
                }
            }
        });
        clipped
    }

    /// Prepare scaled linear pixels (three channels each): gain maps (`gain`),
    /// white balance, reconstruction.
    pub(crate) fn develop_linear(&self, flat: &mut [f32], gain: impl FnOnce(&mut [f32])) {
        let Kind::Linear { .. } = self.kind else {
            gain(flat);
            return;
        };
        let clipped: Option<Vec<u8>> = self.recon.map(|_| {
            flat.par_chunks_exact(3)
                .map(|p| (0..3).fold(0u8, |m, c| m | (((p[c] >= self.clip[c]) as u8) << c)))
                .collect()
        });
        gain(flat);
        flat.par_chunks_exact_mut(3).for_each(|p| {
            for c in 0..3 {
                p[c] *= self.wb[c];
            }
        });
        if let (Some(recon), Some(clipped)) = (self.recon, clipped) {
            flat.par_chunks_exact_mut(3).zip(clipped.par_iter()).for_each(|(p, &m)| {
                if m != 0 {
                    let px = [p[0], p[1], p[2]];
                    for c in 0..3 {
                        if m >> c & 1 == 1 {
                            p[c] = linear_estimate(px, c, m, recon);
                        }
                    }
                }
            });
        }
    }

    /// The whole frame, scaled (`apply_scaling`), in place, with its
    /// pre-demosaic gain maps (as `gain_map::apply_full`) when `pre_gain`.
    pub(crate) fn develop_full(&self, raw: &mut RawImage, gain_maps: &[GainMap], pre_gain: bool) {
        if let Kind::Other = self.kind {
            if pre_gain {
                crate::gain_map::apply_full(gain_maps, raw);
            }
            return;
        }
        let (width, height) = (raw.width, raw.height);
        let active = crate::gain_map::active_rect(raw);
        let RawImageData::Float(data) = &mut raw.data else {
            return;
        };
        let maps = if pre_gain { gain_maps } else { &[] };
        match &self.kind {
            Kind::Cfa { area, .. } => {
                self.develop_cfa(data, width, 0, 0..height, area.p.x..area.p.x + area.d.w, |d| {
                    crate::gain_map::apply_cfa_strip(maps, d, width, 0, height, 0, width, active);
                });
            }
            Kind::Linear { .. } => {
                self.develop_linear(data, |d| crate::gain_map::apply_rgb_rect(maps, d, 0, 0, width, height, active));
            }
            Kind::Other => {}
        }
    }

    /// Per colour, a histogram of the top of the scaled range and the most.
    fn histogram(&self, raw: &RawImage, area: Rect) -> ([[u32; HIST_BINS]; 3], [f32; 3]) {
        let empty = || ([[0u32; HIST_BINS]; 3], [0.0f32; 3]);
        let bin = |v: f32| (((v - HIST_FROM) / (HIST_TO - HIST_FROM) * HIST_BINS as f32) as usize).min(HIST_BINS - 1);
        strips(&self.kind, area)
            .into_par_iter()
            .map(|(y0, y1)| {
                let (mut hist, mut max) = empty();
                let data = scaled_rows(raw, &self.kind, y0, y1);
                self.each_value(&data, raw.width, area, y0, y0..y1, |_, _, c, v| {
                    max[c] = max[c].max(v);
                    if v >= HIST_FROM {
                        hist[c][bin(v)] += 1;
                    }
                });
                (hist, max)
            })
            .reduce(empty, |(mut h, mut m), (h2, m2)| {
                for c in 0..3 {
                    for (a, b) in h[c].iter_mut().zip(h2[c]) {
                        *a += b;
                    }
                    m[c] = m[c].max(m2[c]);
                }
                (h, m)
            })
    }

    /// Per 3×3 superpixel of the area, a bit per colour that clipped in it.
    fn mask(&self, raw: &RawImage, area: Rect) -> Vec<u8> {
        let mw = area.d.w.div_ceil(3);
        let mask: Vec<AtomicU8> = (0..mw * area.d.h.div_ceil(3)).map(|_| AtomicU8::new(0)).collect();
        strips(&self.kind, area).into_par_iter().for_each(|(y0, y1)| {
            let data = scaled_rows(raw, &self.kind, y0, y1);
            self.each_value(&data, raw.width, area, y0, y0..y1, |y, x, c, v| {
                if v >= self.clip[c] {
                    let m = (y - area.p.y) / 3 * mw + (x - area.p.x) / 3;
                    mask[m].fetch_or(1 << c, Ordering::Relaxed);
                }
            });
        });
        mask.into_iter().map(AtomicU8::into_inner).collect()
    }

    /// darktable's chrominance correction, as (sum, count) per colour: the
    /// mean difference between unclipped photosites near clipped ones and
    /// their estimate. Summed per row, then in order, so every path gets
    /// the same value.
    fn chroma(&self, raw: &RawImage, area: Rect, gain_maps: &[GainMap], mask: &[u8], correction: [f32; 3]) -> ([f64; 3], [u64; 3]) {
        let mw = area.d.w.div_ceil(3);
        let rows: Vec<([f64; 3], [u64; 3])> = strips(&self.kind, area)
            .into_par_iter()
            .flat_map_iter(|(y0, y1)| {
                let my = (y0.max(area.p.y) - area.p.y) / 3..(y1 - area.p.y).div_ceil(3);
                let near = mask[my.start * mw..(my.end * mw).min(mask.len())].iter().any(|&m| m != 0);
                let mut sums = Vec::new();
                if !near {
                    return sums.into_iter();
                }
                match &self.kind {
                    Kind::Cfa { cfa, .. } => {
                        // One more row each side for the window.
                        let ly0 = y0.saturating_sub(2);
                        let ly1 = (y1 + 2).min(raw.height);
                        let mut data = scaled_rows(raw, &self.kind, ly0, ly1);
                        let active = crate::gain_map::active_rect(raw);
                        let clipped = self.clipped_cfa(cfa, &data, raw.width, ly0);
                        if !gain_maps.is_empty() {
                            crate::gain_map::apply_cfa_strip(gain_maps, &mut data, raw.width, ly0, ly1, active.p.x, active.p.x + active.d.w, active);
                        }
                        for (i, row) in data.chunks_exact_mut(raw.width).enumerate() {
                            for (x, v) in row.iter_mut().enumerate() {
                                *v *= self.wb[cfa.color_at(ly0 + i, x).min(3)];
                            }
                        }
                        let width = raw.width;
                        sums = (y0.max(area.p.y)..y1.min(area.p.y + area.d.h))
                            .into_par_iter()
                            .map(|y| {
                                let mut s = ([0.0f64; 3], [0u64; 3]);
                                for x in area.p.x..area.p.x + area.d.w {
                                    let c = cfa.color_at(y, x).min(2);
                                    let m = (y - area.p.y) / 3 * mw + (x - area.p.x) / 3;
                                    let v = data[(y - ly0) * width + x];
                                    if mask[m] >> c & 1 == 0 || clipped.get(y, x) || v <= LEARN_FROM * self.clip[c] * self.wb[c] {
                                        continue;
                                    }
                                    let w = window(|yy| &data[(yy - ly0) * width..(yy - ly0 + 1) * width], ly0..ly1, cfa, area, &clipped, y, x);
                                    s.0[c] += f64::from(v - w.reference(c, correction));
                                    s.1[c] += 1;
                                }
                                s
                            })
                            .collect();
                    }
                    Kind::Linear { .. } => {
                        let mut flat = scaled_rows(raw, &self.kind, y0, y1);
                        let clipped: Vec<u8> = flat
                            .chunks_exact(3)
                            .map(|p| (0..3).fold(0u8, |m, c| m | (((p[c] >= self.clip[c]) as u8) << c)))
                            .collect();
                        if !gain_maps.is_empty() {
                            let active = crate::gain_map::active_rect(raw);
                            crate::gain_map::apply_rgb_rect(gain_maps, &mut flat, area.p.x, y0, area.d.w, y1 - y0, active);
                        }
                        for p in flat.chunks_exact_mut(3) {
                            for c in 0..3 {
                                p[c] *= self.wb[c];
                            }
                        }
                        for (i, row) in flat.chunks_exact(area.d.w * 3).enumerate() {
                            let y = y0 + i;
                            let mut s = ([0.0f64; 3], [0u64; 3]);
                            for (j, p) in row.chunks_exact(3).enumerate() {
                                let m = (y - area.p.y) / 3 * mw + j / 3;
                                let px = [p[0], p[1], p[2]];
                                for c in 0..3 {
                                    if mask[m] >> c & 1 == 0 || clipped[i * area.d.w + j] >> c & 1 == 1 || px[c] <= LEARN_FROM * self.clip[c] * self.wb[c] {
                                        continue;
                                    }
                                    s.0[c] += f64::from(px[c] - linear_reference(px, c, correction));
                                    s.1[c] += 1;
                                }
                            }
                            sums.push(s);
                        }
                    }
                    Kind::Other => {}
                }
                sums.into_iter()
            })
            .collect();
        rows.into_iter().fold(([0.0; 3], [0; 3]), |(mut s, mut n), (s2, n2)| {
            for c in 0..3 {
                s[c] += s2[c];
                n[c] += n2[c];
            }
            (s, n)
        })
    }

    /// Calls `f(y, x, colour, value)` for each scaled value of the area in
    /// `rows`, from `data` (rows from `y0`, as [`scaled_rows`] gives them;
    /// a mosaic's rows `width` long).
    fn each_value(&self, data: &[f32], width: usize, area: Rect, y0: usize, rows: Range<usize>, mut f: impl FnMut(usize, usize, usize, f32)) {
        let rows = rows.start.max(area.p.y)..rows.end.min(area.p.y + area.d.h);
        match &self.kind {
            Kind::Cfa { cfa, .. } => {
                for y in rows {
                    let row = &data[(y - y0) * width..(y - y0 + 1) * width];
                    for x in area.p.x..area.p.x + area.d.w {
                        f(y, x, cfa.color_at(y, x).min(2), row[x]);
                    }
                }
            }
            Kind::Linear { .. } => {
                for y in rows {
                    let row = &data[(y - y0) * area.d.w * 3..(y - y0 + 1) * area.d.w * 3];
                    for (j, p) in row.chunks_exact(3).enumerate() {
                        for c in 0..3 {
                            f(y, area.p.x + j, c, p[c]);
                        }
                    }
                }
            }
            Kind::Other => {}
        }
    }
}

fn kind(raw: &RawImage) -> Kind {
    use rawler::imgop::sensor::SensorType;
    match &raw.photometric {
        RawPhotometricInterpretation::Cfa(config)
            if raw.cpp == 1
                && config.cfa.is_rgb()
                && matches!(config.sensor, SensorType::Bayer | SensorType::Xtrans)
                && data_len(raw) == raw.width * raw.height =>
        {
            let sensor = Rect::new(Point::new(0, 0), raw.dim());
            Kind::Cfa { cfa: config.cfa.clone(), area: intersect(crate::gain_map::active_rect(raw), sensor) }
        }
        RawPhotometricInterpretation::LinearRaw if raw.cpp == 3 && data_len(raw) == raw.width * raw.height * 3 => {
            let sensor = Rect::new(Point::new(0, 0), raw.dim());
            Kind::Linear { area: intersect(raw.crop_area.or(raw.active_area).unwrap_or(sensor), sensor) }
        }
        _ => Kind::Other,
    }
}

fn data_len(raw: &RawImage) -> usize {
    match &raw.data {
        RawImageData::Integer(v) => v.len(),
        RawImageData::Float(v) => v.len(),
    }
}

fn intersect(a: Rect, b: Rect) -> Rect {
    let x0 = a.p.x.max(b.p.x);
    let y0 = a.p.y.max(b.p.y);
    let x1 = (a.p.x + a.d.w).min(b.p.x + b.d.w).max(x0);
    let y1 = (a.p.y + a.d.h).min(b.p.y + b.d.h).max(y0);
    Rect::new(Point::new(x0, y0), Dim2::new(x1 - x0, y1 - y0))
}

/// Strips of the area's rows; a mosaic's start on even rows (rawler scales
/// row pairs).
fn strips(kind: &Kind, area: Rect) -> Vec<(usize, usize)> {
    let (start, end) = (area.p.y, area.p.y + area.d.h);
    let start = if matches!(kind, Kind::Cfa { .. }) { start & !1 } else { start };
    (start..end).step_by(STRIP).map(|y| (y, (y + STRIP).min(end))).collect()
}

/// Rows `y0..y1` scaled as rawler scales them: a mosaic's full sensor width
/// (`y0` even), a linear image's area columns.
fn scaled_rows(raw: &RawImage, kind: &Kind, y0: usize, y1: usize) -> Vec<f32> {
    match kind {
        Kind::Cfa { .. } => {
            let range = y0 * raw.width..y1 * raw.width;
            let mut data: Vec<f32> = match &raw.data {
                RawImageData::Integer(d) => d[range].iter().map(|&v| v as f32).collect(),
                RawImageData::Float(d) => d[range].to_vec(),
            };
            let (black, white) = (raw.blacklevel.as_bayer_array(), raw.whitelevel.as_bayer_array());
            rawler::imgop::raw::correct_blacklevel_cfa(&mut data, raw.width, y1 - y0, &black, &white);
            data
        }
        Kind::Linear { area } => {
            let mut flat = Vec::with_capacity((y1 - y0) * area.d.w * 3);
            for y in y0..y1 {
                let start = (y * raw.width + area.p.x) * 3;
                match &raw.data {
                    RawImageData::Integer(d) => flat.extend(d[start..start + area.d.w * 3].iter().map(|&v| v as f32)),
                    RawImageData::Float(d) => flat.extend_from_slice(&d[start..start + area.d.w * 3]),
                }
            }
            rawler::imgop::raw::correct_blacklevel(&mut flat, &raw.blacklevel.as_vec(), &raw.whitelevel.as_vec());
            flat
        }
        Kind::Other => Vec::new(),
    }
}

/// Where photosites count as clipped (white level 1), from a histogram of
/// the top of the range, when it shows the pile clipped photosites make
/// (darktable's margin below its peak, and at least its spread): the white
/// level in the metadata is often not the sensor's saturation. LibRaw's
/// nominal level for many Nikons is 3 % above it, rawler's for the Z 6 6 %
/// below, and Lightroom's lossy DNGs clip at 0.97, spread by resampling.
fn clip_level(hist: &[u32; HIST_BINS]) -> Option<f32> {
    let width = (HIST_TO - HIST_FROM) / HIST_BINS as f32;
    let floor = ((SPIKE_FLOOR - HIST_FROM) / width) as usize;
    let smooth: Vec<u32> = (0..HIST_BINS)
        .map(|b| hist[b.saturating_sub(SMOOTH)..=(b + SMOOTH).min(HIST_BINS - 1)].iter().sum())
        .collect();
    let peak = (floor..HIST_BINS).max_by_key(|&b| (smooth[b], b))?;
    let base = smooth[peak.checked_sub(SPIKE_BELOW)?];
    let above: u32 = hist[(peak + SPIKE_ABOVE).min(HIST_BINS)..].iter().sum();
    if smooth[peak] < SPIKE_MIN || smooth[peak] < SPIKE_RATIO.saturating_mul(base) || above.saturating_mul(SPIKE_RATIO) > smooth[peak] {
        return None;
    }
    // The pile's lower edge: where it falls to a quarter of the way down
    // (smoothing moved it `SMOOTH` bins lower).
    let quarter = base + (smooth[peak] - base) / 4;
    let mut low = peak;
    while low > floor && smooth[low - 1] > quarter {
        low -= 1;
    }
    let low = (low + SMOOTH).min(peak);
    // Saturation: the fullest bin of the pile.
    let top = (peak.saturating_sub(SMOOTH)..=(peak + SMOOTH).min(HIST_BINS - 1)).max_by_key(|&b| (hist[b], b))?;
    let saturation = HIST_FROM + (top + 1) as f32 * width;
    Some((CLIP * saturation).min(HIST_FROM + low as f32 * width))
}

/// A DNG's LinearResponseLimit: the part of the range (white level 1) above
/// which its sensor may not be linear, and so the colours not right.
/// Unbounded without one, at 1 (the default) and where Adobe's DNG SDK takes
/// it for invalid.
fn linear_response_limit(raw: &RawImage) -> f32 {
    raw.dng_tags
        .get(&LINEAR_RESPONSE_LIMIT)
        .and_then(|v| v.get_f32(0).ok().flatten())
        .filter(|v| (0.5..1.0).contains(v))
        .unwrap_or(f32::INFINITY)
}

/// darktable's late correction for the user's white balance: the balanced
/// camera value of what ends up neutral, inverted, green 1. As shot and
/// daylight balance fully in camera space (all ones); tungsten and custom
/// are finished in sRGB by `white_balance::finish`.
fn correction(raw: &RawImage, settings: RawWhiteBalance) -> [f32; 3] {
    let Some(adjust) = white_balance::adjustment_inverse(settings) else {
        return [1.0; 3];
    };
    let (rgb2cam, _) = crate::camera_matrices(raw);
    let srgb = adjust.map(|row| row.iter().sum::<f64>());
    let b: [f64; 3] = std::array::from_fn(|c| (0..3).map(|i| f64::from(rgb2cam[c][i]) * srgb[i]).sum());
    let correction = [b[1] / b[0], 1.0, b[1] / b[2]].map(|v| v as f32);
    if correction.iter().all(|v| v.is_finite() && *v > 0.0) { correction } else { [1.0; 3] }
}

/// darktable's dilation of the clipped superpixels: 7×7 without its corners,
/// which is five rows of seven and one of five above and below.
fn dilate(mask: &[u8], mw: usize, mh: usize) -> Vec<u8> {
    let mut out = vec![0u8; mask.len()];
    if mw == 0 {
        return out;
    }
    let or = |to: &mut [u8], from: &[u8]| to.iter_mut().zip(from).for_each(|(a, b)| *a |= b);
    let across = |reach: usize| {
        let mut wide = mask.to_vec();
        wide.par_chunks_exact_mut(mw).zip(mask.par_chunks_exact(mw)).for_each(|(wide, row)| {
            for d in 1..=reach.min(mw - 1) {
                or(&mut wide[d..], row);
                or(wide, &row[d..]);
            }
        });
        wide
    };
    let (five, seven) = (across(2), across(3));
    out.par_chunks_exact_mut(mw).enumerate().for_each(|(y, row)| {
        for yy in y.saturating_sub(3)..(y + 4).min(mh) {
            let wide = if yy.abs_diff(y) == 3 { &five } else { &seven };
            or(row, &wide[yy * mw..(yy + 1) * mw]);
        }
    });
    out
}

/// A photosite's 3×3 neighbourhood (within the area): per colour, the sum,
/// count and whether any clipped, and the brightest value.
struct Window {
    sum: [f32; 3],
    count: [u32; 3],
    /// The brightest value per colour.
    peak: [f32; 3],
    clipped: u8,
    max: f32,
}

impl Window {
    /// darktable's reference for colour `c`: the mean of the other two
    /// colours' cube roots, cubed, in the user's white balance
    /// (`correction`).
    fn reference(&self, c: usize, correction: [f32; 3]) -> f32 {
        let root = |k: usize| {
            if self.count[k] == 0 { 0.0 } else { (correction[k] * self.sum[k] / self.count[k] as f32).cbrt() }
        };
        let mean = 0.5 * (root((c + 1) % 3) + root((c + 2) % 3));
        mean * mean * mean / correction[c]
    }

    /// The estimate of a clipped photosite of colour `c`: its reference plus
    /// the chrominance correction, blending toward the brightest value as
    /// the neighbourhood's colour becomes unknown.
    fn estimate(&self, c: usize, recon: Recon) -> f32 {
        let u = unknown(self.clipped, self.peak, recon.white);
        if self.clipped == 0b111 {
            return self.max;
        }
        let known = self.reference(c, recon.correction) + recon.chroma[c];
        known + (brightest_known(self.clipped, self.peak).max(known) - known) * u
    }
}

/// The 3×3 window of `(y, x)` within the area and the loaded rows, each row
/// (full sensor width) from `row`.
#[inline]
fn window<'a>(row: impl Fn(usize) -> &'a [f32], loaded: Range<usize>, cfa: &CFA, area: Rect, clipped: &Clipped, y: usize, x: usize) -> Window {
    let mut w = Window { sum: [0.0; 3], count: [0; 3], peak: [0.0; 3], clipped: 0, max: 0.0 };
    let ys = y.saturating_sub(1).max(area.p.y).max(loaded.start)..=(y + 1).min(area.p.y + area.d.h - 1).min(loaded.end - 1);
    let xs = x.saturating_sub(1).max(area.p.x)..=(x + 1).min(area.p.x + area.d.w - 1);
    for yy in ys {
        let r = row(yy);
        for xx in xs.clone() {
            let c = cfa.color_at(yy, xx).min(2);
            let v = r[xx].max(0.0);
            w.sum[c] += v;
            w.count[c] += 1;
            w.peak[c] = w.peak[c].max(v);
            w.max = w.max.max(v);
            if clipped.get(yy, xx) {
                w.clipped |= 1 << c;
            }
        }
    }
    w
}

/// Reconstructs the clipped photosites of `rows` × `cols` in place, a band
/// of rows at a time, every estimate from the values before any changed
/// (the row above a band is read from a copy).
#[allow(clippy::too_many_arguments)]
fn reconstruct_cfa(data: &mut [f32], width: usize, y0: usize, cfa: &CFA, area: Rect, clipped: &Clipped, recon: Recon, rows: Range<usize>, cols: Range<usize>) {
    if rows.is_empty() || cols.is_empty() {
        return;
    }
    let loaded = y0..y0 + data.len() / width;
    let mut above: Option<(usize, Vec<f32>)> = None;
    let mut start = rows.start;
    while start < rows.end {
        let end = (start + BAND).min(rows.end);
        let changes: Vec<Vec<(usize, f32)>> = {
            let (data, above) = (&*data, &above);
            let row = |yy: usize| -> &[f32] {
                match above {
                    Some((ay, copy)) if *ay == yy => copy,
                    _ => &data[(yy - y0) * width..(yy - y0 + 1) * width],
                }
            };
            (start..end)
                .into_par_iter()
                .map(|y| {
                    cols.clone()
                        .filter(|&x| clipped.get(y, x))
                        .map(|x| {
                            let w = window(row, loaded.clone(), cfa, area, clipped, y, x);
                            let v = data[(y - y0) * width + x];
                            (x, v.max(w.estimate(cfa.color_at(y, x).min(2), recon)))
                        })
                        .collect()
                })
                .collect()
        };
        above = Some((end - 1, data[(end - 1 - y0) * width..(end - y0) * width].to_vec()));
        for (y, row) in (start..end).zip(changes) {
            for (x, v) in row {
                data[(y - y0) * width + x] = v;
            }
        }
        start = end;
    }
}

/// How unknown a neighbourhood's colour is, 0 to 1: how far its second
/// colour to clip has (a clipped colour fully; otherwise from
/// [`UNKNOWN_FROM`] of its clip level, smoothly). One clipped colour leaves
/// the colour known from the other two.
fn unknown(clipped: u8, peak: [f32; 3], white: [f32; 3]) -> f32 {
    let s: [f32; 3] = std::array::from_fn(|k| {
        if clipped >> k & 1 == 1 {
            return 1.0;
        }
        let x = ((peak[k] / white[k] - UNKNOWN_FROM) / (1.0 - UNKNOWN_FROM)).clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    });
    let (hi, lo) = (s[0].max(s[1]), s[0].min(s[1]));
    // The second largest of the three.
    s[2].clamp(lo, hi)
}

/// The brightest value of the colours not clipped: what an unknown colour
/// can turn neutral at without contradicting it, as long as it is above
/// the estimate (a dimmer known colour, as a blue sky's red, says the
/// colour is not neutral; darktable's estimate stays).
fn brightest_known(clipped: u8, peak: [f32; 3]) -> f32 {
    (0..3).filter(|k| clipped >> k & 1 == 0).map(|k| peak[k]).fold(0.0, f32::max)
}

/// darktable's linear reference for channel `c` of a pixel: its other two
/// channels' mean cube root, cubed.
fn linear_reference(p: [f32; 3], c: usize, correction: [f32; 3]) -> f32 {
    let root = |k: usize| (correction[k] * p[k].max(0.0)).cbrt();
    let mean = 0.5 * (root((c + 1) % 3) + root((c + 2) % 3));
    mean * mean * mean / correction[c]
}

/// The estimate of clipped channel `c` of a linear pixel (`clipped`: a bit
/// per clipped channel), as [`Window::estimate`], never lower.
fn linear_estimate(p: [f32; 3], c: usize, clipped: u8, recon: Recon) -> f32 {
    let v = p[c].max(0.0);
    let p = p.map(|x| x.max(0.0));
    if clipped == 0b111 {
        return v.max(p[0].max(p[1]).max(p[2]));
    }
    let u = unknown(clipped, p, recon.white);
    let known = linear_reference(p, c, recon.correction) + recon.chroma[c];
    v.max(known + (brightest_known(clipped, p).max(known) - known) * u)
}

#[cfg(test)]
mod tests;
