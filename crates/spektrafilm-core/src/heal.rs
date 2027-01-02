//! Heal: dust, hairs and small distractions covered with a clean patch from
//! elsewhere in the photograph, its light matched to the new surroundings.
//!
//! Repairs change the decoded photograph itself, at its full size and in
//! linear light, before anything else reads it: Prep, the film's exposure, or
//! (for a scan of a real negative) the reading of its density. The film's
//! grain and halation then fall over a repair as over anything else, and the
//! preview, the export and the tiled export agree because they all start from
//! the same repaired pixels. Metering and the negative's base read the
//! photograph without its repairs.
//!
//! How a repair works:
//! - whole pixels are copied from the source, so the patch keeps its noise;
//! - the light is matched by *ratio*: shading and dust both take a share of
//!   the light, and a ratio can't leave less than none. It is measured in a
//!   band around the repair, as means over cells that grow with the brush, so
//!   noise doesn't streak into the patch and a large brush costs no more
//!   solving than a small one;
//! - inside, the ratio is a plane fitted to the nearby band (so a gradient
//!   stays one), leaving out cells that disagree with the rest. Where the
//!   brush touches a roof or a branch that the source doesn't have, that is
//!   what keeps it from smearing into the patch.
//!
//! Everything is computed in fixed blocks read through a callback, so a
//! source that is never held whole in memory ([`crate::tiled_export`]) gets
//! the same repairs, bit for bit.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use spektrafilm_math::{
    image::ImageBuf,
    precision::{Scalar, from_f32, to_f32},
};
use std::sync::Arc;

mod search;
pub use search::{Found, find_sources};

/// One repair: the brush's path, its size, and where the clean patch is.
///
/// Deserializing validates, as for [`crate::prep::PrepParams`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "UncheckedRepair")]
pub struct Repair {
    /// The brush's path as fractions of the unrotated photograph's width and
    /// height, origin top left (as [`spektrafilm_io::crop::Crop`]). One point
    /// is a spot.
    pub points: Vec<[f64; 2]>,
    /// The brush's radius as a fraction of the photograph's long side.
    pub radius: f64,
    /// From the repair to its source, as fractions of the width and height.
    /// Chosen once ([`find_sources`]) and kept: never searched for again at
    /// another size.
    pub source: [f64; 2],
}

/// [`Repair`] as read, before validation.
#[derive(Deserialize)]
struct UncheckedRepair {
    points: Vec<[f64; 2]>,
    radius: f64,
    source: [f64; 2],
}

/// More points than a thinned-out stroke needs.
pub const MAX_POINTS: usize = 2000;
/// The widest brush, as a radius in fractions of the long side.
pub const MAX_RADIUS: f64 = 0.1;

impl TryFrom<UncheckedRepair> for Repair {
    type Error = String;
    fn try_from(r: UncheckedRepair) -> Result<Self, String> {
        let repair = Repair { points: r.points, radius: r.radius, source: r.source };
        repair.validate()?;
        Ok(repair)
    }
}

impl Repair {
    pub fn validate(&self) -> Result<(), String> {
        if self.points.is_empty() || self.points.len() > MAX_POINTS {
            return Err(format!("A repair needs 1 to {MAX_POINTS} points"));
        }
        // A stroke may run past the photograph's edge.
        if !self.points.iter().flatten().all(|v| (-0.5..=1.5).contains(v)) {
            return Err("A repair's points must be fractions of the photograph".into());
        }
        if !(self.radius > 0.0 && self.radius <= MAX_RADIUS) {
            return Err(format!("A repair's radius must be above 0 and at most {MAX_RADIUS}"));
        }
        if !self.source.iter().all(|v| (-1.0..=1.0).contains(v)) {
            return Err("A repair's source must lie inside the photograph".into());
        }
        Ok(())
    }
}

/// A rectangle of pixels: x, y, width, height.
pub type Rect = (u32, u32, u32, u32);

