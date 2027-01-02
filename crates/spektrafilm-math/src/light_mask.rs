//! Dodge and burn's shapes: where an adjustment acts, and how fully, as a
//! number from 0 to 1 for each pixel. The engine turns them into light
//! (`spektrafilm_core::dodge_burn`); the app draws the same numbers when it
//! shows a mask.
//!
//! Positions are fractions of the unrotated, uncropped photograph's width and
//! height, origin top left, as a repair's (`spektrafilm_core::heal`); sizes
//! are fractions of its long side. Every pixel is computed from its place in
//! the whole photograph, so a tile of it gets the same numbers as the whole,
//! bit for bit, and any size the photograph is rendered at gets the same
//! shapes, drawn at that size.
//!
//! The edges follow the r33 prototype (`design/proposals/r33-src/engine.js`):
//! - a brush is full up to `radius × (1 − softness)` from its path and fades
//!   to nothing at `radius` (smoothstep), with at least a pixel of fade;
//! - within one brush adjustment the strongest stroke wins, so painting
//!   twice doesn't build up, and a stroke that rubs out multiplies what is
//!   there by one minus itself, in the order they were made;
//! - a gradient is full on and behind its first line, and fades to nothing
//!   at its second (smoothstep), the lines square to the drag;
//! - an ellipse is full inside `1 − softness` of its radii and fades out to
//!   `1 + 0.15 × softness`, or the other way round outside it.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// One stroke of a brush.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    /// The brush's path; one point is a dab.
    pub points: Vec<[f64; 2]>,
    /// The brush's radius as a fraction of the photograph's long side.
    pub radius: f64,
    /// How gradually its edge fades, 0 (hard) to 1.
    pub softness: f64,
    /// It rubs out what the adjustment's earlier strokes painted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub erase: bool,
}

/// Where one adjustment acts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Shape {
    Brush {
        strokes: Vec<Stroke>,
    },
    /// Full at the line through `full`, nothing at the line through `none`,
    /// both square to the line between them.
    Gradient { full: [f64; 2], none: [f64; 2] },
    Ellipse {
        centre: [f64; 2],
        /// Fractions of the long side, before turning.
        radii: [f64; 2],
        /// Clockwise on the screen, in degrees.
        angle: f64,
        softness: f64,
        /// It acts outside the oval instead.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        outside: bool,
    },
}

/// More points than a thinned-out stroke needs.
pub const MAX_POINTS: usize = 2000;
/// More strokes than one adjustment needs; with [`MAX_POINTS`] it keeps a
/// sidecar under its limit.
pub const MAX_STROKES: usize = 500;
/// The widest brush: 400 px of a 1600 px picture, as in the prototype.
pub const MAX_RADIUS: f64 = 0.25;

impl Shape {
    pub fn validate(&self) -> Result<(), String> {
        let place = |p: &[f64; 2], room: f64| p.iter().all(|v| v.is_finite() && (-room..=1.0 + room).contains(v));
        let softness = |s: f64| (0.0..=1.0).contains(&s);
        match self {
            Shape::Brush { strokes } => {
                if strokes.len() > MAX_STROKES {
                    return Err(format!("A brush adjustment may have at most {MAX_STROKES} strokes"));
                }
                for s in strokes {
                    if s.points.is_empty() || s.points.len() > MAX_POINTS {
                        return Err(format!("A stroke needs 1 to {MAX_POINTS} points"));
                    }
                    if !s.points.iter().all(|p| place(p, 0.5)) {
                        return Err("A stroke's points must be fractions of the photograph".into());
                    }
                    if !(s.radius > 0.0 && s.radius <= MAX_RADIUS) {
                        return Err(format!("A stroke's radius must be above 0 and at most {MAX_RADIUS}"));
                    }
                    if !softness(s.softness) {
                        return Err("A stroke's softness must be from 0 to 1".into());
                    }
                }
            }
            Shape::Gradient { full, none } => {
                if !place(full, 1.0) || !place(none, 1.0) {
                    return Err("A gradient's lines must be near the photograph".into());
                }
            }
            Shape::Ellipse { centre, radii, angle, softness: s, .. } => {
                if !place(centre, 1.0) {
                    return Err("An ellipse's centre must be near the photograph".into());
                }
                if !radii.iter().all(|r| *r > 0.0 && *r <= 4.0) {
                    return Err("An ellipse's radii must be above 0 and at most 4".into());
                }
                if !angle.is_finite() || !softness(*s) {
                    return Err("An ellipse needs an angle and a softness from 0 to 1".into());
                }
            }
        }
        Ok(())
    }

