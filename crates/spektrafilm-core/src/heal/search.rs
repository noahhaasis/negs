//! Where a repair copies from: the nearby place whose surroundings look most
//! like the repair's own. It runs once, when a repair is made; the answer is
//! kept with the repair.
use super::*;

/// A place to copy from, best first in [`find_sources`]' answer.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Found {
    /// As [`Repair::source`].
    pub source: [f64; 2],
    /// How badly it fits, in natural-log light: about 0.02 for a patch of
    /// clear sky, above 0.2 where nothing nearby matches.
    pub misfit: f64,
}

/// The brush's radius in the pixels the search compares at.
const RADIUS: f64 = 9.0;
/// How far from the repair it looks, in radii beyond the nearest clear place.
const REACH: [f64; 8] = [0.15, 0.6, 1.2, 2.0, 3.2, 5.0, 7.5, 11.0];
const DIRECTIONS: usize = 48;
/// Places compared in the photograph's own pixels.
const REFINED: usize = 10;
/// Pixels compared around a repair; four times as many inside, where one speck
/// counts.
const SAMPLES: usize = 500;

/// The photograph as the search looks at it: reduced, in natural-log light of
/// the matching space.
struct View<'a> {
    image: &'a ImageBuf,
    /// The reduced part; none where the photograph's own pixels are compared,
    /// which are read as they're needed.
    reduced: Option<Vec<[f32; 3]>>,
    width: i64,
    height: i64,
    origin: [i64; 2],
    /// Photograph pixels per pixel of the view.
    step: i64,
    /// Added to the light, so black's noise doesn't count as detail.
    floor: f64,
}

impl<'a> View<'a> {
    fn new(image: &'a ImageBuf, [x0, y0, x1, y1]: [i64; 4], step: i64) -> Self {
        let (width, height) = (((x1 - x0) / step).max(1), ((y1 - y0) / step).max(1));
        let light = |x: i64, y: i64| mix(&TO_MATCHING, pixel(&image.data, image.idx(x as u32, y as u32, 0)));
        // A look at every so many pixels is enough for the mean.
        let every = (((width * height) as f64).sqrt() as i64 * step / 256).max(1) as usize;
        let (mut sum, mut count) = (0.0, 0.0);
        for y in (y0..y1).step_by(every) {
            for x in (x0..x1).step_by(every) {
                let v = light(x, y)[1];
                if v.is_finite() {
                    sum += v.max(0.0);
                    count += 1.0;
                }
            }
        }
        let floor = (sum / f64::max(count, 1.0) * 0.01).max(1e-7);
        let mut view = Self { image, reduced: None, width, height, origin: [x0, y0], step, floor };
        if step > 1 {
            let mut data = vec![[0f32; 3]; (width * height) as usize];
            data.par_chunks_mut(width as usize).enumerate().for_each(|(y, line)| {
                for (x, out) in line.iter_mut().enumerate() {
                    let (mut sum, mut count) = ([0.0; 3], 0.0);
                    let (px, py) = (x0 + x as i64 * step, y0 + y as i64 * step);
                    for sy in py..(py + step).min(y1) {
                        for sx in px..(px + step).min(x1) {
                            let p = pixel(&image.data, image.idx(sx as u32, sy as u32, 0));
                            if p.iter().all(|v| v.is_finite()) {
                                (0..3).for_each(|c| sum[c] += p[c]);
                                count += 1.0;
                            }
                        }
                    }
                    *out = view.log(sum.map(|v| v / f64::max(count, 1.0))).map(|v| v as f32);
                }
            });
            view.reduced = Some(data);
        }
        view
    }

    fn log(&self, rgb: [f64; 3]) -> [f64; 3] {
        mix(&TO_MATCHING, rgb).map(|v| (if v.is_finite() { v.max(0.0) } else { 0.0 } + self.floor).ln())
    }

    /// The pixel of the view holding a place in the photograph.
    fn place(&self, p: [i64; 2]) -> [i64; 2] {
        std::array::from_fn(|a| (p[a] - self.origin[a]).div_euclid(self.step))
    }