/// Blocks are this many pixels on a side, whatever holds the photograph.
const BLOCK: i64 = 512;

/// A repair in the pixels of a `width` × `height` photograph.
struct Shape {
    points: Vec<[f64; 2]>,
    /// Whole pixels from the repair to its source.
    offset: [i64; 2],
    /// The patch covers fully up to here from the path, ...
    radius: f64,
    /// ... fades out to here, ...
    outer: f64,
    /// ... and the band its light is matched in ends here.
    rim: f64,
    /// Side of the cells the light is matched over, in pixels.
    cell: i64,
}

impl Shape {
    fn new(repair: &Repair, width: u32, height: u32) -> Self {
        let (w, h) = (f64::from(width), f64::from(height));
        let radius = repair.radius * w.max(h);
        // The fade hides what little step is left; it stays narrow because
        // mixing two grains softens both.
        let outer = radius + (0.12 * radius).max(1.0);
        Self {
            points: repair.points.iter().map(|p| [p[0] * w, p[1] * h]).collect(),
            offset: [(repair.source[0] * w).round() as i64, (repair.source[1] * h).round() as i64],
            radius,
            outer,
            rim: outer + (0.5 * radius).max(3.0),
            cell: ((radius / 4.0).round() as i64).max(1),
        }
    }

    /// The pixels within `reach` of the path, as x0, y0, x1, y1 (past the end).
    fn bounds(&self, reach: f64, width: u32, height: u32) -> Option<[i64; 4]> {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &self.points {
            for a in 0..2 {
                lo[a] = lo[a].min(p[a] - reach);
                hi[a] = hi[a].max(p[a] + reach);
            }
        }
        let x0 = (lo[0].floor() as i64).max(0);
        let y0 = (lo[1].floor() as i64).max(0);
        let x1 = (hi[0].ceil() as i64).min(i64::from(width));
        let y1 = (hi[1].ceil() as i64).min(i64::from(height));
        (x0 < x1 && y0 < y1).then_some([x0, y0, x1, y1])
    }

    /// The path's pieces that come within `reach` of a block.
    fn near(&self, [x0, y0, x1, y1]: [i64; 4], reach: f64) -> Vec<[[f64; 2]; 2]> {
        let pieces = self.points.len().max(2) - 1;
        (0..pieces)
            .map(|i| [self.points[i], self.points[(i + 1).min(self.points.len() - 1)]])
            .filter(|[a, b]| {
                a[0].min(b[0]) - reach < x1 as f64
                    && a[0].max(b[0]) + reach > x0 as f64
                    && a[1].min(b[1]) - reach < y1 as f64
                    && a[1].max(b[1]) + reach > y0 as f64
            })
            .collect()
    }

