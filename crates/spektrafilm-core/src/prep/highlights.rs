//! Highlights: a tone curve in stops above mid grey, read off a smoothed map
//! of the scene's regions and applied as one gain on all three channels.
//!
//! Replaces Resolve's tone table for both negative and positive values.
//! Resolve's table pinned its curve to 1 at the end of its range (+4.5 stops
//! over mid grey) and extrapolated past it linearly: negative values steepened
//! into a hard-edged white shape (pixls.us, Negs thread #220), and positive
//! values flattened to a slope below 1 and *darkened* bright HDR highlights
//! above +4.5 stops while lifting midtones and shadows. Zero is an exact
//! bypass.
//!
//! The aim is the tone equaliser's (darktable's `toneequal.c`, Greycard's
//! guide plane): each pixel's gain is the curve's at its region's reading, so
//! within a region the gain is one value and texture keeps its contrast. Their
//! guided filter lets a region's gain spread a few tenths of a stop past its
//! edge, so the regions here come from a bilateral grid instead (Chen, Paris
//! and Durand 2007): the log luminance is gathered into 64 cells along the
//! long edge and quarter-stop steps of brightness, and a pixel only shares a
//! region with pixels near it in both. An edge's in-between pixels, too few to
//! be a region, take the curve at their own reading, and each place's curve is
//! made to rise, so no edge grows a halo, a light line or a flat grey band.
//! What each of these steps buys over the published grids is measured in
//! `highlights/ablation.rs`.
//!
//! Negative Highlights use a soft-knee shoulder `g - a·ramp(g - knee)` whose
//! slope stays in `[1 - a, 1]`: it never turns back, never steepens, and never
//! flattens into a ceiling, so whatever the film is given still has some
//! contrast for its own shoulder to roll off. Positive Highlights use a
//! C¹-smooth bounded lift `g + b·(1 - (1 + u/s)·e^(-u/s))` whose slope stays
//! in `[1, 1 + b/(e·s)]` and returns to 1 for bright speculars: zero change at
//! and below mid grey, never darkens HDR highlights, and never explodes bright
//! speculars. Readings are in stops over mid grey after both exposures, so
//! raising exposure moves a sky further into the curve.

use rayon::prelude::*;
use spektrafilm_math::{
    colorspace::mat3_vec_f64,
    precision::{Scalar, from_f64, to_f64},
};

/// The scene's mid grey, the reference of the readings.
const MID_GREY: f64 = 0.184;
/// The floor of a reading, in stops under mid grey: below any sensor's
/// noise, and without it a black pixel would drag its cell down without
/// bound.
const FLOOR: f32 = -12.0;
/// Where the shoulder starts, in stops over mid grey.
const KNEE: f64 = 0.0;
/// How gradually it starts: the stops over the knee in which its slope
/// falls most of the way to its least.
const SOFTNESS: f64 = 1.0;
/// How much of the slope over the knee the slider's full negative travel
/// takes away; what is left, 0.15, keeps contrast in the brightest regions.
const MAX_COMPRESSION: f64 = 0.85;
/// The slider's full negative travel.
const TRAVEL: f64 = 180.0;
/// The most a bright region is lifted at the slider's full positive travel,
/// in stops. Bounded, so speculars far above mid grey do not explode.
const MAX_LIFT: f64 = 1.5;
/// The slider's full positive travel.
const LIFT_TRAVEL: f64 = 100.0;

/// The highlight curve for one non-zero Highlights value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Shoulder {
    Compress(f64),
    Lift(f64),
}

impl Shoulder {
    /// `None` for zero (exact bypass).
    pub(super) fn new(highlights: f32) -> Option<Self> {
        if highlights < 0.0 {
            Some(Self::Compress(
                MAX_COMPRESSION * (-highlights as f64 / TRAVEL).min(1.0),
            ))
        } else if highlights > 0.0 {
            Some(Self::Lift(
                MAX_LIFT * (highlights as f64 / LIFT_TRAVEL).min(1.0),
            ))
        } else {
            None
        }
    }

    /// The curve's least slope anywhere on the real line.
    pub(super) fn least_slope(&self) -> f64 {
        match *self {
            Self::Compress(compression) => 1.0 - compression,
            // Lift's derivative S'(u) = lift · (u/s²) · e^(-u/s) >= 0,
            // so g + S(g) has slope >= 1 everywhere.
            Self::Lift(_) => 1.0,
        }
    }