    /// Whether it can cover anything at all.
    pub fn is_empty(&self) -> bool {
        matches!(self, Shape::Brush { strokes } if !strokes.iter().any(|s| !s.erase))
    }

    /// How fully it covers each pixel of `grid`, over the rectangle outside
    /// which it is 0; `None` where it covers nothing of the grid.
    pub fn coverage(&self, grid: &Grid) -> Option<Coverage> {
        match self {
            Shape::Brush { strokes } => brush(strokes, grid),
            Shape::Gradient { full, none } => {
                let (a, b) = (grid.px(full), grid.px(none));
                let d = [b[0] - a[0], b[1] - a[1]];
                let length = (d[0] * d[0] + d[1] * d[1]).max(1.0);
                Some(grid.fill(grid.whole_rect(), |x, y| {
                    let t = ((x - a[0]) * d[0] + (y - a[1]) * d[1]) / length;
                    1.0 - smoothstep(0.0, 1.0, t)
                }))
            }
            Shape::Ellipse { centre, radii, angle, softness, outside } => {
                let c = grid.px(centre);
                let (rx, ry) = (radii[0] * grid.long(), radii[1] * grid.long());
                let (sin, cos) = angle.to_radians().sin_cos();
                let (inner, outer) = (1.0 - softness.min(0.985), 1.0 + 0.15 * softness);
                let inside = |x: f64, y: f64| {
                    let (dx, dy) = (x - c[0], y - c[1]);
                    let (u, v) = ((cos * dx + sin * dy) / rx, (-sin * dx + cos * dy) / ry);
                    1.0 - smoothstep(inner, outer, (u * u + v * v).sqrt())
                };
                if *outside {
                    Some(grid.fill(grid.whole_rect(), |x, y| 1.0 - inside(x, y)))
                } else {
                    let reach = rx.max(ry) * outer + 1.0;
                    let rect = grid.rect(c[0] - reach, c[1] - reach, c[0] + reach, c[1] + reach)?;
                    Some(grid.fill(rect, inside))
                }
            }
        }
    }
}

/// The pixels being computed: `size` pixels at `origin` of a photograph of
/// `full` pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub full: (u32, u32),
    pub origin: (u32, u32),
    pub size: (u32, u32),
}

/// A rectangle of a grid's pixels: x, y, width, height.
pub type Rect = (u32, u32, u32, u32);

/// How fully a shape covers the pixels of `rect`, row by row; 0 outside it.
#[derive(Clone, Debug, PartialEq)]
pub struct Coverage {
    pub rect: Rect,
    pub values: Vec<f32>,
}

impl Grid {
    /// The whole of a photograph of `width` × `height` pixels.
    pub fn whole(width: u32, height: u32) -> Self {
        Grid { full: (width, height), origin: (0, 0), size: (width, height) }
    }

    fn long(&self) -> f64 {
        f64::from(self.full.0.max(self.full.1))
    }

    /// A position in the whole photograph's pixels.
    fn px(&self, p: &[f64; 2]) -> [f64; 2] {
        [p[0] * f64::from(self.full.0), p[1] * f64::from(self.full.1)]
    }

    fn whole_rect(&self) -> Rect {
        (0, 0, self.size.0, self.size.1)
    }