    /// How much of the patch shows at this distance from the path.
    fn cover(&self, distance: f64) -> f64 {
        let t = ((self.outer - distance) / (self.outer - self.radius)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// The distance from a point to the nearest of the path's pieces.
fn distance(pieces: &[[[f64; 2]; 2]], x: f64, y: f64) -> f64 {
    let mut best = f64::INFINITY;
    for [a, b] in pieces {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx * dx + dy * dy;
        let t = if length > 0.0 { (((x - a[0]) * dx + (y - a[1]) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
        let (ex, ey) = (x - a[0] - t * dx, y - a[1] - t * dy);
        best = best.min(ex * ex + ey * ey);
    }
    best.sqrt()
}

/// `v` mirrored back inside `0..size`: a source that runs past the
/// photograph's edge reads the picture folded back there, without a seam.
fn mirrored(v: i64, size: i64) -> i64 {
    let period = 2 * size;
    let v = v.rem_euclid(period);
    if v < size { v } else { period - 1 - v }
}

/// Linear sRGB to linear ProPhoto RGB (D50), where no real colour has a
/// negative channel: a deep blue sky's red is below zero in sRGB, and a
/// ratio of it means nothing. For a photograph in a wider space it is only a
/// mild mix of the channels, undone by [`FROM_MATCHING`].
const TO_MATCHING: [[f64; 3]; 3] = [
    [0.529_231_77, 0.330_153_02, 0.140_615_21],
    [0.098_308_87, 0.873_460_71, 0.028_230_42],
    [0.016_872_75, 0.117_663_16, 0.865_464_09],
];

fn inverse(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let minor = |r: usize, c: usize| {
        let (a, b) = ((r + 1) % 3, (r + 2) % 3);
        let (d, e) = ((c + 1) % 3, (c + 2) % 3);
        m[a][d] * m[b][e] - m[a][e] * m[b][d]
    };
    let det = (0..3).map(|c| m[0][c] * minor(0, c)).sum::<f64>();
    std::array::from_fn(|r| std::array::from_fn(|c| minor(c, r) / det))
}

#[inline]
fn mix(m: &[[f64; 3]; 3], p: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2])
}

#[inline]
fn pixel(data: &[Scalar], i: usize) -> [f64; 3] {
    [f64::from(to_f32(data[i])), f64::from(to_f32(data[i + 1])), f64::from(to_f32(data[i + 2]))]
}

/// Sums over one cell of the band: the repair's surroundings and the
/// source's, and how many pixels.
#[derive(Clone, Copy, Default)]
struct Sums {
    here: [f64; 3],
    there: [f64; 3],
    count: f64,
}

/// One cell of the band.
struct Sample {
    /// The middle, in cells.
    x: f64,
    y: f64,
    /// Light here over light at the source, as a natural log, per channel.
    ratio: [f64; 3],
    weight: f64,
}

/// The pixels a repair changed: runs of a row, and their values. Only these
/// are kept, so a long hair across the photograph costs its own pixels, not
/// the rectangle around them.
#[derive(Clone, Default)]
pub struct Patch {
    /// Row, first column, length, and where its values start in `data`.
    runs: Vec<(u32, u32, u32, usize)>,
    data: Vec<Scalar>,
}

impl Patch {
    pub fn bytes(&self) -> usize {
        self.runs.len() * std::mem::size_of::<(u32, u32, u32, usize)>() + std::mem::size_of_val(&self.data[..])
    }

    /// Trades values with `image`, the whole photograph: putting the patch in
    /// keeps what was under it, and trading again takes it out.
    fn swap(&mut self, image: &mut ImageBuf) {
        let width = image.width as usize;
        for &(y, x, len, at) in &self.runs {
            let start = (y as usize * width + x as usize) * 3;
            let n = len as usize * 3;
            self.data[at..at + n].swap_with_slice(&mut image.data[start..start + n]);
        }
    }

    /// Writes the patch over `tile`, the part of the photograph from `(ox, oy)`.
    fn write(&self, tile: &mut ImageBuf, ox: u32, oy: u32) {
        let width = tile.width as usize;
        // Runs aren't in row order across blocks.
        for &(y, x, len, at) in &self.runs {
            if y < oy || y >= oy + tile.height {
                continue;
            }
            let (from, to) = (x.max(ox), (x + len).min(ox + tile.width));
            if from >= to {
                continue;
            }
            let n = (to - from) as usize * 3;
            let src = at + (from - x) as usize * 3;
            let dst = ((y - oy) as usize * width + (from - ox) as usize) * 3;
            tile.data[dst..dst + n].copy_from_slice(&self.data[src..src + n]);
        }
    }
}

/// Reads a rectangle of the photograph.
pub trait Read: Sync {
    type Error: Send;
    fn read(&self, rect: Rect) -> Result<ImageBuf, Self::Error>;
}

/// A photograph held whole.
struct Whole<'a>(&'a ImageBuf);
impl Read for Whole<'_> {
    type Error = std::convert::Infallible;
    fn read(&self, (x, y, w, h): Rect) -> Result<ImageBuf, Self::Error> {
        let row = self.0.width as usize * 3;
        let mut data = Vec::with_capacity(w as usize * h as usize * 3);
        for line in self.0.data.chunks_exact(row).skip(y as usize).take(h as usize) {
            data.extend_from_slice(&line[x as usize * 3..(x + w) as usize * 3]);
        }
        Ok(ImageBuf::from_data(w, h, data))
    }
}

/// A source read in rectangles, with the repairs before this one on it.
struct Under<'a, R> {
    source: &'a R,
    patches: &'a [Patch],
}
impl<R: Read> Read for Under<'_, R> {
    type Error = R::Error;
    fn read(&self, rect: Rect) -> Result<ImageBuf, R::Error> {
        let mut image = self.source.read(rect)?;
        for patch in self.patches {
            patch.write(&mut image, rect.0, rect.1);
        }
        Ok(image)
    }
}