    fn get(&self, x: i64, y: i64) -> Option<[f64; 3]> {
        if !(0..self.width).contains(&x) || !(0..self.height).contains(&y) {
            return None;
        }
        Some(match &self.reduced {
            Some(data) => data[(y * self.width + x) as usize].map(f64::from),
            None => {
                let i = self.image.idx((self.origin[0] + x) as u32, (self.origin[1] + y) as u32, 0);
                self.log(pixel(&self.image.data, i))
            }
        })
    }
}

/// Where the comparison looks: places in the view, in the band around the
/// repair and inside it.
struct Compared {
    band: Vec<([i64; 2], [f64; 3])>,
    inside: Vec<[i64; 2]>,
}

impl Compared {
    fn new(shape: &Shape, view: &View<'_>, size: (u32, u32)) -> Self {
        let (mut band, mut inside) = (Vec::new(), Vec::new());
        shape.visit(shape.rim, view.step, size, |x, y, d| {
            let at = view.place([x, y]);
            if d < shape.radius {
                inside.push(at);
            } else if d >= shape.outer {
                band.extend(view.get(at[0], at[1]).map(|value| (at, value)));
            }
        });
        fn thin<T>(all: Vec<T>, most: usize) -> Vec<T> {
            // Shifted along every few picks, so they don't line up in columns.
            let step = all.len().div_ceil(most).max(1);
            all.into_iter().enumerate().filter(|(i, _)| (i + i / step / 7) % step == 0).map(|(_, v)| v).collect()
        }
        Self { band: thin(band, SAMPLES), inside: thin(inside, 4 * SAMPLES) }
    }

    /// What stands out inside the source at `offset`: how much further its
    /// light strays from the middle than its surroundings' does (a speck or a
    /// bird does; a skyline crossing both, or a gradient, doesn't), and the
    /// sharpest step in it.
    fn stands_out(&self, view: &View<'_>, offset: [i64; 2]) -> f64 {
        let light = |p: &[i64; 2], dx: i64, dy: i64| view.get(p[0] + offset[0] + dx, p[1] + offset[1] + dy).map(|v| v[1]);
        let around: Vec<(f64, f64)> = self.band.iter().filter_map(|(p, _)| Some((light(p, 0, 0)?, 1.0))).collect();
        if around.is_empty() || self.inside.is_empty() {
            return 0.0;
        }
        let middle = weighted_median(around.iter().copied());
        let stray = around.iter().map(|(v, _)| (v - middle).abs()).sum::<f64>() / around.len() as f64;
        let (mut within, mut sharpest) = (0.0, 0.0f64);
        for p in &self.inside {
            within += light(p, 0, 0).map_or(0.0, |v| (v - middle).abs());
            if let (Some(a), Some(b), Some(c), Some(d)) = (light(p, -1, -1), light(p, 1, 1), light(p, 1, -1), light(p, -1, 1)) {
                sharpest = sharpest.max((a - b).abs()).max((c - d).abs());
            }
        }
        0.5 * (within / self.inside.len() as f64 - stray).max(0.0) + 0.03 * sharpest
    }