    /// The grid's pixels whose centres may lie between the photograph's
    /// pixel positions `x0, y0` and `x1, y1`.
    fn rect(&self, x0: f64, y0: f64, x1: f64, y1: f64) -> Option<Rect> {
        let local = |v: f64, origin: u32, size: u32| (v.floor() as i64 - i64::from(origin)).clamp(0, i64::from(size)) as u32;
        let (lx0, lx1) = (local(x0, self.origin.0, self.size.0), local(x1.ceil() + 1.0, self.origin.0, self.size.0));
        let (ly0, ly1) = (local(y0, self.origin.1, self.size.1), local(y1.ceil() + 1.0, self.origin.1, self.size.1));
        (lx0 < lx1 && ly0 < ly1).then_some((lx0, ly0, lx1 - lx0, ly1 - ly0))
    }

    /// `f` at the centre of each pixel of `rect`, in the photograph's pixels.
    fn fill(&self, rect: Rect, f: impl Fn(f64, f64) -> f64 + Sync) -> Coverage {
        let (rx, ry, rw, rh) = rect;
        let mut values = vec![0.0f32; rw as usize * rh as usize];
        values.par_chunks_mut(rw as usize).enumerate().for_each(|(j, row)| {
            let y = f64::from(self.origin.1 + ry + j as u32) + 0.5;
            for (i, v) in row.iter_mut().enumerate() {
                let x = f64::from(self.origin.0 + rx + i as u32) + 0.5;
                *v = f(x, y) as f32;
            }
        });
        Coverage { rect, values }
    }
}

/// GLSL's smoothstep, and a step where the two edges are one.
fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    if e0 >= e1 {
        return if x < e0 { 0.0 } else { 1.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A stroke in the photograph's pixels.
struct Path {
    points: Vec<[f64; 2]>,
    radius: f64,
    /// Full up to here from the path.
    inner: f64,
}

impl Path {
    fn new(stroke: &Stroke, grid: &Grid) -> Self {
        let radius = stroke.radius * grid.long();
        Path {
            points: stroke.points.iter().map(|p| grid.px(p)).collect(),
            radius,
            inner: (radius * (1.0 - stroke.softness)).min(radius - 1.0),
        }
    }

    fn bounds(&self) -> [f64; 4] {
        let r = self.radius;
        self.points.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, p| {
            [b[0].min(p[0] - r), b[1].min(p[1] - r), b[2].max(p[0] + r), b[3].max(p[1] + r)]
        })
    }

    /// The segments, a dab being one of no length.
    fn segments(&self) -> impl Iterator<Item = ([f64; 2], [f64; 2])> + '_ {
        let single = (self.points.len() == 1).then(|| (self.points[0], self.points[0]));
        single.into_iter().chain(self.points.windows(2).map(|w| (w[0], w[1])))
    }

    /// The stroke over `rect` of `grid`, the strongest of its segments.
    fn draw(&self, grid: &Grid, rect: Rect) -> Coverage {
        let (rx, ry, rw, rh) = rect;
        let r = self.radius;
        let segments: Vec<_> = self
            .segments()
            .map(|(a, b)| (a, b, [a[0].min(b[0]) - r, a[1].min(b[1]) - r, a[0].max(b[0]) + r, a[1].max(b[1]) + r]))
            .collect();
        let mut values = vec![0.0f32; rw as usize * rh as usize];
        values.par_chunks_mut(rw as usize).enumerate().for_each(|(j, row)| {
            let y = f64::from(grid.origin.1 + ry + j as u32) + 0.5;
            let x0 = f64::from(grid.origin.0 + rx);
            for (a, b, bounds) in &segments {
                if y < bounds[1] || y > bounds[3] {
                    continue;
                }
                let first = ((bounds[0] - x0 - 0.5).floor().max(0.0) as usize).min(rw as usize);
                let last = ((bounds[2] - x0 + 0.5).ceil().max(0.0) as usize).min(rw as usize);
                let d = [b[0] - a[0], b[1] - a[1]];
                let length = d[0] * d[0] + d[1] * d[1];
                for (i, v) in row.iter_mut().enumerate().take(last).skip(first) {
                    let x = x0 + i as f64 + 0.5;
                    let (px, py) = (x - a[0], y - a[1]);
                    let t = if length > 1e-6 { ((px * d[0] + py * d[1]) / length).clamp(0.0, 1.0) } else { 0.0 };
                    let q = (px - d[0] * t).hypot(py - d[1] * t);
                    if q < r {
                        let c = (1.0 - smoothstep(self.inner, r, q)) as f32;
                        if c > *v {
                            *v = c;
                        }
                    }
                }
            }
        });
        Coverage { rect, values }
    }
}