/// The source's pixels for one block: `at(x, y)` in the repair's coordinates.
struct There {
    image: ImageBuf,
    columns: Vec<usize>,
    rows: Vec<usize>,
}
impl There {
    fn read<R: Read>(reader: &R, block: [i64; 4], offset: [i64; 2], size: (i64, i64)) -> Result<Self, R::Error> {
        let map = |from: i64, to: i64, shift: i64, size: i64| -> (Vec<i64>, i64, i64) {
            let at: Vec<i64> = (from..to).map(|v| mirrored(v + shift, size)).collect();
            let (lo, hi) = (*at.iter().min().unwrap(), *at.iter().max().unwrap());
            (at, lo, hi)
        };
        let (columns, x0, x1) = map(block[0], block[2], offset[0], size.0);
        let (rows, y0, y1) = map(block[1], block[3], offset[1], size.1);
        let image = reader.read((x0 as u32, y0 as u32, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32))?;
        Ok(Self {
            image,
            columns: columns.iter().map(|x| (x - x0) as usize).collect(),
            rows: rows.iter().map(|y| (y - y0) as usize).collect(),
        })
    }
    #[inline]
    fn at(&self, x: usize, y: usize) -> [f64; 3] {
        pixel(&self.image.data, (self.rows[y] * self.image.width as usize + self.columns[x]) * 3)
    }
}

/// The blocks of the photograph a repair's band touches.
fn blocks(shape: &Shape, reach: f64, width: u32, height: u32) -> Vec<[i64; 4]> {
    let Some([x0, y0, x1, y1]) = shape.bounds(reach, width, height) else { return Vec::new() };
    let mut out = Vec::new();
    for by in y0.div_euclid(BLOCK)..=(y1 - 1).div_euclid(BLOCK) {
        for bx in x0.div_euclid(BLOCK)..=(x1 - 1).div_euclid(BLOCK) {
            let block = [
                (bx * BLOCK).max(x0),
                (by * BLOCK).max(y0),
                ((bx + 1) * BLOCK).min(x1),
                ((by + 1) * BLOCK).min(y1),
            ];
            if !shape.near(block, reach).is_empty() {
                out.push(block);
            }
        }
    }
    out
}