    /// How badly the source at `offset` (in view pixels) fits, or None when
    /// it leaves the photograph.
    fn misfit(&self, view: &View, offset: [i64; 2]) -> Option<f64> {
        let there = |p: &[i64; 2]| view.get(p[0] + offset[0], p[1] + offset[1]);
        // The light is matched by a plane, so what is left after one counts.
        let mut differences = Vec::with_capacity(self.band.len());
        let mut centre = [0.0; 2];
        for (p, here) in &self.band {
            let t = there(p)?;
            centre[0] += p[0] as f64;
            centre[1] += p[1] as f64;
            differences.push(([p[0] as f64, p[1] as f64], [here[0] - t[0], here[1] - t[1], here[2] - t[2]]));
        }
        for p in &self.inside {
            there(p)?;
        }
        if differences.is_empty() {
            return Some(0.0);
        }
        let n = differences.len() as f64;
        centre = centre.map(|v| v / n);
        let mut total = 0.0;
        let mut light = 0.0f64;
        for c in 0..3 {
            let middle = weighted_median(differences.iter().map(|(_, d)| (d[c], 1.0)));
            light = light.max(middle.abs());
            let (mut sxx, mut sxy, mut syy, mut sx, mut sy) = (1e-6, 0.0, 1e-6, 0.0, 0.0);
            for (p, d) in &differences {
                let (x, y) = (p[0] - centre[0], p[1] - centre[1]);
                // An edge on one side only mustn't tilt the plane to hide it.
                let v = (d[c] - middle).clamp(-0.2, 0.2);
                sxx += x * x;
                sxy += x * y;
                syy += y * y;
                sx += x * v;
                sy += y * v;
            }
            let det = (sxx * syy - sxy * sxy).max(1e-9);
            let (bx, by) = ((sx * syy - sy * sxy) / det, (sy * sxx - sx * sxy) / det);
            total += differences
                .iter()
                .map(|(p, d)| (d[c] - middle - bx * (p[0] - centre[0]) - by * (p[1] - centre[1])).abs().min(1.0))
                .sum::<f64>()
                / n;
        }
        // What is inside the source lands in the repair: a speck, a bird or
        // a roof there is worse than none, however well the edges agree.
        Some(total / 3.0 + self.stands_out(view, offset) + 0.03 * light)
    }
}

/// Places to copy `points`' clean patch from, best first, at least a brush
/// apart from each other. Empty only when no place in the photograph is clear
/// of the repair, as under one that covers nearly all of it.
///
/// `image` is the photograph with the repairs made before this one.
pub fn find_sources(image: &ImageBuf, points: &[[f64; 2]], radius: f64, most: usize) -> Vec<Found> {
    let (width, height) = (image.width, image.height);
    let repair = Repair { points: points.to_vec(), radius, source: [0.0; 2] };
    let shape = Shape::new(&repair, width, height);
    let Some(own) = shape.bounds(shape.rim, width, height) else { return Vec::new() };
    let step = ((shape.radius / RADIUS).floor() as i64).max(1);

    // The nearest offset clear of the repair in each direction, then steps
    // outwards from it.
    let ground = Ground::new(&shape, f64::from(width.max(height)));
    let mut offsets = Vec::new();
    for i in 0..DIRECTIONS {
        let (sin, cos) = (i as f64 / DIRECTIONS as f64 * std::f64::consts::TAU).sin_cos();
        let mut near = 2.0 * shape.outer;
        while !ground.clear_of([cos * near, sin * near]) {
            near = 1.06 * near + 1.0;
        }
        offsets.extend(REACH.map(|r| [cos * (near + r * shape.radius), sin * (near + r * shape.radius)]));
    }
    let inside = |o: &[f64; 2]| {
        own[0] as f64 + o[0] >= 0.0
            && own[1] as f64 + o[1] >= 0.0
            && own[2] as f64 + o[0] <= f64::from(width)
            && own[3] as f64 + o[1] <= f64::from(height)
    };
    offsets.retain(inside);
    if offsets.is_empty() {
        return Vec::new();
    }
    let reach = |a: usize, f: fn(f64, f64) -> f64| offsets.iter().map(|o| o[a]).fold(0.0, f);
    let edge = 2 * step;
    let area = [
        (own[0] + reach(0, f64::min) as i64 - edge).max(0),
        (own[1] + reach(1, f64::min) as i64 - edge).max(0),
        (own[2] + reach(0, f64::max) as i64 + edge).min(i64::from(width)),
        (own[3] + reach(1, f64::max) as i64 + edge).min(i64::from(height)),
    ];
    let view = View::new(image, area, step);
    let compared = Compared::new(&shape, &view, (width, height));
    let far = |o: [f64; 2]| 0.0008 * (o[0].hypot(o[1]) / shape.radius.max(1.0));
    let mut found: Vec<([i64; 2], f64)> = offsets
        .par_iter()
        .filter_map(|o| {
            let at = o.map(|v| (v / step as f64).round() as i64);
            Some((at, compared.misfit(&view, at)? + far(*o)))
        })
        .collect();
    found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    // A skyline has to line up to the pixel: walk each of the best to the
    // lowest misfit around it, first in the view's pixels, then the photograph's.
    let mut apart: Vec<[f64; 2]> = Vec::new();
    for (at, _) in &found {
        let o = at.map(|v| v as f64 * step as f64);
        if apart.iter().all(|p| (p[0] - o[0]).hypot(p[1] - o[1]) >= 1.5 * shape.radius) {
            apart.push(o);
        }
        if apart.len() >= REFINED.max(most) {
            break;
        }
    }
    let mut refined: Vec<([i64; 2], f64)> = apart
        .par_iter()
        .filter_map(|o| {
            let walk = |start: [i64; 2], steps: usize| {
                let cost = |at: [i64; 2]| {
                    let o = at.map(|v| v as f64 * step as f64);
                    (inside(&o) && ground.clear_of(o)).then(|| compared.misfit(&view, at).map(|m| m + far(o))).flatten()
                };
                let mut best = (start, cost(start)?);
                for _ in 0..steps {
                    let next = [[-1, 0], [1, 0], [0, -1], [0, 1], [-1, -1], [1, 1], [-1, 1], [1, -1]]
                        .iter()
                        .map(|d| [best.0[0] + d[0], best.0[1] + d[1]])
                        .filter_map(|at| Some((at, cost(at)?)))
                        .min_by(|a, b| a.1.total_cmp(&b.1));
                    match next {
                        Some(next) if next.1 < best.1 => best = next,
                        _ => break,
                    }
                }
                Some(best)
            };
            let (at, misfit) = walk(o.map(|v| (v / step as f64).round() as i64), 16)?;
            Some((at.map(|v| v * step), misfit))
        })
        .collect();
    if step > 1 {
        refined = refined.into_iter().map(|(at, misfit)| (shape.align(image, at, step), misfit)).collect();
    }
    refined.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let mut kept: Vec<([i64; 2], f64)> = Vec::new();
    for (at, misfit) in refined {
        if kept.iter().all(|(k, _)| ((k[0] - at[0]) as f64).hypot((k[1] - at[1]) as f64) >= shape.radius) {
            kept.push((at, misfit));
        }
    }
    kept.truncate(most);
    kept.into_iter()
        .map(|(at, misfit)| Found { source: [at[0] as f64 / f64::from(width), at[1] as f64 / f64::from(height)], misfit })
        .collect()
}