/// Coverage of a slice of non-erase paint strokes on `grid`, over their tight
/// bounding box; `None` if nothing in `grid` is covered.
pub fn paint_coverage(strokes: &[Stroke], grid: &Grid) -> Option<Coverage> {
    let paths: Vec<_> = strokes.iter().filter(|s| !s.erase).map(|s| Path::new(s, grid)).collect();
    let painted = paths.iter().map(Path::bounds).reduce(|a, b| {
        [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
    })?;
    let rect = grid.rect(painted[0], painted[1], painted[2], painted[3])?;
    let mut out = Coverage { rect, values: vec![0.0; rect.2 as usize * rect.3 as usize] };
    for path in &paths {
        let b = path.bounds();
        let Some(drawn) = grid.rect(b[0], b[1], b[2], b[3]).and_then(|r| intersect(r, rect)) else { continue };
        let stroke = path.draw(grid, drawn);
        let (dx, dy, dw, _) = drawn;
        for (j, row) in stroke.values.chunks(dw as usize).enumerate() {
            let start = (dy - rect.1 + j as u32) as usize * rect.2 as usize + (dx - rect.0) as usize;
            for (o, s) in out.values[start..start + dw as usize].iter_mut().zip(row) {
                *o = o.max(*s);
            }
        }
    }
    Some(out)
}

/// Multiplies `out` in place by `(1 - s)` for each erase stroke in `strokes`.
pub fn apply_erases(out: &mut Coverage, erases: &[Stroke], grid: &Grid) {
    let rect = out.rect;
    for s in erases {
        let path = Path::new(s, grid);
        let b = path.bounds();
        let Some(drawn) = grid.rect(b[0], b[1], b[2], b[3]).and_then(|r| intersect(r, rect)) else { continue };
        let stroke = path.draw(grid, drawn);
        let (dx, dy, dw, _) = drawn;
        for (j, row) in stroke.values.chunks(dw as usize).enumerate() {
            let start = (dy - rect.1 + j as u32) as usize * rect.2 as usize + (dx - rect.0) as usize;
            for (o, e) in out.values[start..start + dw as usize].iter_mut().zip(row) {
                *o *= 1.0 - *e;
            }
        }
    }
}

fn brush(strokes: &[Stroke], grid: &Grid) -> Option<Coverage> {
    let paths: Vec<_> = strokes.iter().map(|s| (Path::new(s, grid), s.erase)).collect();
    // Only what is painted can be rubbed out.
    let painted = paths.iter().filter(|(_, erase)| !erase).map(|(p, _)| p.bounds()).reduce(|a, b| {
        [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
    })?;
    let rect = grid.rect(painted[0], painted[1], painted[2], painted[3])?;
    let mut out = Coverage { rect, values: vec![0.0; rect.2 as usize * rect.3 as usize] };
    for (path, erase) in &paths {
        let b = path.bounds();
        let Some(drawn) = grid.rect(b[0], b[1], b[2], b[3]).and_then(|r| intersect(r, rect)) else { continue };
        let stroke = path.draw(grid, drawn);
        let (dx, dy, dw, _) = drawn;
        for (j, row) in stroke.values.chunks(dw as usize).enumerate() {
            let start = (dy - rect.1 + j as u32) as usize * rect.2 as usize + (dx - rect.0) as usize;
            for (o, s) in out.values[start..start + dw as usize].iter_mut().zip(row) {
                *o = if *erase { *o * (1.0 - s) } else { o.max(*s) };
            }
        }
    }
    Some(out)
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let (x0, y0) = (a.0.max(b.0), a.1.max(b.1));
    let (x1, y1) = ((a.0 + a.2).min(b.0 + b.2), (a.1 + a.3).min(b.1 + b.3));
    (x0 < x1 && y0 < y1).then_some((x0, y0, x1 - x0, y1 - y0))
}

/// The stops each pixel of `grid` gets from `adjustments`, each a strength
/// in stops and its shape, added up in order; `None` if no pixel gets any.
pub fn stops(adjustments: &[(f64, &Shape)], grid: &Grid) -> Option<Vec<f32>> {
    let (w, h) = (grid.size.0 as usize, grid.size.1 as usize);
    let mut total: Option<Vec<f32>> = None;
    for (strength, shape) in adjustments {
        if *strength == 0.0 {
            continue;
        }
        let Some(c) = shape.coverage(grid) else { continue };
        let total = total.get_or_insert_with(|| vec![0.0; w * h]);
        let strength = *strength as f32;
        let (rx, ry, rw, _) = c.rect;
        for (j, row) in c.values.chunks(rw as usize).enumerate() {
            let start = (ry as usize + j) * w + rx as usize;
            for (t, v) in total[start..start + rw as usize].iter_mut().zip(row) {
                *t += strength * v;
            }
        }
    }
    total.filter(|t| t.iter().any(|v| *v != 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dab(x: f64, y: f64, radius: f64, softness: f64) -> Stroke {
        Stroke { points: vec![[x, y]], radius, softness, erase: false }
    }

    fn at(c: &Coverage, grid: &Grid, x: u32, y: u32) -> f32 {
        let (rx, ry, rw, rh) = c.rect;
        let _ = grid;
        if x < rx || y < ry || x >= rx + rw || y >= ry + rh {
            return 0.0;
        }
        c.values[((y - ry) * rw + (x - rx)) as usize]
    }

    /// With no softness the fade has no width, and a pixel centre exactly on
    /// the outline divided 0 by 0.
    #[test]
    fn a_hard_oval_covers_every_pixel_with_a_number() {
        for (size, centre, radii) in [
            ((6000, 4000), [0.335758, 0.480875], [0.306992, 0.140189]),
            ((4000, 6000), [0.294625, 0.183939], [0.202584, 0.443311]),
        ] {
            for outside in [false, true] {
                let shape = Shape::Ellipse { centre, radii, angle: 0.0, softness: 0.0, outside };
                let c = shape.coverage(&Grid::whole(size.0, size.1)).unwrap();
                assert!(c.values.iter().all(|v| *v == 0.0 || *v == 1.0), "{size:?}");
            }
        }
    }

    #[test]
    fn a_dab_is_full_inside_and_fades_to_nothing_at_its_radius() {
        let grid = Grid::whole(200, 100);
        let shape = Shape::Brush { strokes: vec![dab(0.5, 0.5, 0.1, 0.5)] };
        let c = shape.coverage(&grid).unwrap();
        // Radius 20 px, full to 10 px from (100, 50).
        assert_eq!(at(&c, &grid, 100, 50), 1.0);
        assert_eq!(at(&c, &grid, 108, 50), 1.0);
        let mid = at(&c, &grid, 114, 50);
        assert!(mid > 0.2 && mid < 0.8, "{mid}");
        assert_eq!(at(&c, &grid, 121, 50), 0.0);
        assert_eq!(at(&c, &grid, 150, 50), 0.0);
    }

    #[test]
    fn painting_twice_doesn_t_build_up_and_rubbing_out_takes_away() {
        let grid = Grid::whole(100, 100);
        let soft = dab(0.5, 0.5, 0.2, 1.0);
        let once = Shape::Brush { strokes: vec![soft.clone()] }.coverage(&grid).unwrap();
        let twice = Shape::Brush { strokes: vec![soft.clone(), soft.clone()] }.coverage(&grid).unwrap();
        assert_eq!(once, twice);
        let mut eraser = dab(0.5, 0.5, 0.05, 0.0);
        eraser.erase = true;
        let rubbed = Shape::Brush { strokes: vec![soft.clone(), eraser.clone()] }.coverage(&grid).unwrap();
        assert_eq!(at(&rubbed, &grid, 50, 50), 0.0);
        assert_eq!(at(&rubbed, &grid, 50, 62), at(&once, &grid, 50, 62));
        // Rubbing out alone covers nothing.
        assert!(Shape::Brush { strokes: vec![eraser] }.coverage(&grid).is_none());
    }

    #[test]
    fn a_tile_gets_what_the_whole_photograph_has_there() {
        let shapes = [
            Shape::Brush {
                strokes: vec![Stroke { points: vec![[0.1, 0.2], [0.7, 0.6], [0.4, 0.9]], radius: 0.07, softness: 0.85, erase: false }],
            },
            Shape::Gradient { full: [0.2, 0.1], none: [0.6, 0.8] },
            Shape::Ellipse { centre: [0.45, 0.55], radii: [0.2, 0.1], angle: 30.0, softness: 0.8, outside: false },
            Shape::Ellipse { centre: [0.45, 0.55], radii: [0.2, 0.1], angle: -12.0, softness: 0.3, outside: true },
        ];
        let list: Vec<_> = shapes.iter().enumerate().map(|(i, s)| (i as f64 * 0.4 - 0.7, s)).collect();
        let whole = stops(&list, &Grid::whole(301, 207)).unwrap();
        let tile = Grid { full: (301, 207), origin: (97, 40), size: (120, 101) };
        let part = stops(&list, &tile).unwrap();
        for y in 0..101 {
            for x in 0..120 {
                assert_eq!(part[y * 120 + x], whole[(y + 40) * 301 + x + 97], "{x}, {y}");
            }
        }
    }

    #[test]
    fn a_gradient_is_full_behind_its_first_line_and_gone_past_its_second() {
        let grid = Grid::whole(100, 100);
        let c = Shape::Gradient { full: [0.5, 0.3], none: [0.5, 0.7] }.coverage(&grid).unwrap();
        assert_eq!(at(&c, &grid, 10, 5), 1.0);
        assert_eq!(at(&c, &grid, 90, 29), 1.0);
        assert!((at(&c, &grid, 40, 49) - 0.5).abs() < 0.05);
        assert_eq!(at(&c, &grid, 40, 71), 0.0);
    }

    #[test]
    fn outside_the_oval_is_the_rest() {
        let grid = Grid::whole(120, 80);
        let oval = |outside| Shape::Ellipse { centre: [0.5, 0.5], radii: [0.2, 0.1], angle: 20.0, softness: 0.5, outside };
        let inside = oval(false).coverage(&grid).unwrap();
        let rest = oval(true).coverage(&grid).unwrap();
        for (x, y) in [(60, 40), (70, 44), (5, 5), (100, 70), (80, 40)] {
            assert!((at(&inside, &grid, x, y) + at(&rest, &grid, x, y) - 1.0).abs() < 1e-6);
        }
        assert_eq!(at(&inside, &grid, 60, 40), 1.0);
    }

    #[test]
    fn nothing_painted_is_no_stops() {
        let grid = Grid::whole(50, 50);
        let off = Shape::Brush { strokes: vec![dab(3.0, 3.0, 0.1, 0.5)] };
        assert!(stops(&[(1.0, &off)], &grid).is_none());
        let on = Shape::Brush { strokes: vec![dab(0.5, 0.5, 0.1, 0.5)] };
        assert!(stops(&[(0.0, &on)], &grid).is_none());
        let both = stops(&[(0.5, &on), (0.25, &on)], &grid).unwrap();
        assert_eq!(both[25 * 50 + 25], 0.75);
    }

    #[test]
    fn shapes_are_checked() {
        let bad = Shape::Brush { strokes: vec![dab(0.5, 0.5, 0.0, 0.5)] };
        assert!(bad.validate().is_err());
        let ok = Shape::Ellipse { centre: [0.5, 0.5], radii: [0.2, 0.1], angle: 0.0, softness: 0.8, outside: false };
        assert!(ok.validate().is_ok());
        let text = serde_json::to_string(&ok).unwrap();
        assert_eq!(text, r#"{"kind":"ellipse","centre":[0.5,0.5],"radii":[0.2,0.1],"angle":0.0,"softness":0.8}"#);
        assert_eq!(serde_json::from_str::<Shape>(&text).unwrap(), ok);
    }
}