/// The band's cells, read from the photograph.
fn measure<R: Read>(shape: &Shape, reader: &R, width: u32, height: u32) -> Result<Vec<Sample>, R::Error> {
    let size = (i64::from(width), i64::from(height));
    let cells: Vec<std::collections::BTreeMap<(i64, i64), Sums>> = blocks(shape, shape.rim, width, height)
        .into_par_iter()
        .map(|block| {
            let [x0, y0, x1, y1] = block;
            let pieces = shape.near(block, shape.rim);
            let here = reader.read((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))?;
            let there = There::read(reader, block, shape.offset, size)?;
            let mut cells = std::collections::BTreeMap::new();
            for y in y0..y1 {
                for x in x0..x1 {
                    let d = distance(&pieces, x as f64 + 0.5, y as f64 + 0.5);
                    if d < shape.outer || d >= shape.rim {
                        continue;
                    }
                    let (lx, ly) = ((x - x0) as usize, (y - y0) as usize);
                    let a = mix(&TO_MATCHING, pixel(&here.data, (ly * here.width as usize + lx) * 3));
                    let b = mix(&TO_MATCHING, there.at(lx, ly));
                    if !a.iter().chain(&b).all(|v| v.is_finite()) {
                        continue;
                    }
                    let sums: &mut Sums = cells.entry((y.div_euclid(shape.cell), x.div_euclid(shape.cell))).or_default();
                    for c in 0..3 {
                        sums.here[c] += a[c];
                        sums.there[c] += b[c];
                    }
                    sums.count += 1.0;
                }
            }
            Ok(cells)
        })
        .collect::<Result<_, R::Error>>()?;
    let mut all = std::collections::BTreeMap::<(i64, i64), Sums>::new();
    for (key, sums) in cells.into_iter().flatten() {
        let into = all.entry(key).or_default();
        for c in 0..3 {
            into.here[c] += sums.here[c];
            into.there[c] += sums.there[c];
        }
        into.count += sums.count;
    }
    // A floor under both, so black over black is a ratio of one and not of
    // two noises: a share of the light around the repair.
    let total: f64 = all.values().map(|s| s.here.iter().chain(&s.there).map(|v| v.max(0.0)).sum::<f64>()).sum();
    let count: f64 = all.values().map(|s| s.count).sum();
    let floor = (total / (6.0 * count.max(1.0)) * 0.01).max(1e-7);
    Ok(all
        .into_iter()
        .map(|((y, x), s)| Sample {
            x: x as f64 + 0.5,
            y: y as f64 + 0.5,
            ratio: std::array::from_fn(|c| {
                ((s.here[c] / s.count).max(0.0) + floor).ln() - ((s.there[c] / s.count).max(0.0) + floor).ln()
            }),
            weight: s.count / (shape.cell * shape.cell) as f64,
        })
        .collect())
}

/// The band's cells, in squares of [`Band::SQUARE`] cells for quick lookup
/// along a long stroke.
struct Band {
    squares: std::collections::HashMap<(i64, i64), Vec<Sample>>,
    /// The squares in use, so a search outwards ends.
    bounds: [i64; 4],
    /// The brush's radius in cells.
    radius: f64,
}

impl Band {
    const SQUARE: f64 = 8.0;

    fn new(samples: Vec<Sample>, radius: f64) -> Option<Self> {
        let mut squares = std::collections::HashMap::<(i64, i64), Vec<Sample>>::new();
        let mut bounds = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
        for s in samples {
            let key = Self::square(s.x, s.y);
            bounds = [bounds[0].min(key.0), bounds[1].min(key.1), bounds[2].max(key.0), bounds[3].max(key.1)];
            squares.entry(key).or_default().push(s);
        }
        (!squares.is_empty()).then_some(Self { squares, bounds, radius })
    }

    fn square(x: f64, y: f64) -> (i64, i64) {
        ((x / Self::SQUARE).floor() as i64, (y / Self::SQUARE).floor() as i64)
    }

    /// The samples within `reach` of a point, with their squared distance.
    fn within(&self, x: f64, y: f64, reach: f64) -> Vec<(&Sample, f64)> {
        let (a, b) = (Self::square(x - reach, y - reach), Self::square(x + reach, y + reach));
        let mut found = Vec::new();
        for sy in a.1.max(self.bounds[1])..=b.1.min(self.bounds[3]) {
            for sx in a.0.max(self.bounds[0])..=b.0.min(self.bounds[2]) {
                for s in self.squares.get(&(sx, sy)).into_iter().flatten() {
                    let d2 = (s.x - x).powi(2) + (s.y - y).powi(2);
                    if d2 <= reach * reach {
                        found.push((s, d2));
                    }
                }
            }
        }
        found
    }