    /// The stops to add to a region reading `g` stops over mid grey:
    /// zero up to the knee and C¹-continuous across it (`S(0) = S'(0) = 0`).
    ///
    /// - Negative (`Compress`): `S(g) = -a · (u - s·(1 - e^(-u/s)))`, whose
    ///   reading slope falls smoothly from 1 to `1 - a`.
    /// - Positive (`Lift`): `S(g) = +b · (1 - (1 + u/s)·e^(-u/s))`, bounded
    ///   above by `+b`, whose reading slope rises smoothly from 1 to
    ///   `1 + b/(e·s)` at `u = s` and returns to 1 for bright speculars.
    pub(super) fn stops(&self, g: f64) -> f64 {
        let u = g - KNEE;
        if u <= 0.0 {
            return 0.0;
        }
        let t = u / SOFTNESS;
        match *self {
            Self::Compress(compression) => {
                let ramp = u + SOFTNESS * (-t).exp_m1();
                -compression * ramp
            }
            Self::Lift(lift) => {
                let e = (-t).exp();
                lift * (-(-t).exp_m1() - t * e)
            }
        }
    }
}

/// Converts linear RGB in the input space into Rec. 709 primaries to measure
/// brightness with darktable's RGB power norm. Skips the matrix when the input
/// space is already Rec. 709 / sRGB.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reader {
    to709: [[f64; 3]; 3],
    same_space: bool,
}

impl Reader {
    pub(super) fn new(to709: [[f64; 3]; 3], same_space: bool) -> Self {
        Self { to709, same_space }
    }

    /// A pixel's reading: log₂ of its Rec. 709 RGB power norm
    /// `(R³ + G³ + B³) / (R² + G² + B²)` in stops over mid grey, floored.
    ///
    /// Evaluated in Rec. 709 primaries so the non-linear norm agrees across
    /// input colour spaces (sRGB, ProPhoto, P3, ACES, DWG). Negative channels
    /// clamp to zero before the norm, keeping degree-1 homogeneity
    /// (`f(k·rgb) = k·f(rgb)` for `k > 0`) so a uniform RGB gain `2^δ̂` still
    /// shifts every pixel's reading by exactly `δ̂`.
    #[inline]
    pub(super) fn reading(&self, rgb: [f64; 3]) -> f32 {
        if !rgb[0].is_finite() || !rgb[1].is_finite() || !rgb[2].is_finite() {
            return f32::NAN;
        }
        let rgb = if self.same_space {
            rgb
        } else {
            mat3_vec_f64(&self.to709, rgb)
        };
        let r = rgb[0].max(0.0);
        let g = rgb[1].max(0.0);
        let b = rgb[2].max(0.0);
        let m = r.max(g).max(b);
        if m > 0.0 {
            let norm = if m > 1e100 || m < 1e-100 {
                let (rn, gn, bn) = (r / m, g / m, b / m);
                m * (rn * rn * rn + gn * gn * gn + bn * bn * bn) / (rn * rn + gn * gn + bn * bn)
            } else {
                (r * r * r + g * g * g + b * b * b) / (r * r + g * g + b * b)
            };
            ((norm / MID_GREY).log2() as f32).max(FLOOR)
        } else {
            FLOOR
        }
    }
}

/// The grid's cells across the long edge. Fixed, so a preview and an export
/// of the same frame read the same regions: a region is read over about a
/// sixteenth of the frame (the blur spans about two cells each way).
const CELLS_ACROSS: f64 = 64.0;
/// The grid's step in brightness, in stops. Fine, so a node next to a
/// region's brightness holds little of that region: an edge's in-between
/// pixels are read as themselves, not as the sky beside them.
const RANGE_STEP: f32 = 0.25;
/// Passes of the brightness blur that makes the wide grid: about half a
/// stop each way, so texture within that keeps one gain and a wider step
/// is an edge, which no gain crosses.
const RANGE_PASSES: usize = 5;
/// Where a node is taken as part of a region rather than between regions:
/// its own pixels over the wide grid's, smoothly from the first to the
/// second.
const OWN_SHARE: (f64, f64) = (0.6, 1.2);
/// The brightest reading the grid holds, in stops over mid grey; brighter
/// pixels read as this, which is past the shoulder's reach.
const CEILING: f32 = 24.0;
const BINS: usize = ((CEILING - FLOOR) / RANGE_STEP) as usize + 2;

/// The grid of a `w × h` frame: cells across and down, and the cells per
/// pixel.
fn grid(w: usize, h: usize) -> (usize, usize, f64) {
    let per_pixel = CELLS_ACROSS / w.max(h) as f64;
    let cells = |n: usize| ((n as f64 * per_pixel).ceil() as usize).max(1);
    (cells(w), cells(h), per_pixel)
}