/// The ground a repair covers, in squares of half a brush: whether a source
/// would lie on the repair itself is asked for many offsets.
struct Ground {
    squares: Vec<[i64; 2]>,
    covered: Vec<bool>,
    origin: [i64; 2],
    size: [i64; 2],
    side: f64,
}

impl Ground {
    fn new(shape: &Shape, long: f64) -> Self {
        let side = (0.5 * shape.radius).max(long / 4000.0).max(1.0);
        let reach = shape.outer + 0.25 * shape.radius;
        let last = shape.points.len() - 1;
        let mut squares = std::collections::BTreeSet::new();
        for i in 0..last.max(1) {
            let (a, b) = (shape.points[i], shape.points[(i + 1).min(last)]);
            let steps = ((b[0] - a[0]).hypot(b[1] - a[1]) / side).ceil().max(1.0) as usize;
            for i in 0..=steps {
                let t = i as f64 / steps as f64;
                let p = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                let range = |a: usize| ((p[a] - reach) / side).floor() as i64..=((p[a] + reach) / side).floor() as i64;
                for y in range(1) {
                    for x in range(0) {
                        if ((x as f64 + 0.5) * side - p[0]).hypot((y as f64 + 0.5) * side - p[1]) < reach {
                            squares.insert([x, y]);
                        }
                    }
                }
            }
            // Every square holding a point counts, however small the brush.
            squares.insert([(a[0] / side).floor() as i64, (a[1] / side).floor() as i64]);
        }
        let low = |a: usize| squares.iter().map(|s| s[a]).min().unwrap();
        let high = |a: usize| squares.iter().map(|s| s[a]).max().unwrap();
        let origin = [low(0), low(1)];
        let size = [high(0) - origin[0] + 1, high(1) - origin[1] + 1];
        let mut covered = vec![false; (size[0] * size[1]) as usize];
        for s in &squares {
            covered[((s[1] - origin[1]) * size[0] + s[0] - origin[0]) as usize] = true;
        }
        Self { squares: squares.into_iter().collect(), covered, origin, size, side }
    }