    /// The natural log of the light here over the light at the source, at a
    /// point inside the repair: the value there of a plane fitted to the
    /// nearby band, leaving out what disagrees with the rest of it.
    fn ratio(&self, x: f64, y: f64) -> [f64; 3] {
        // All of a spot's band, from anywhere inside it, and further where
        // strokes painted side by side put the band far away.
        let mut reach = 3.0 * self.radius + 4.0;
        let near = loop {
            let near = self.within(x, y, reach);
            let nearest = near.iter().map(|(_, d2)| *d2).fold(f64::INFINITY, f64::min).sqrt();
            if 2.0 * nearest + self.radius <= reach {
                break near;
            }
            reach = if nearest.is_finite() { 2.0 * nearest + self.radius + 1e-6 } else { 2.0 * reach };
        };
        // Nearer counts for more. So does a ratio near one: two places whose
        // light differs by stops are more often two things than one thing in
        // two lights.
        let weights = |soft: f64| -> Vec<f64> {
            let soft = (soft * self.radius).powi(2) + 1.0;
            near.iter()
                .map(|(s, d2)| {
                    let far = s.ratio.iter().fold(0.0f64, |m, v| m.max(v.abs()));
                    s.weight / (d2 + soft).powf(1.5) / (1.0 + far * far)
                })
                .collect()
        };
        // Which cells to trust is decided over the whole width of the brush,
        // so the side by the roof and the side by the sky come to the same
        // answer; the light itself is then read close by.
        let wide = weights(1.5);
        let mut plane: [[f64; 3]; 3] =
            std::array::from_fn(|c| [weighted_median(near.iter().zip(&wide).map(|((s, _), w)| (s.ratio[c], *w))), 0.0, 0.0]);
        let residual = |plane: &[[f64; 3]; 3], s: &Sample, c: usize| {
            s.ratio[c] - plane[c][0] - plane[c][1] * (s.x - x) - plane[c][2] * (s.y - y)
        };
        let mut trust = vec![1.0; near.len()];
        let mut spread = 0.0;
        for slack in [3.0, 2.0, 1.5, 1.5, 1.5] {
            let errors: Vec<f64> =
                near.iter().map(|(s, _)| (0..3).fold(0.0f64, |m, c| m.max(residual(&plane, s, c).abs()))).collect();
            spread = weighted_median(errors.iter().copied().zip(wide.iter().copied()));
            let scale = (slack * spread).max(TOLERANCE);
            for (t, e) in trust.iter_mut().zip(&errors) {
                *t = 1.0 / (1.0 + (e / scale).powi(2)).powi(2);
            }
            let trusted: Vec<f64> = wide.iter().zip(&trust).map(|(w, t)| w * t).collect();
            plane = self.fit(&near, &trusted, x, y);
        }
        let close: Vec<f64> = weights(0.35).iter().zip(&trust).map(|(w, t)| w * t).collect();
        plane = self.fit(&near, &close, x, y);

        let most = trust.iter().copied().fold(0.0, f64::max);
        // How far the plane gives way to the cells right beside the point:
        // less where they're noisy, or their noise would show as streaks.
        let hold = 0.01 + 0.2 * (spread / (2.0 * TOLERANCE)).powi(2);
        std::array::from_fn(|c| {
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            let (mut sum, mut all) = (0.0, hold);
            for ((s, d2), t) in near.iter().zip(&trust) {
                if *t > 0.25 * most {
                    lo = lo.min(s.ratio[c]);
                    hi = hi.max(s.ratio[c]);
                }
                let k = s.weight * t / (d2 + 1.0).powi(2);
                sum += k * residual(&plane, s, c);
                all += k;
            }
            // The plane may lean past everything it was fitted to; the light
            // doesn't.
            plane[c][0].clamp(lo, hi) + sum / all
        })
    }

