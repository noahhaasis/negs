//! A repair as the app keeps it (Retouch › Heal, `docs/heal.md`): the
//! brush's path, its size and where the clean patch comes from. Fractions
//! of the unrotated photograph, as the crop, so it turns with it. Repairs
//! change what develops, belong to their photograph alone, and are never in
//! a preset or copied edits.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::crop::{Point, Size};
use crate::state::EditState;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repair {
    /// The brush's path; one point is a spot.
    pub points: Vec<[f64; 2]>,
    /// The brush's radius as a fraction of the photograph's long side.
    pub radius: f64,
    /// From the repair to its source.
    pub source: [f64; 2],
    /// Lens corrections were on when it was made: they bend the photograph,
    /// so switching them moves the dust from under the repair.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lens: Option<bool>,
    /// What a newer version keeps with a repair.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// The brush's radius, as fractions of the long side: 3 to 70 px of a
/// 1600 px picture, and 14 to start with, as in the prototype.
pub const MIN_RADIUS: f64 = 3.0 / 1600.0;
pub const MAX_RADIUS: f64 = 70.0 / 1600.0;
pub const DEFAULT_RADIUS: f64 = 14.0 / 1600.0;
/// One press of `,` or `.`.
pub const RADIUS_STEP: f64 = 1.15;

pub fn clamp_radius(radius: f64) -> f64 {
    if radius.is_finite() { radius.clamp(MIN_RADIUS, MAX_RADIUS) } else { DEFAULT_RADIUS }
}

/// The size slider's place, 0…1: each step along it grows the brush by the
/// same share.
pub fn size_fraction(radius: f64) -> f64 {
    (clamp_radius(radius) / MIN_RADIUS).ln() / (MAX_RADIUS / MIN_RADIUS).ln()
}

pub fn size_at(fraction: f64) -> f64 {
    clamp_radius(MIN_RADIUS * (MAX_RADIUS / MIN_RADIUS).powf(fraction.clamp(0.0, 1.0)))
}

/// Six places: a hundredth of a pixel in a large photograph, and short in
/// the sidecar.
fn rounded(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

/// A point the engine takes: a stroke may run a little past the edge.
pub fn point(p: Point) -> [f64; 2] {
    [rounded(p.x.clamp(-0.5, 1.5)), rounded(p.y.clamp(-0.5, 1.5))]
}

/// How many of an edit's repairs were made with lens corrections switched
/// the other way from `on` (`state::lens_corrected`). Only a photograph with corrections for its lens is bent by
/// them, so ask for those alone.
pub fn unfitting(state: &EditState, on: bool) -> usize {
    state.repairs.iter().filter(|r| r.lens.is_some_and(|made| made != on)).count()
}

/// The warning about them, under Prep's switch and in Retouch; empty
/// without any.
pub fn unfitting_words(state: &EditState, on: bool) -> String {
    let made = crate::i18n::tr(if on { "off" } else { "on" });
    match unfitting(state, on) {
        0 => String::new(),
        1 => crate::i18n::trf("A repair was made with lens corrections {made} and may no longer cover its dust. Check it in Retouch.", &[("made", made.as_ref())]),
        n => crate::i18n::tr_plural_args(
            n,
            "A repair was made with lens corrections {made} and may no longer cover its dust. Check it in Retouch.",
            "{n} repairs were made with lens corrections {made} and may no longer cover their dust. Check them in Retouch.",
            "{n} repairs were made with lens corrections {made} and may no longer cover their dust. Check them in Retouch.[few]",
            &[("made", made.as_ref())],
        ),
    }
}

/// Adds `repairs` to a helper command, when there are any: without them a
/// request, and the names made from it, stay what they were.
pub fn add_to(command: &mut Value, repairs: &[Repair]) {
    if !repairs.is_empty() {
        command["repairs"] = serde_json::json!(repairs);
    }
}

/// The path with the points that say nothing left out: none moves the line
/// by more than `tolerance`, in the pixels of a photograph of `size`
/// (Douglas-Peucker). A hand's drag gives hundreds of points; a wire needs
/// a few.
pub fn simplified(points: &[[f64; 2]], size: Size, tolerance: f64) -> Vec<[f64; 2]> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let px = |i: usize| (points[i][0] * size.width, points[i][1] * size.height);
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut spans = vec![(0, points.len() - 1)];
    while let Some((a, b)) = spans.pop() {
        let far = (a + 1..b).map(|i| (i, to_segment(px(i), px(a), px(b)))).max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, distance)) = far
            && distance > tolerance
        {
            keep[i] = true;
            spans.push((a, i));
            spans.push((i, b));
        }
    }
    points.iter().zip(keep).filter(|(_, keep)| *keep).map(|(p, _)| *p).collect()
}