/// A pixel's cell along one axis.
#[inline]
fn cell(i: usize, per_pixel: f64, cells: usize) -> usize {
    (((i as f64 + 0.5) * per_pixel) as usize).min(cells - 1)
}

/// A reading's place along the brightness axis.
#[inline]
fn bin(reading: f32) -> f32 {
    (reading.clamp(FLOOR, CEILING) - FLOOR) / RANGE_STEP
}

/// A bilateral grid of the frame's readings (Chen, Paris and Durand 2007):
/// every pixel adds its reading and a weight of one to its cell, split
/// between the two brightness steps either side of it. Gathered a row of
/// pixels at a time and in order, so a frame gathered whole and one
/// gathered band by band sum to the same bits.
pub(super) struct Cells {
    w: usize,
    h: usize,
    /// Per cell and step: the summed readings and the summed weights.
    sums: Vec<[f64; 2]>,
}

impl Cells {
    pub(super) fn new(w: usize, h: usize) -> Self {
        let (gw, gh, _) = grid(w, h);
        Self {
            w,
            h,
            sums: vec![[0.0; 2]; gw * gh * BINS],
        }
    }

    /// Add row `y`'s readings.
    pub(super) fn add_row(&mut self, y: usize, readings: &[f32]) {
        let (gw, gh, per_pixel) = grid(self.w, self.h);
        let gy = cell(y, per_pixel, gh);
        add_row(
            &mut self.sums[gy * gw * BINS..(gy + 1) * gw * BINS],
            readings,
            per_pixel,
            gw,
        );
    }

    /// Every row at once, from a whole frame's readings.
    pub(super) fn of_frame(readings: &[f32], w: usize, h: usize) -> Self {
        let (gw, gh, per_pixel) = grid(w, h);
        let mut sums = vec![[0.0; 2]; gw * gh * BINS];
        sums.par_chunks_mut(gw * BINS)
            .enumerate()
            .for_each(|(gy, cells)| {
                for y in (0..h).filter(|&y| cell(y, per_pixel, gh) == gy) {
                    add_row(cells, &readings[y * w..(y + 1) * w], per_pixel, gw);
                }
            });
        Self { w, h, sums }
    }

    /// The guide these cells make for `shoulder`.
    pub(super) fn guide(self, shoulder: Shoulder) -> Result<Guide, String> {
        Guide::new(self, shoulder)
    }
}

fn add_row(cells: &mut [[f64; 2]], readings: &[f32], per_pixel: f64, gw: usize) {
    for (x, &r) in readings.iter().enumerate() {
        let r = if r.is_finite() {
            r.clamp(FLOOR, CEILING)
        } else {
            r
        };
        let at = bin(r);
        let lo = at as usize;
        let t = (at - lo as f32) as f64;
        let i = cell(x, per_pixel, gw) * BINS + lo;
        cells[i][0] += (1.0 - t) * r as f64;
        cells[i][1] += 1.0 - t;
        cells[i + 1][0] += t * r as f64;
        cells[i + 1][1] += t;
    }
}

/// A grid node's prior, in cells of pixels: where next to no pixel near a
/// node has its brightness, the node reads as its own brightness, so a
/// brightness no region has gets the shoulder a flat field would.
const PRIOR: f64 = 0.01;
/// How firmly such a node holds its value when its place's curve is made to
/// rise: a tenth of `PRIOR`, so it gives way to the region beside it and the
/// region keeps its own change. Any value from 0.0001 to 0.01 measures within
/// a few per cent (docs/prep.md).
const PRIOR_HOLD: f64 = 0.001;
/// The least slope each place's curve keeps, as a share of the shoulder's
/// least. Zero lets a curve go flat, a band of brightnesses printing as one
/// grey; the shoulder's whole least makes nearly every place of a smooth sky
/// pool, and the pools shifting from place to place turn the sky back by
/// 0.002 stops every few cells. Half does neither (docs/prep.md).
const RISE_FLOOR: f64 = 0.5;