    /// Weighted least squares for `a + b·dx + c·dy` about `(x, y)`, per
    /// channel; the slope is held back a little, so a band seen from one
    /// side only doesn't set a steep one.
    fn fit(&self, near: &[(&Sample, f64)], weights: &[f64], x: f64, y: f64) -> [[f64; 3]; 3] {
        let mut m = [[0.0; 3]; 3];
        let mut v = [[0.0; 3]; 3];
        for ((s, _), &w) in near.iter().zip(weights) {
            let at = [1.0, s.x - x, s.y - y];
            for r in 0..3 {
                for c in 0..3 {
                    m[r][c] += w * at[r] * at[c];
                    v[c][r] += w * at[r] * s.ratio[c];
                }
            }
        }
        let hold = 0.02 * m[0][0] * self.radius.max(1.0).powi(2);
        m[1][1] += hold;
        m[2][2] += hold;
        let inv = inverse(m);
        std::array::from_fn(|c| mix(&inv, v[c]))
    }
}

/// Cells within about a twentieth of a stop of the rest always count.
const TOLERANCE: f64 = 0.035;

fn weighted_median(values: impl Iterator<Item = (f64, f64)>) -> f64 {
    let mut values: Vec<(f64, f64)> = values.collect();
    values.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let half = values.iter().map(|v| v.1).sum::<f64>() / 2.0;
    let mut sum = 0.0;
    for (value, weight) in &values {
        sum += weight;
        if sum >= half {
            return *value;
        }
    }
    0.0
}

/// What `repair` changes in the photograph `reader` reads.
fn solve<R: Read>(repair: &Repair, reader: &R, width: u32, height: u32) -> Result<Patch, R::Error> {
    let shape = Shape::new(repair, width, height);
    let cell = shape.cell as f64;
    // No band at all only when the repair covers the whole photograph: the
    // source is then copied as it is.
    let band = Band::new(measure(&shape, reader, width, height)?, shape.radius / cell);
    let from_matching = inverse(TO_MATCHING);
    let size = (i64::from(width), i64::from(height));
    let parts: Vec<Patch> = blocks(&shape, shape.outer, width, height)
        .into_par_iter()
        .map(|block| {
            let [x0, y0, x1, y1] = block;
            let pieces = shape.near(block, shape.outer + 2.0 * cell);
            let here = reader.read((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))?;
            let there = There::read(reader, block, shape.offset, size)?;
            // The ratio at the middle of every cell this block reads between.
            let first = [x0.div_euclid(shape.cell) - 1, y0.div_euclid(shape.cell) - 1];
            let across = ((x1 - 1).div_euclid(shape.cell) + 2 - first[0]) as usize;
            let down = ((y1 - 1).div_euclid(shape.cell) + 2 - first[1]) as usize;
            let nodes: Vec<[f64; 3]> = (0..across * down)
                .into_par_iter()
                .map(|i| {
                    let x = (first[0] + (i % across) as i64) as f64 + 0.5;
                    let y = (first[1] + (i / across) as i64) as f64 + 0.5;
                    match &band {
                        Some(band) if distance(&pieces, x * cell, y * cell) < shape.outer + 1.5 * cell => band.ratio(x, y),
                        _ => [0.0; 3],
                    }
                })
                .collect();
            let mut patch = Patch::default();
            for y in y0..y1 {
                let mut run: Option<u32> = None;
                for x in x0..x1 {
                    let cover = shape.cover(distance(&pieces, x as f64 + 0.5, y as f64 + 0.5));
                    if cover <= 0.0 {
                        run = None;
                        continue;
                    }
                    let (lx, ly) = ((x - x0) as usize, (y - y0) as usize);
                    let gx = (x as f64 + 0.5) / cell - 0.5 - first[0] as f64;
                    let gy = (y as f64 + 0.5) / cell - 0.5 - first[1] as f64;
                    let (ix, iy) = (gx as usize, gy as usize);
                    let (fx, fy) = (gx - ix as f64, gy - iy as f64);
                    let at = iy * across + ix;
                    let light: [f64; 3] = std::array::from_fn(|c| {
                        let top = nodes[at][c] * (1.0 - fx) + nodes[at + 1][c] * fx;
                        let bottom = nodes[at + across][c] * (1.0 - fx) + nodes[at + across + 1][c] * fx;
                        (top * (1.0 - fy) + bottom * fy).exp()
                    });
                    let source = mix(&TO_MATCHING, there.at(lx, ly));
                    let clean = mix(&from_matching, std::array::from_fn(|c| source[c] * light[c]));
                    let old = pixel(&here.data, (ly * here.width as usize + lx) * 3);
                    // A dead pixel of a floating-point file has nothing to fade from.
                    let new: [f64; 3] =
                        std::array::from_fn(|c| if old[c].is_finite() { old[c] + (clean[c] - old[c]) * cover } else { clean[c] });
                    if run.is_none() {
                        patch.runs.push((y as u32, x as u32, 0, patch.data.len()));
                        run = Some(x as u32);
                    }
                    patch.runs.last_mut().unwrap().2 += 1;
                    patch.data.extend(new.map(|v| from_f32(v as f32)));
                }
            }
            Ok(patch)
        })
        .collect::<Result<_, R::Error>>()?;
    let mut patch = Patch::default();
    for part in parts {
        let shift = patch.data.len();
        patch.runs.extend(part.runs.iter().map(|&(y, x, len, at)| (y, x, len, at + shift)));
        patch.data.extend(part.data);
    }
    Ok(patch)
}

