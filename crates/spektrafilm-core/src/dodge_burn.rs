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
//! Nothing that meters the photograph sees the adjustments: auto exposure,
//! the lab scanner's meter and a negative's Auto read it before the print.
//! An adjustment never changes the film side, so the GPU keeps it (ticket 41).

use serde::{Deserialize, Serialize};
use spektrafilm_math::light_mask::{self, Grid, Shape};
use std::sync::Arc;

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
    pub shape: Shape,
}

#[derive(Deserialize)]
struct UncheckedAdjustment {
    stops: f64,
    #[serde(default = "yes")]
    on: bool,
    #[serde(default)]
    acts: Acts,
    shape: Shape,
}

fn yes() -> bool {
    true
}

impl TryFrom<UncheckedAdjustment> for Adjustment {
    type Error = String;
    fn try_from(a: UncheckedAdjustment) -> Result<Self, String> {
        let adjustment = Adjustment { stops: a.stops, on: a.on, acts: a.acts, shape: a.shape };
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
}

/// More adjustments than anyone makes on one photograph.
pub const MAX_ADJUSTMENTS: usize = 200;

/// The adjustments of a photograph that change anything, ready for every
/// render of it. Cheap to clone.
#[derive(Clone, Debug, PartialEq)]
pub struct DodgeBurn(Arc<[Adjustment]>);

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
        (!acting.is_empty()).then(|| DodgeBurn(acting.into()))
    }

    pub fn adjustments(&self) -> &[Adjustment] {
        &self.0
    }

    /// The stops each pixel of `grid` gets, or `None` where none gets any.
    pub fn stops(&self, grid: &Grid) -> Option<Vec<f32>> {
        let list: Vec<_> = self.0.iter().map(|a| (a.stops, &a.shape)).collect();
        light_mask::stops(&list, grid)
    }

    /// What each pixel of `grid`'s light is multiplied by, or `None` where
    /// nothing changes.
    pub fn light(&self, grid: &Grid, light: Light) -> Option<Vec<f32>> {
        let mut stops = self.stops(grid)?;
        let sign = match light {
            Light::Print => 1.0,
            Light::Scan => -1.0,
        };
        for v in &mut stops {
            *v = (sign * f64::from(*v)).exp2() as f32;
        }
        Some(stops)
    }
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
        assert!(a.on && a.acts == Acts::Print && a.stops == -0.7);
        let future = r#"{"stops":1,"acts":"scene","shape":{"kind":"gradient","full":[0.5,0.1],"none":[0.5,0.4]}}"#;
        assert_eq!(serde_json::from_str::<Adjustment>(future).unwrap().acts, Acts::Unknown);
        assert!(serde_json::from_str::<Adjustment>(&text.replace("-0.7", "2.5")).is_err());
    }
}