/// The shoulder, worked out at each node of the blurred grid: the stops to
/// add to a pixel near that place at that brightness.
///
/// A node reads its region (the wide grid's readings over its weights) and
/// takes the shoulder's stops there, so within a region the change is one
/// gain and texture keeps its contrast. A node between regions, where a
/// soft edge passes through, holds few pixels of its own against its
/// region's; read as its neighbour's region it would take a bright sky's
/// gain a stop under the sky, and the edge would flatten into a grey band
/// along a hazy ridge. So a node's change goes from its own brightness's
/// reading (the narrow grid's) to its region's as its own share grows.
///
/// A bilateral grid's curve at one place can still turn back just over a
/// region's brightness, where the region's gain gives way to the shoulder's
/// own (Durand and Dorsey's gradient reversal): on a noisy or textured sky
/// a brighter speck would print darker than a dimmer one. So each place's
/// curve, its brightness in against out, is made to rise at least half as
/// steeply as the shoulder's flattest part: the nearest such curve,
/// weighted by how many pixels each node stands for (isotonic regression,
/// pool adjacent violators), so a region keeps its own change and the
/// sparse brightnesses between regions give way. Every pixel then sees a
/// blend of four such curves with fixed weights, which rises as steeply.
pub(super) struct Guide {
    gw: usize,
    gh: usize,
    per_pixel: f64,
    stops: Vec<f32>,
}

/// What a node reads, and whether each place's curve is made to rise. Negs
/// uses [`Recipe::NEGS`]; the others are the published grids it departs
/// from, kept so the ablation (`highlights/ablation.rs`, docs/prep.md) can
/// measure what each step buys.
#[derive(Debug, Clone, Copy)]
pub(super) struct Recipe {
    pub(super) read: Read,
    /// Passes of the brightness blur that makes the wide grid.
    pub(super) range_passes: usize,
    /// The least slope each place's curve is made to keep, as a share of
    /// the shoulder's least; `None` leaves the curves as read.
    pub(super) rising: Option<f64>,
    /// How firmly a node with no pixels holds its value when pooled.
    pub(super) hold: f64,
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(test), allow(dead_code))] // Narrow and Wide: the ablation's
pub(super) enum Read {
    /// The narrow grid: the node's own brightness only.
    Narrow,
    /// The wide grid: Chen, Paris and Durand's bilateral grid.
    Wide,
    /// From the narrow to the wide reading as the node's own share of the
    /// wide grid's pixels grows from the first edge to the second.
    Share((f64, f64)),
}

impl Recipe {
    pub(super) const NEGS: Self = Self {
        read: Read::Share(OWN_SHARE),
        range_passes: RANGE_PASSES,
        rising: Some(RISE_FLOOR),
        hold: PRIOR_HOLD,
    };
}

impl Guide {
    fn new(cells: Cells, shoulder: Shoulder) -> Result<Self, String> {
        Self::with(cells, shoulder, Recipe::NEGS)
    }

    pub(super) fn with(cells: Cells, shoulder: Shoulder, recipe: Recipe) -> Result<Self, String> {
        let (w, h) = (cells.w, cells.h);
        if w == 0 || h == 0 {
            return Err("Invalid Highlights guide dimensions".into());
        }
        let (gw, gh, per_pixel) = grid(w, h);
        if cells.sums.iter().any(|c| !c[0].is_finite()) {
            return Err("Non-finite Highlights guide input".into());
        }
        // A Gaussian of one cell each way, as [1 4 6 4 1]/16, across and
        // down (nothing past the frame): the narrow grid, each node only
        // pixels of its own brightness. Then blurred in brightness: the wide
        // grid, a node's region.
        let mut narrow = cells.sums;
        for (stride, len) in [(BINS, gw), (BINS * gw, gh)] {
            narrow = blur(&narrow, stride, len);
        }
        let mut wide = narrow.clone();
        for _ in 0..recipe.range_passes {
            wide = blur(&wide, 1, BINS);
        }
        // Weights in cells of pixels, so a preview and an export agree.
        let per_cell = per_pixel * per_pixel;
        let keep = shoulder.least_slope() * recipe.rising.unwrap_or(0.0);
        let mut stops = vec![0.0f32; narrow.len()];
        stops
            .par_chunks_mut(BINS)
            .zip(narrow.par_chunks(BINS).zip(wide.par_chunks(BINS)))
            .for_each(|(stops, (narrow, wide))| {
                let mut curve: Vec<(f64, f64)> = narrow
                    .iter()
                    .zip(wide)
                    .enumerate()
                    .map(|(k, (&[ns, nw], &[ws, ww]))| {
                        let r = node_reading(k);
                        let (nw, ww) = (nw * per_cell, ww * per_cell);
                        let near = shoulder.stops((ns * per_cell + PRIOR * r) / (nw + PRIOR));
                        let far = shoulder.stops((ws * per_cell + PRIOR * r) / (ww + PRIOR));
                        let share = match recipe.read {
                            Read::Narrow => 0.0,
                            Read::Wide => 1.0,
                            Read::Share(edges) if ww > 0.0 => smoothstep(edges, nw / ww),
                            Read::Share(_) => 0.0,
                        };
                        // The curve less the slope it must keep, which must not fall.
                        (r + near + (far - near) * share - keep * r, nw + recipe.hold)
                    })
                    .collect();
                if recipe.rising.is_some() {
                    rising(&mut curve);
                }
                for (k, (s, &(z, _))) in stops.iter_mut().zip(&curve).enumerate() {
                    let r = node_reading(k);
                    *s = (z + keep * r - r) as f32;
                }
            });
        Ok(Self {
            gw,
            gh,
            per_pixel,
            stops,
        })
    }

