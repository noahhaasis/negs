//! Dodge and burn: parts of the print given less light or more, as with a
//! card or a hand under the enlarger. Each adjustment is a shape
//! ([`spektrafilm_math::light_mask`]) and a strength in stops.
//!
//! An adjustment acts on the print: it multiplies the light of the image
//! that reaches the paper by `2^stops` (burning, above 0, darkens), before
//! the preflash is added (a card doesn't cover the preflash) and before the
//! enlarger's diffusion filter (light is spread after it passes the card).
//! At full strength, with no preflash, it is the same photograph printed
//! with Print exposure `2^stops` times as long.
//!
//! A film scan, a slide and a lab scan have no paper: there the scan's linear
//! light is multiplied by `2^−stops` instead, before glare, gamut compression
//! and the output's curve. [`Pipeline::light_mask`](crate::pipeline::Pipeline)
//! is the one place that chooses.
//!
//! Brush adjustments may also set `edges: true` ("Keep to edges", Step 4 of
//! r33), refining the mask against the pre-Prep photograph
//! ([`spektrafilm_math::edge_mask`]) so strokes stop cleanly at rooflines,
//! trees and horizons without shifting when film, paper or Prep sliders change.
//!
//! Nothing that meters the photograph sees the adjustments: auto exposure,
//! the lab scanner's meter and a negative's Auto read it before the print.
//! An adjustment never changes the film side, so the GPU keeps it (ticket 41).

use serde::{Deserialize, Serialize};
use spektrafilm_math::{
    edge_mask::{EdgeGuide, EdgeParams, PreparedEdgeBrush},
    image::ImageBuf,
    light_mask::{self, Grid, Shape, Stroke},
};
use std::{collections::HashMap, sync::Arc};

/// The strongest adjustment, in stops either way.
pub const MAX_STOPS: f64 = 2.0;

/// What an adjustment acts on. Saved with each one, so that an edit keeps
/// its meaning if a later version acts elsewhere by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Acts {
    /// The paper's exposure.
    #[default]
    Print,
    /// A later version's; this one leaves it out.
    #[serde(other)]
    Unknown,
}

/// One adjustment. Deserializing validates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "UncheckedAdjustment")]
pub struct Adjustment {
    /// Above 0 burns (more light, a darker print), below 0 dodges.
    pub stops: f64,
    pub on: bool,
    pub acts: Acts,
    /// Keep brush strokes to edges in the photograph (ignored for gradients and
    /// ellipses). Omitted when false so existing sidecars stay byte-identical.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edges: bool,
    pub shape: Shape,
}

#[derive(Deserialize)]
struct UncheckedAdjustment {
    stops: f64,
    #[serde(default = "yes")]
    on: bool,
    #[serde(default)]
    acts: Acts,
    #[serde(default)]
    edges: bool,
    shape: Shape,
}

fn yes() -> bool {
    true
}

impl TryFrom<UncheckedAdjustment> for Adjustment {
    type Error = String;
    fn try_from(a: UncheckedAdjustment) -> Result<Self, String> {
        let adjustment = Adjustment { stops: a.stops, on: a.on, acts: a.acts, edges: a.edges, shape: a.shape };
        adjustment.validate()?;
        Ok(adjustment)
    }
}

impl Adjustment {
    pub fn validate(&self) -> Result<(), String> {
        if !(-MAX_STOPS..=MAX_STOPS).contains(&self.stops) {
            return Err(format!("An adjustment's strength must be within {MAX_STOPS} stops"));
        }
        self.shape.validate()
    }

    /// Whether it changes anything here.
    fn acts(&self) -> bool {
        self.on && self.stops != 0.0 && self.acts == Acts::Print && !self.shape.is_empty()
    }

    /// Whether this adjustment uses edge-following refinement.
    pub fn uses_edges(&self) -> bool {
        self.edges && matches!(self.shape, Shape::Brush { .. })
    }
}

/// More adjustments than anyone makes on one photograph.
pub const MAX_ADJUSTMENTS: usize = 200;