    /// Whether the ground moved by `offset` (in pixels) doesn't touch itself.
    fn clear_of(&self, offset: [f64; 2]) -> bool {
        let by = offset.map(|v| (v / self.side).round() as i64);
        self.squares.iter().all(|s| {
            let (x, y) = (s[0] + by[0] - self.origin[0], s[1] + by[1] - self.origin[1]);
            !(0..self.size[0]).contains(&x)
                || !(0..self.size[1]).contains(&y)
                || !self.covered[(y * self.size[0] + x) as usize]
        })
    }
}

impl Shape {
    /// Calls `see` with every `every`th pixel within `reach` of the path, along
    /// rows and columns, and its distance from the path.
    fn visit(&self, reach: f64, every: i64, size: (u32, u32), mut see: impl FnMut(i64, i64, f64)) {
        for block in blocks(self, reach, size.0, size.1) {
            let pieces = self.near(block, reach);
            let first = |v: i64| v + (-v).rem_euclid(every);
            for y in (first(block[1])..block[3]).step_by(every as usize) {
                for x in (first(block[0])..block[2]).step_by(every as usize) {
                    let d = distance(&pieces, x as f64 + 0.5, y as f64 + 0.5);
                    if d < reach {
                        see(x, y, d);
                    }
                }
            }
        }
    }

    /// `at` moved by up to a view pixel so an edge through the band lines up
    /// in the photograph's own pixels.
    fn align(&self, image: &ImageBuf, at: [i64; 2], step: i64) -> [i64; 2] {
        let light = |x: i64, y: i64| {
            ((0..i64::from(image.width)).contains(&x) && (0..i64::from(image.height)).contains(&y))
                .then(|| pixel(&image.data, image.idx(x as u32, y as u32, 0))[1].max(0.0))
        };
        // The band's pixels, thinned out evenly.
        let mut band = Vec::new();
        self.visit(self.rim, (step / 3).max(1), (image.width, image.height), |x, y, d| {
            if d >= self.outer {
                band.extend(light(x, y).map(|v| ([x, y], v)));
            }
        });
        let every = band.len().div_ceil(8 * SAMPLES).max(1);
        let band: Vec<_> = band.into_iter().step_by(every).collect();
        if band.is_empty() {
            return at;
        }
        let floor = band.iter().map(|b| b.1).sum::<f64>() / band.len() as f64 * 0.01 + 1e-7;
        let cost = |o: [i64; 2]| -> Option<f64> {
            let d: Vec<f64> = band
                .iter()
                .map(|(p, v)| Some((v + floor).ln() - (light(p[0] + o[0], p[1] + o[1])? + floor).ln()))
                .collect::<Option<_>>()?;
            let middle = weighted_median(d.iter().map(|v| (*v, 1.0)));
            Some(d.iter().map(|v| (v - middle).abs().min(1.0)).sum::<f64>() / d.len() as f64)
        };
        let Some(start) = cost(at) else { return at };
        let mut best = (at, start);
        let mut hop = step / 2;
        while hop >= 1 {
            let around: Vec<[i64; 2]> = (-1..=1)
                .flat_map(|y| (-1..=1).map(move |x| [x, y]))
                .filter(|d| *d != [0, 0])
                .map(|d| [best.0[0] + d[0] * hop, best.0[1] + d[1] * hop])
                .collect();
            let next = around.par_iter().filter_map(|o| Some((*o, cost(*o)?))).min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
            if let Some(next) = next.filter(|n| n.1 < best.1) {
                best = next;
            }
            hop /= 2;
        }
        best.0
    }
}