/// The distance from `p` to the line from `a` to `b`.
fn to_segment(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

impl Repair {
    pub fn new(points: Vec<[f64; 2]>, radius: f64, source: [f64; 2], lens: bool) -> Self {
        Self { points, radius: rounded(radius), source: [rounded(source[0]), rounded(source[1])], lens: Some(lens), other: Map::new() }
    }

    /// How far `p` is from the repair's path, or from its source's, in the
    /// pixels of a photograph of `size`.
    pub fn distance(&self, p: Point, size: Size, at_source: bool) -> f64 {
        let offset = if at_source { self.source } else { [0.0, 0.0] };
        let px = |q: &[f64; 2]| ((q[0] + offset[0]) * size.width, (q[1] + offset[1]) * size.height);
        let p = (p.x * size.width, p.y * size.height);
        match self.points.as_slice() {
            [] => f64::INFINITY,
            [only] => to_segment(p, px(only), px(only)),
            path => path.windows(2).map(|w| to_segment(p, px(&w[0]), px(&w[1]))).fold(f64::INFINITY, f64::min),
        }
    }

    /// The repair `dx`, `dy` further on, keeping its source's offset. It
    /// stops where a point would leave what the engine takes, whole.
    pub fn moved(&self, dx: f64, dy: f64) -> Self {
        let room = |axis: usize, d: f64| {
            let low = self.points.iter().map(|p| p[axis]).fold(f64::INFINITY, f64::min);
            let high = self.points.iter().map(|p| p[axis]).fold(f64::NEG_INFINITY, f64::max);
            // Some of it stays on the photograph.
            d.clamp((-high).min(0.0).max(-0.5 - low), (1.0 - low).max(0.0).min(1.5 - high))
        };
        let (dx, dy) = (room(0, dx), room(1, dy));
        Self { points: self.points.iter().map(|p| [rounded(p[0] + dx), rounded(p[1] + dy)]).collect(), ..self.clone() }
    }

    /// The source `dx`, `dy` further on, its middle kept on the photograph.
    pub fn source_moved(&self, dx: f64, dy: f64) -> Self {
        let middle = self.middle();
        let axis = |middle: f64, v: f64| rounded(v.clamp(-middle, 1.0 - middle).clamp(-1.0, 1.0));
        Self { source: [axis(middle.x, self.source[0] + dx), axis(middle.y, self.source[1] + dy)], ..self.clone() }
    }

    pub fn middle(&self) -> Point {
        let n = self.points.len().max(1) as f64;
        Point { x: self.points.iter().map(|p| p[0]).sum::<f64>() / n, y: self.points.iter().map(|p| p[1]).sum::<f64>() / n }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size { width: 6000.0, height: 4000.0 };

    fn spot(x: f64, y: f64) -> Repair {
        Repair::new(vec![[x, y]], 0.01, [0.05, 0.0], true)
    }

    #[test]
    fn a_brush_keeps_its_size_through_the_slider() {
        assert_eq!(size_fraction(MIN_RADIUS), 0.0);
        assert!((size_fraction(MAX_RADIUS) - 1.0).abs() < 1e-12);
        for r in [MIN_RADIUS, DEFAULT_RADIUS, 0.02, MAX_RADIUS] {
            assert!((size_at(size_fraction(r)) - r).abs() < 1e-12);
        }
        assert_eq!((clamp_radius(1.0), clamp_radius(0.0), clamp_radius(f64::NAN)), (MAX_RADIUS, MIN_RADIUS, DEFAULT_RADIUS));
        assert!(MAX_RADIUS <= 0.1, "the engine's limit");
    }

    #[test]
    fn a_stroke_keeps_its_bends_and_drops_the_rest() {
        let straight: Vec<[f64; 2]> = (0..200).map(|i| [0.1 + i as f64 * 0.001, 0.5]).collect();
        assert_eq!(simplified(&straight, SIZE, 1.0), vec![straight[0], straight[199]]);
        let mut bent = straight.clone();
        bent.extend((1..200).map(|i| [0.299, 0.5 + i as f64 * 0.001]));
        assert_eq!(simplified(&bent, SIZE, 1.0).len(), 3);
        let spot = vec![[0.2, 0.2]];
        assert_eq!(simplified(&spot, SIZE, 1.0), spot);
    }

    #[test]
    fn the_pointer_finds_a_repair_and_its_source() {
        let mut hair = spot(0.2, 0.5);
        hair.points.push([0.4, 0.5]);
        assert!(hair.distance(Point { x: 0.3, y: 0.5 }, SIZE, false) < 1e-9);
        assert!((hair.distance(Point { x: 0.3, y: 0.51 }, SIZE, false) - 40.0).abs() < 1e-9);
        assert!((hair.distance(Point { x: 0.5, y: 0.5 }, SIZE, true) - 300.0).abs() < 1e-9);
    }

    #[test]
    fn a_repair_moves_whole_and_stays_on_the_photograph() {
        let moved = spot(0.2, 0.5).moved(0.1, -0.1);
        assert_eq!((moved.points[0], moved.source), ([0.3, 0.4], [0.05, 0.0]));
        assert_eq!(spot(0.2, 0.5).moved(5.0, -5.0).points[0], [1.0, 0.0]);
        let source = spot(0.2, 0.5).source_moved(5.0, 0.25);
        assert_eq!(source.source, [0.8, 0.25]);
        // A hair longer than half the photograph never asks for a point the engine refuses.
        let long = Repair::new(vec![[0.0, 0.1], [0.9, 0.1]], 0.01, [0.0, 0.1], true);
        for d in [-3.0, -0.4, 0.4, 3.0] {
            assert!(long.moved(d, d).points.iter().flatten().all(|v| (-0.5..=1.5).contains(v)));
        }
    }

    #[test]
    fn a_newer_version_s_fields_stay_with_the_repair() {
        let text = r#"{"points":[[0.1,0.2]],"radius":0.01,"source":[0.1,0],"lens":false,"opacity":0.5}"#;
        let repair: Repair = serde_json::from_str(text).unwrap();
        assert_eq!((repair.lens, &repair.other["opacity"]), (Some(false), &serde_json::json!(0.5)));
        assert_eq!(serde_json::from_str::<Repair>(&serde_json::to_string(&repair).unwrap()).unwrap(), repair);
        let mut command = serde_json::json!({"command": "render"});
        add_to(&mut command, &[]);
        assert!(command.get("repairs").is_none());
        add_to(&mut command, &[repair]);
        assert_eq!(command["repairs"][0]["radius"], serde_json::json!(0.01));
    }
}