/// Exact bit-level key for a brush's strokes, so [`EdgeBrushCache`] reuses
/// guided-filter coefficients whenever `stops`, `on`, film, paper, or Prep
/// change without touching the brush geometry.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct StrokeListKey(Vec<u8>);

impl StrokeListKey {
    fn from_strokes(strokes: &[Stroke]) -> Self {
        let mut bytes = Vec::with_capacity(strokes.len() * 48);
        for s in strokes {
            bytes.extend((s.points.len() as u32).to_le_bytes());
            for p in &s.points {
                bytes.extend(p[0].to_bits().to_le_bytes());
                bytes.extend(p[1].to_bits().to_le_bytes());
            }
            bytes.extend(s.radius.to_bits().to_le_bytes());
            bytes.extend(s.softness.to_bits().to_le_bytes());
            bytes.push(u8::from(s.erase));
        }
        Self(bytes)
    }
}

/// Cache of [`PreparedEdgeBrush`] coefficient maps for a single source
/// [`EdgeGuide`]. Call [`Self::clear`] whenever the source photograph changes.
#[derive(Default)]
pub struct EdgeBrushCache {
    entries: HashMap<StrokeListKey, Arc<PreparedEdgeBrush>>,
    order: Vec<StrokeListKey>,
}

const MAX_CACHED_BRUSHES: usize = 64;

impl EdgeBrushCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn get_or_build(&mut self, strokes: &[Stroke], guide: &EdgeGuide) -> Option<Arc<PreparedEdgeBrush>> {
        let key = StrokeListKey::from_strokes(strokes);
        if let Some(hit) = self.entries.get(&key) {
            return Some(Arc::clone(hit));
        }
        let built = Arc::new(PreparedEdgeBrush::build(strokes, guide, EdgeParams::default())?);
        if self.entries.len() >= MAX_CACHED_BRUSHES {
            if let Some(oldest) = self.order.first().cloned() {
                self.order.remove(0);
                self.entries.remove(&oldest);
            }
        }
        self.order.push(key.clone());
        self.entries.insert(key, Arc::clone(&built));
        Some(built)
    }
}

/// Precomputed edge-following state for a [`DodgeBurn`] set on one photograph.
#[derive(Clone, Debug)]
struct PreparedEdges {
    guide: Arc<EdgeGuide>,
    brushes: Vec<Option<Arc<PreparedEdgeBrush>>>,
}

/// The adjustments of a photograph that change anything, ready for every
/// render of it. Cheap to clone.
#[derive(Clone, Debug)]
pub struct DodgeBurn {
    adjustments: Arc<[Adjustment]>,
    edges: Option<Arc<PreparedEdges>>,
}

impl PartialEq for DodgeBurn {
    fn eq(&self, other: &Self) -> bool {
        self.adjustments == other.adjustments
    }
}

/// Where the light is changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Light {
    /// The paper's exposure of the image: `× 2^stops`.
    Print,
    /// The scan's linear light, with no paper: `× 2^−stops`.
    Scan,
}

impl DodgeBurn {
    /// `None` when none of `adjustments` would change a pixel.
    pub fn new(adjustments: &[Adjustment]) -> Option<Self> {
        let acting: Vec<_> = adjustments.iter().filter(|a| a.acts()).cloned().collect();
        (!acting.is_empty()).then(|| DodgeBurn { adjustments: acting.into(), edges: None })
    }

    pub fn adjustments(&self) -> &[Adjustment] {
        &self.adjustments
    }

    /// Whether any acting adjustment uses edge-following refinement.
    pub fn needs_guide(&self) -> bool {
        self.adjustments.iter().any(Adjustment::uses_edges)
    }

    /// Whether edge-following coefficients have already been built for this set.
    pub fn has_prepared_edges(&self) -> bool {
        self.edges.is_some()
    }