/// The patches of `repairs`, in order: each may copy from, or lie over, the
/// ones before it. For a photograph that isn't held whole; see [`Patches::write`].
pub fn patches<R: Read>(repairs: &[Repair], reader: &R, width: u32, height: u32) -> Result<Patches, R::Error> {
    let mut done = Vec::with_capacity(repairs.len());
    for repair in repairs {
        let patch = solve(repair, &Under { source: reader, patches: &done }, width, height)?;
        done.push(patch);
    }
    Ok(Patches(done.into()))
}

/// Solved repairs, to lay over rectangles of the photograph.
#[derive(Clone, Default)]
pub struct Patches(Arc<[Patch]>);

impl Patches {
    /// The repairs in `tile`, the part of the photograph from `(ox, oy)`.
    pub fn write(&self, tile: &mut ImageBuf, ox: u32, oy: u32) {
        for patch in self.0.iter() {
            patch.write(tile, ox, oy);
        }
    }
}

/// Repairs `image`, the whole photograph, in place.
pub fn apply(image: &mut ImageBuf, repairs: &[Repair]) {
    Healed::default().set(image, repairs);
}

/// The repairs on a photograph kept in memory, with the pixels under them,
/// so one can be changed, or all taken out for a moment, without decoding the
/// photograph again.
#[derive(Default)]
pub struct Healed(Vec<(Repair, Patch)>);

impl Healed {
    /// Whether the photograph has any repair.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Brings `image` to hold exactly `repairs`, solving only from the first
    /// one that differs. Returns whether any pixel changed.
    pub fn set(&mut self, image: &mut ImageBuf, repairs: &[Repair]) -> bool {
        let same = self.0.iter().zip(repairs).take_while(|((done, _), want)| done == *want).count();
        if same == self.0.len() && same == repairs.len() {
            return false;
        }
        while self.0.len() > same {
            self.0.pop().unwrap().1.swap(image);
        }
        for repair in &repairs[same..] {
            let (width, height) = (image.width, image.height);
            let Ok(mut patch) = solve(repair, &Whole(image), width, height);
            patch.swap(image);
            self.0.push((repair.clone(), patch));
        }
        true
    }

    /// Runs `read` on the photograph without its repairs.
    pub fn without<T>(&mut self, image: &mut ImageBuf, read: impl FnOnce(&ImageBuf) -> T) -> T {
        for (_, patch) in self.0.iter_mut().rev() {
            patch.swap(image);
        }
        let result = read(image);
        for (_, patch) in &mut self.0 {
            patch.swap(image);
        }
        result
    }

    /// The memory the kept pixels take.
    pub fn bytes(&self) -> usize {
        self.0.iter().map(|(_, patch)| patch.bytes()).sum()
    }
}