    /// The stops to add at pixel `(x, y)`, whose own reading is `own`; a
    /// padded tile's pixels past the frame read as its edge's.
    #[inline]
    pub(super) fn at(&self, x: usize, y: usize, own: f32) -> f32 {
        let axis = |i: usize, cells: usize| {
            let c = ((i as f64 + 0.5) * self.per_pixel - 0.5).clamp(0.0, (cells - 1) as f64);
            let lo = c as usize;
            (lo, (lo + 1).min(cells - 1), (c - lo as f64) as f32)
        };
        let (x0, x1, tx) = axis(x, self.gw);
        let (y0, y1, ty) = axis(y, self.gh);
        let at = bin(own).min((BINS - 1) as f32);
        let r0 = at as usize;
        let (r1, tr) = ((r0 + 1).min(BINS - 1), at - r0 as f32);
        let mut stops = 0.0f32;
        for (yi, wy) in [(y0, 1.0 - ty), (y1, ty)] {
            for (xi, wx) in [(x0, 1.0 - tx), (x1, tx)] {
                let node = (yi * self.gw + xi) * BINS;
                stops +=
                    wy * wx * ((1.0 - tr) * self.stops[node + r0] + tr * self.stops[node + r1]);
            }
        }
        stops
    }
}

/// The nearest non-decreasing sequence to `values`, by weighted least
/// squares: adjacent values that fall are pooled into their weighted mean
/// until none does (pool adjacent violators). In place, as `(value, weight)`.
fn rising(values: &mut [(f64, f64)]) {
    // Each block: its mean, its weight and how many values it pools.
    let mut blocks: Vec<(f64, f64, usize)> = Vec::with_capacity(values.len());
    for &(v, w) in values.iter() {
        blocks.push((v, w, 1));
        while blocks.len() > 1 && blocks[blocks.len() - 2].0 > blocks[blocks.len() - 1].0 {
            let (v1, w1, n1) = blocks.pop().unwrap();
            let (v0, w0, n0) = blocks.pop().unwrap();
            blocks.push(((v0 * w0 + v1 * w1) / (w0 + w1), w0 + w1, n0 + n1));
        }
    }
    let mut i = 0;
    for (v, _, n) in blocks {
        for value in &mut values[i..i + n] {
            value.0 = v;
        }
        i += n;
    }
}

/// The reading at brightness step `k`.
fn node_reading(k: usize) -> f64 {
    FLOOR as f64 + k as f64 * RANGE_STEP as f64
}