    /// Precomputes guided-filter coefficients for all edge-following brush
    /// adjustments against `guide`, reusing any cached entries from `cache`.
    /// No-op if [`Self::needs_guide`] is false.
    pub fn with_edges(mut self, guide: Arc<EdgeGuide>, mut cache: Option<&mut EdgeBrushCache>) -> Self {
        if !self.needs_guide() {
            return self;
        }
        let brushes = self
            .adjustments
            .iter()
            .map(|a| {
                if !a.uses_edges() {
                    return None;
                }
                let Shape::Brush { strokes } = &a.shape else { return None };
                match cache.as_deref_mut() {
                    Some(c) => c.get_or_build(strokes, &guide),
                    None => PreparedEdgeBrush::build(strokes, &guide, EdgeParams::default()).map(Arc::new),
                }
            })
            .collect();
        self.edges = Some(Arc::new(PreparedEdges { guide, brushes }));
        self
    }

    /// The stops each pixel of `grid` gets using pure geometry, or `None`
    /// where none gets any.
    pub fn stops(&self, grid: &Grid) -> Option<Vec<f32>> {
        let list: Vec<_> = self.adjustments.iter().map(|a| (a.stops, &a.shape)).collect();
        light_mask::stops(&list, grid)
    }

    /// The stops each pixel of `grid` gets, refining any `edges: true` brush
    /// adjustments against the pre-Prep `pre_prep` image (sized `grid.size`).
    /// When no adjustment uses edges, runs the pure-geometry path with zero
    /// overhead.
    pub fn stops_with_image(
        &self,
        grid: &Grid,
        pre_prep: Option<&ImageBuf>,
        input_color_space: &str,
        decode_cctf: bool,
    ) -> Option<Vec<f32>> {
        if !self.needs_guide() {
            return self.stops(grid);
        }
        let Some(pre_prep) = pre_prep else {
            return self.stops(grid);
        };
        let owned_edges;
        let prepared = match &self.edges {
            Some(e) => e.as_ref(),
            None => {
                let guide = Arc::new(EdgeGuide::from_image(pre_prep, input_color_space, decode_cctf));
                let brushes = self
                    .adjustments
                    .iter()
                    .map(|a| {
                        if !a.uses_edges() {
                            return None;
                        }
                        let Shape::Brush { strokes } = &a.shape else { return None };
                        PreparedEdgeBrush::build(strokes, &guide, EdgeParams::default()).map(Arc::new)
                    })
                    .collect();
                owned_edges = PreparedEdges { guide, brushes };
                &owned_edges
            }
        };

        let (w, h) = (grid.size.0 as usize, grid.size.1 as usize);
        let mut total: Option<Vec<f32>> = None;
        for (adj, brush) in self.adjustments.iter().zip(&prepared.brushes) {
            if adj.stops == 0.0 {
                continue;
            }
            let cov = match brush {
                Some(edge_brush) => edge_brush.coverage(grid, pre_prep, &prepared.guide),
                None => adj.shape.coverage(grid),
            };
            let Some(c) = cov else { continue };
            let total = total.get_or_insert_with(|| vec![0.0; w * h]);
            let strength = adj.stops as f32;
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

    /// What each pixel of `grid`'s light is multiplied by (pure geometry), or
    /// `None` where nothing changes.
    pub fn light(&self, grid: &Grid, light: Light) -> Option<Vec<f32>> {
        let stops = self.stops(grid)?;
        Some(stops_to_light(stops, light))
    }

    /// What each pixel of `grid`'s light is multiplied by, using `pre_prep`
    /// for any edge-following brush adjustments.
    pub fn light_with_image(
        &self,
        grid: &Grid,
        light: Light,
        pre_prep: Option<&ImageBuf>,
        input_color_space: &str,
        decode_cctf: bool,
    ) -> Option<Vec<f32>> {
        let stops = self.stops_with_image(grid, pre_prep, input_color_space, decode_cctf)?;
        Some(stops_to_light(stops, light))
    }
}

fn stops_to_light(mut stops: Vec<f32>, light: Light) -> Vec<f32> {
    let sign = match light {
        Light::Print => 1.0,
        Light::Scan => -1.0,
    };
    for v in &mut stops {
        *v = (sign * f64::from(*v)).exp2() as f32;
    }
    stops
}

/// Checks a list from outside: each adjustment, and how many.
pub fn validate(adjustments: &[Adjustment]) -> Result<(), String> {
    if adjustments.len() > MAX_ADJUSTMENTS {
        return Err(format!("A photograph may have at most {MAX_ADJUSTMENTS} adjustments"));
    }
    adjustments.iter().try_for_each(Adjustment::validate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spektrafilm_math::light_mask::Stroke;

    fn dab(stops: f64) -> Adjustment {
        Adjustment {
            stops,
            on: true,
            acts: Acts::Print,
            edges: false,
            shape: Shape::Brush { strokes: vec![Stroke { points: vec![[0.5, 0.5]], radius: 0.2, softness: 0.0, erase: false }] },
        }
    }

    #[test]
    fn only_adjustments_that_change_something_count() {
        assert!(DodgeBurn::new(&[]).is_none());
        let mut off = dab(1.0);
        off.on = false;
        let mut later = dab(1.0);
        later.acts = Acts::Unknown;
        assert!(DodgeBurn::new(&[off, dab(0.0), later]).is_none());
        assert_eq!(DodgeBurn::new(&[dab(1.0), dab(0.0)]).unwrap().adjustments().len(), 1);
    }

    #[test]
    fn burning_gives_the_paper_more_light_and_the_scan_less() {
        let db = DodgeBurn::new(&[dab(1.0), dab(-0.5)]).unwrap();
        let grid = Grid::whole(40, 40);
        let print = db.light(&grid, Light::Print).unwrap();
        let scan = db.light(&grid, Light::Scan).unwrap();
        assert_eq!(print[20 * 40 + 20], 0.5f64.exp2() as f32);
        assert_eq!(scan[20 * 40 + 20], (-0.5f64).exp2() as f32);
        assert_eq!((print[0], scan[0]), (1.0, 1.0));
    }

    #[test]
    fn a_saved_adjustment_reads_back_and_is_checked() {
        let text = r#"{"stops":-0.7,"acts":"print","shape":{"kind":"gradient","full":[0.5,0.1],"none":[0.5,0.4]}}"#;
        let a: Adjustment = serde_json::from_str(text).unwrap();
        assert!(a.on && a.acts == Acts::Print && a.stops == -0.7 && !a.edges);
        // When edges is false, it is omitted from serialization.
        let serialized = serde_json::to_string(&a).unwrap();
        assert!(!serialized.contains("edges"), "{serialized}");

        let with_edges = r#"{"stops":0.5,"acts":"print","edges":true,"shape":{"kind":"brush","strokes":[{"points":[[0.5,0.5]],"radius":0.1,"softness":0.5}]}}"#;
        let b: Adjustment = serde_json::from_str(with_edges).unwrap();
        assert!(b.edges && b.uses_edges());
        assert!(serde_json::to_string(&b).unwrap().contains(r#""edges":true"#));

        let future = r#"{"stops":1,"acts":"scene","shape":{"kind":"gradient","full":[0.5,0.1],"none":[0.5,0.4]}}"#;
        assert_eq!(serde_json::from_str::<Adjustment>(future).unwrap().acts, Acts::Unknown);
        assert!(serde_json::from_str::<Adjustment>(&text.replace("-0.7", "2.5")).is_err());
    }

    #[test]
    fn edge_cache_reuses_coefficients_when_stops_change() {
        let img = ImageBuf::from_data(64, 40, vec![0.2 as spektrafilm_math::Scalar; 64 * 40 * 3]);
        let guide = Arc::new(EdgeGuide::from_image(&img, "sRGB", false));
        let mut cache = EdgeBrushCache::new();
        let mut a = dab(0.5);
        a.edges = true;
        let _db1 = DodgeBurn::new(&[a.clone()]).unwrap().with_edges(Arc::clone(&guide), Some(&mut cache));
        assert_eq!(cache.len(), 1);
        a.stops = 1.5;
        let _db2 = DodgeBurn::new(&[a]).unwrap().with_edges(guide, Some(&mut cache));
        assert_eq!(cache.len(), 1, "changing stops must reuse cached coefficients");
    }
}