/// 0 up to `edges.0`, 1 from `edges.1`, smooth between.
fn smoothstep(edges: (f64, f64), x: f64) -> f64 {
    let t = ((x - edges.0) / (edges.1 - edges.0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One pass of [1 4 6 4 1]/16 along an axis of `len` cells, `stride` apart.
fn blur(src: &[[f64; 2]], stride: usize, len: usize) -> Vec<[f64; 2]> {
    const TAPS: [f64; 5] = [1.0 / 16.0, 4.0 / 16.0, 6.0 / 16.0, 4.0 / 16.0, 1.0 / 16.0];
    let mut out = vec![[0.0; 2]; src.len()];
    out.par_iter_mut().enumerate().for_each(|(i, o)| {
        let pos = (i / stride) % len;
        for (k, tap) in TAPS.iter().enumerate() {
            let p = pos as isize + k as isize - 2;
            if (0..len as isize).contains(&p) {
                let j = (i as isize + (p - pos as isize) * stride as isize) as usize;
                o[0] += tap * src[j][0];
                o[1] += tap * src[j][1];
            }
        }
    });
    out
}

/// Apply the guide at pixel `(x, y)` using its precomputed reading `own`.
#[inline]
pub(super) fn apply_reading(
    rgb: [Scalar; 3],
    x: usize,
    y: usize,
    own: f32,
    guide: &Guide,
) -> [Scalar; 3] {
    let gain = (guide.at(x, y, own) as f64).exp2();
    rgb.map(|v| from_f64(to_f64(v) * gain))
}

/// The curve at a pixel `(x, y)` of linear `rgb`: the pixel times its
/// region's gain. The same for a whole frame and for a tile of it.
#[inline]
pub(super) fn apply(
    rgb: [Scalar; 3],
    x: usize,
    y: usize,
    guide: &Guide,
    reader: &Reader,
) -> [Scalar; 3] {
    let own = reader.reading(rgb.map(to_f64));
    apply_reading(rgb, x, y, own, guide)
}

#[cfg(test)]
mod ablation;

#[cfg(test)]
mod tests {
    use super::*;

    fn transfer(h: f32, g: f64) -> f64 {
        g + Shoulder::new(h).map_or(0.0, |s| s.stops(g))
    }

    #[test]
    fn zero_is_bypass_and_nonzero_uses_the_bilateral_curve() {
        assert_eq!(Shoulder::new(0.0), None);
        assert_eq!(Shoulder::new(-0.0), None);
        assert!(matches!(Shoulder::new(-40.0), Some(Shoulder::Compress(_))));
        assert!(matches!(Shoulder::new(40.0), Some(Shoulder::Lift(_))));
    }

    #[test]
    fn nothing_under_the_knee_moves() {
        for h in [-180.0, -90.0, -1.0, 1.0, 40.0, 100.0] {
            for g in [-12.0, -4.0, -1.0, KNEE] {
                assert_eq!(transfer(h, g), g, "H {h} at {g}");
            }
        }
    }

    /// Negative Highlights never turn back, never steepen, and never flatten:
    /// the slope stays in `[1 - 0.85, 1]` across the travel and has no corner
    /// at the knee.
    #[test]
    fn the_shoulder_rises_with_bounded_slope_everywhere() {
        let step = 1.0 / 256.0;
        for h in [-1.0, -20.0, -50.0, -100.0, -150.0, -180.0] {
            let mut g = -4.0;
            let mut last_slope = 1.0;
            while g < 40.0 {
                let slope = (transfer(h, g + step) - transfer(h, g)) / step;
                assert!(slope <= 1.0 + 1e-9, "H {h}: slope {slope} at {g}");
                assert!(
                    slope >= 1.0 - MAX_COMPRESSION - 1e-9,
                    "H {h}: slope {slope} at {g}"
                );
                assert!(slope <= last_slope + 1e-9, "H {h}: slope rises at {g}");
                assert!((slope - last_slope).abs() < 0.01, "H {h}: corner at {g}");
                last_slope = slope;
                g += step;
            }
        }
    }

    /// Positive Highlights never darken bright HDR highlights, stay C¹-smooth
    /// across mid grey, and saturate at a bounded lift for extreme speculars.
    #[test]
    fn positive_lift_rises_smoothly_and_stays_bounded_in_hdr() {
        let step = 1.0 / 256.0;
        let max_slope = 1.0 + MAX_LIFT / (std::f64::consts::E * SOFTNESS);
        for h in [1.0, 20.0, 40.0, 70.0, 100.0] {
            let mut g = -4.0;
            let mut last_slope = 1.0;
            while g < 40.0 {
                let slope = (transfer(h, g + step) - transfer(h, g)) / step;
                assert!(slope >= 1.0 - 1e-9, "H {h}: slope {slope} at {g}");
                assert!(slope <= max_slope + 1e-9, "H {h}: slope {slope} at {g}");
                assert!((slope - last_slope).abs() < 0.01, "H {h}: corner at {g}");
                last_slope = slope;
                g += step;
            }
            // Lift stays strictly positive above mid grey and bounded by MAX_LIFT.
            let expected_cap = MAX_LIFT * (h as f64 / LIFT_TRAVEL);
            for g in [0.5, 2.0, 4.5, 5.0, 6.0, 8.0, 16.0] {
                let delta = transfer(h, g) - g;
                assert!(delta > 0.0 && delta <= expected_cap + 1e-12, "H {h} at {g}: {delta}");
            }
            assert!((transfer(h, 24.0) - 24.0 - expected_cap).abs() < 1e-6);
        }
    }

    #[test]
    fn more_travel_moves_every_bright_region_monotonically() {
        for g in [0.5, 2.0, 4.0, 8.0] {
            let mut last = g;
            for h in [-20.0, -60.0, -100.0, -140.0, -180.0] {
                let out = transfer(h, g);
                assert!(out < last, "H {h} at {g}");
                last = out;
            }
            let mut last = g;
            for h in [20.0, 40.0, 70.0, 100.0] {
                let out = transfer(h, g);
                assert!(out > last, "H {h} at {g}");
                last = out;
            }
        }
    }

    #[test]
    fn a_flat_frame_gets_the_shoulder_at_its_level() {
        let (w, h) = (300, 200);
        for hl in [-120.0, 100.0] {
            let shoulder = Shoulder::new(hl).unwrap();
            let guide = Cells::of_frame(&vec![2.5f32; w * h], w, h)
                .guide(shoulder)
                .unwrap();
            for (x, y) in [(0, 0), (150, 100), (299, 199)] {
                let got = guide.at(x, y, 2.5) as f64;
                assert!((got - shoulder.stops(2.5)).abs() < 1e-4, "H {hl}: {got}");
            }
        }
    }

    /// Across a seven-stop step each side gets its own level's change, up to
    /// the pixel next to the edge: no halo.
    #[test]
    fn a_hard_edge_keeps_each_side_its_own_change() {
        let (w, h) = (2048, 512);
        let readings: Vec<f32> = (0..w * h)
            .map(|i| if i % w < w / 2 { -3.0 } else { 4.0 })
            .collect();
        let y = h / 2;
        for hl in [-180.0, 100.0] {
            let shoulder = Shoulder::new(hl).unwrap();
            let guide = Cells::of_frame(&readings, w, h).guide(shoulder).unwrap();
            assert!(guide.at(w / 2 - 1, y, -3.0).abs() < 0.01, "H {hl}");
            assert!(
                (guide.at(w / 2, y, 4.0) as f64 - shoulder.stops(4.0)).abs() < 0.01,
                "H {hl}"
            );
        }
    }

    /// Through a soft edge no pixel comes out darker than the one before it,
    /// beyond rounding: no light or dark line along a hazy ridge.
    #[test]
    fn a_soft_edge_never_turns_back() {
        let (w, h) = (3000, 64);
        for hl in [-180.0, 100.0] {
            let shoulder = Shoulder::new(hl).unwrap();
            for (dark, bright, width) in [
                (-1.0f32, 3.0f32, 8.0f32),
                (0.0, 4.0, 12.0),
                (-2.0, 5.0, 16.0),
                (1.5, 3.5, 20.0),
            ] {
                let level = |x: usize| {
                    dark + (bright - dark)
                        * (((x as f32 - w as f32 / 2.0) / width).tanh() * 0.5 + 0.5)
                };
                let readings: Vec<f32> = (0..w * h).map(|i| level(i % w)).collect();
                let guide = Cells::of_frame(&readings, w, h).guide(shoulder).unwrap();
                let out = |x: usize| level(x) + guide.at(x, h / 2, level(x));
                for x in w / 2 - 200..w / 2 + 200 {
                    assert!(
                        out(x + 1) - out(x) > -1e-3,
                        "H {hl} {dark}..{bright}/{width} turns back at {x}"
                    );
                }
            }
        }
    }

    /// The one proven property: at any place, a brighter pixel prints
    /// brighter, at least half as steeply as the shoulder's flattest part,
    /// on a busy sky where the published grid's curves turn back.
    #[test]
    fn every_place_keeps_half_the_least_slope() {
        let (w, h) = (1500, 100);
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let readings: Vec<f32> = (0..w * h)
            .map(|i| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let noise = (seed >> 11) as f32 / (1u64 << 53) as f32 - 0.5;
                if (i % w / 7) % 5 == 0 {
                    -2.0
                } else {
                    3.0 + 3.0 * noise
                }
            })
            .collect();
        for hl in [-180.0, -150.0, -60.0, 40.0, 100.0] {
            let shoulder = Shoulder::new(hl).unwrap();
            let floor = RISE_FLOOR * shoulder.least_slope();
            let guide = Cells::of_frame(&readings, w, h).guide(shoulder).unwrap();
            for (x, y) in [(0, 0), (377, 50), (750, 13), (1499, 99)] {
                let out = |r: f32| r as f64 + guide.at(x, y, r) as f64;
                for i in 0..1600 {
                    let r = -12.0 + i as f32 * 0.02;
                    let slope = (out(r + 0.02) - out(r)) / 0.02;
                    assert!(
                        slope >= floor - 1e-3,
                        "H {hl} at ({x}, {y}): slope {slope} at {r}"
                    );
                }
            }
        }
    }

    #[test]
    fn pooling_makes_the_nearest_rising_sequence() {
        let mut v = [(1.0, 1.0), (3.0, 1.0), (2.0, 3.0), (4.0, 1.0), (0.0, 1.0)];
        rising(&mut v);
        let got: Vec<f64> = v.iter().map(|p| p.0).collect();
        // 3 and 2 pool to 2.25; 4 and 0 to 2, under 2.25, so all four pool.
        let m = 13.0 / 6.0;
        assert_eq!(got, [1.0, m, m, m, m]);
    }

    /// Extreme HDR pixels above `CEILING` clamp to `CEILING` in the grid so
    /// their top bin does not pool downward into normal highlights.
    #[test]
    fn readings_over_ceiling_do_not_corrupt_lower_highlights() {
        let (w, h) = (128, 128);
        let shoulder = Shoulder::new(-180.0).unwrap();
        let mut readings = vec![4.0f32; w * h];
        // A patch of +60-stop speculars in the same spatial region.
        for y in 0..8 {
            for x in 0..8 {
                readings[y * w + x] = 60.0;
            }
        }
        let guide = Cells::of_frame(&readings, w, h).guide(shoulder).unwrap();
        let got = guide.at(16, 16, 4.0) as f64;
        assert!(
            (got - shoulder.stops(4.0)).abs() < 0.02,
            "got {got}, expected ~{}",
            shoulder.stops(4.0)
        );
        // Curve stays rising all the way to the ceiling.
        let floor = RISE_FLOOR * shoulder.least_slope();
        let out = |r: f32| r as f64 + guide.at(4, 4, r) as f64;
        for i in 0..1800 {
            let r = -12.0 + i as f32 * 0.02;
            let slope = (out(r + 0.02) - out(r)) / 0.02;
            assert!(slope >= floor - 1e-3, "slope {slope} at {r}");
        }
    }

    /// Bands of any height sum to the whole frame's bits.
    #[test]
    fn cells_gathered_by_row_match_the_whole_frame() {
        let (w, h) = (2500, 1301);
        let readings: Vec<f32> = (0..w * h)
            .map(|i| ((i * 7919 % 1013) as f32 / 97.0) - 4.0)
            .collect();
        let whole = Cells::of_frame(&readings, w, h);
        let mut rows = Cells::new(w, h);
        for y in 0..h {
            rows.add_row(y, &readings[y * w..(y + 1) * w]);
        }
        assert_eq!(whole.sums, rows.sums);
    }

    #[test]
    fn power_norm_reading_is_homogeneous_neutral_exact_and_finite_safe() {
        let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let reader = Reader::new(id, true);
        // Neutrals read identically to linear luminance.
        for g in [-4.0f64, 0.0, 2.5, 6.0] {
            let v = MID_GREY * g.exp2();
            assert!((reader.reading([v, v, v]) as f64 - g).abs() < 1e-5);
        }
        // Degree-1 homogeneity holds for saturated and signed/out-of-gamut pixels.
        for rgb in [
            [0.18, 0.45, 1.35],
            [2.5, 0.8, 0.12],
            [-0.08, 0.6, 1.4],
        ] {
            let r0 = reader.reading(rgb) as f64;
            for delta in [-1.5f64, 0.75, 2.25] {
                let k = delta.exp2();
                let r1 = reader.reading(rgb.map(|c| c * k)) as f64;
                assert!((r1 - (r0 + delta)).abs() < 1e-5, "{rgb:?} by {delta}: {r1} vs {}", r0 + delta);
            }
        }
        // Vivid blue sky reads near a white cloud beside it (unlike Rec. 709 Y).
        let cloud = reader.reading([1.20, 1.20, 1.20]);
        let sky = reader.reading([0.18, 0.45, 1.35]);
        assert!((sky - cloud).abs() < 0.25, "cloud {cloud}, sky {sky}");
        // Negative / zero pixels floor cleanly; extreme finite values do not overflow;
        // non-finite inputs propagate NaN so Guide::with rejects them.
        assert_eq!(reader.reading([0.0, 0.0, 0.0]), FLOOR);
        assert_eq!(reader.reading([-0.5, -0.1, 0.0]), FLOOR);
        assert!(reader.reading([1e200, 1e199, 1e198]).is_finite());
        assert_eq!(reader.reading([1e-200, 1e-201, 0.0]), FLOOR);
        assert!(reader.reading([f64::NAN, 0.5, 0.5]).is_nan());
        assert!(reader.reading([f64::INFINITY, 0.5, 0.5]).is_nan());
        assert!(reader.reading([f64::NEG_INFINITY, 0.5, 0.5]).is_nan());
    }
}
