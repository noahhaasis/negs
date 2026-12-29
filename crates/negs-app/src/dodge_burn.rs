//! Dodging and burning as the app keeps it (Retouch › Dodge & Burn,
//! `docs/dodge-burn.md`): adjustments, each a shape and how many stops
//! more or less light the print gets under it. Fractions of the unrotated
//! photograph, as the crop and the repairs, so they turn with it. They
//! belong to their photograph: never in a preset, and in copied edits only
//! when asked for.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use spektrafilm_math::light_mask::{Grid, MAX_POINTS, MAX_STROKES, Shape, Stroke};

use crate::state::EditState;

/// The strength runs from dodging two stops to burning two.
pub const MAX_STOPS: f64 = 2.0;
/// The strength slider's step; it rests at 0.
pub const STOPS_STEP: f64 = 0.05;
/// A new adjustment's strength: half a stop.
pub const NEW_STOPS: f64 = 0.5;
/// The most adjustments the helper takes.
pub const MAX_ADJUSTMENTS: usize = 200;

/// The brush's radius, as fractions of the long side: 8 to 400 px of a
/// 1600 px picture, and 100 to start with, as in the prototype.
pub const MIN_RADIUS: f64 = 8.0 / 1600.0;
pub const MAX_RADIUS: f64 = 400.0 / 1600.0;
pub const DEFAULT_RADIUS: f64 = 100.0 / 1600.0;
pub const RADIUS_STEP: f64 = 1.15;
pub const DEFAULT_SOFTNESS: f64 = 0.85;
pub const ELLIPSE_SOFTNESS: f64 = 0.8;
pub const SOFTNESS_STEP: f64 = 0.05;

/// What an adjustment acts on: the print's exposure. A scan with no paper
/// takes the same stops on its own light. Saved with each adjustment, so a
/// later version can tell these from ones that act on something else.
pub const ACTS_ON_PRINT: &str = "print";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Adjustment {
    /// Stops more light on the paper: burning above 0, dodging below.
    pub stops: f64,
    #[serde(default = "yes")]
    pub on: bool,
    #[serde(default = "print")]
    pub acts: String,
    /// Keep brush strokes to edges in the photograph.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edges: bool,
    pub shape: Shape,
    /// What a newer version keeps with an adjustment.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

fn yes() -> bool {
    true
}

fn print() -> String {
    ACTS_ON_PRINT.into()
}

/// The tools: which shape a new adjustment takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Brush,
    Gradient,
    Ellipse,
}

impl Tool {
    pub const ALL: [Tool; 3] = [Tool::Brush, Tool::Gradient, Tool::Ellipse];

    pub fn word(self) -> &'static str {
        crate::i18n::tr_static(match self {
            Tool::Brush => "Brush",
            Tool::Gradient => "Gradient",
            Tool::Ellipse => "Ellipse",
        })
    }

    pub fn of(shape: &Shape) -> Self {
        match shape {
            Shape::Brush { .. } => Tool::Brush,
            Shape::Gradient { .. } => Tool::Gradient,
            Shape::Ellipse { .. } => Tool::Ellipse,
        }
    }
}

impl Adjustment {
    pub fn new(stops: f64, shape: Shape) -> Self {
        Self { stops: clamp_stops(stops), on: true, acts: print(), edges: false, shape, other: Map::new() }
    }

    /// "Burn 0.7", "Dodge 0.5": words, not a sign.
    pub fn label(&self) -> String {
        label(self.stops)
    }

    pub fn tool(&self) -> Tool {
        Tool::of(&self.shape)
    }

    /// It changes the picture: on, some strength, something drawn, and on
    /// the print (one this version can't read changes nothing).
    pub fn acts(&self) -> bool {
        self.on && self.stops != 0.0 && self.acts == ACTS_ON_PRINT && !self.shape.is_empty()
    }
}

pub fn label(stops: f64) -> String {
    if stops == 0.0 {
        return "No change".into();
    }
    let amount = format!("{:.2}", stops.abs());
    let amount = amount.strip_suffix('0').unwrap_or(&amount);
    format!("{} {amount}", if stops > 0.0 { "Burn" } else { "Dodge" })
}

/// To the slider's steps, within two stops; a hair off 0 is 0.
pub fn clamp_stops(stops: f64) -> f64 {
    if !stops.is_finite() {
        return 0.0;
    }
    let stepped = (stops.clamp(-MAX_STOPS, MAX_STOPS) / STOPS_STEP).round() * STOPS_STEP;
    let rounded = (stepped * 100.0).round() / 100.0;
    if rounded.abs() < 0.04 { 0.0 } else { rounded }
}

pub fn clamp_radius(radius: f64) -> f64 {
    if radius.is_finite() { radius.clamp(MIN_RADIUS, MAX_RADIUS) } else { DEFAULT_RADIUS }
}

pub fn clamp_softness(softness: f64) -> f64 {
    if softness.is_finite() { (softness.clamp(0.0, 1.0) * 100.0).round() / 100.0 } else { DEFAULT_SOFTNESS }
}

/// The size slider's place, 0…1: each step grows the brush by one share.
pub fn size_fraction(radius: f64) -> f64 {
    (clamp_radius(radius) / MIN_RADIUS).ln() / (MAX_RADIUS / MIN_RADIUS).ln()
}

pub fn size_at(fraction: f64) -> f64 {
    clamp_radius(MIN_RADIUS * (MAX_RADIUS / MIN_RADIUS).powf(fraction.clamp(0.0, 1.0)))
}

/// Adds `adjustments` to a helper command, when there are any: without
/// them a render's key and picture stay what they were.
pub fn add_to(command: &mut Value, adjustments: &[Adjustment]) {
    if !adjustments.is_empty() {
        command["dodge_burn"] = serde_json::json!(adjustments);
    }
}

/// The edit is printed on paper: not a film scan, a slide or a lab scan,
/// where dodging and burning change the scan's light instead.
pub fn prints(state: &EditState) -> bool {
    let params = &state.params;
    let converts = crate::json::get(params, crate::negative::ROUTE_PATH).as_str() == Some(crate::negative::ROUTE);
    !crate::state::lab_scan_active(params) && !(crate::json::boolean(crate::json::get(params, "io.scan_film")) && !converts)
}

/// The stops each place gets, `width` × `height` over the whole
/// photograph, from the adjustments that act; None where nothing does.
/// For Show mask.
pub fn stops_map(adjustments: &[Adjustment], width: u32, height: u32) -> Option<Vec<f32>> {
    let acting: Vec<(f64, &Shape)> = adjustments.iter().filter(|a| a.acts()).map(|a| (a.stops, &a.shape)).collect();
    if acting.is_empty() {
        return None;
    }
    spektrafilm_math::light_mask::stops(&acting, &Grid::whole(width, height))
}

/// Six places: short in the sidecar, and finer than any photograph.
pub fn rounded(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brush() -> Shape {
        Shape::Brush { strokes: vec![Stroke { points: vec![[0.5, 0.5]], radius: 0.05, softness: 0.85, erase: false }] }
    }

    #[test]
    fn labels_are_words() {
        assert_eq!(label(0.7), "Burn 0.7");
        assert_eq!(label(-0.5), "Dodge 0.5");
        assert_eq!(label(0.05), "Burn 0.05");
        assert_eq!(label(-2.0), "Dodge 2.0");
        assert_eq!(label(0.0), "No change");
    }

    #[test]
    fn strength_steps_rest_at_nothing() {
        assert_eq!(clamp_stops(0.52), 0.5);
        assert_eq!(clamp_stops(0.02), 0.0);
        assert_eq!(clamp_stops(0.03), 0.05);
        assert_eq!(clamp_stops(-3.0), -2.0);
        assert_eq!(clamp_stops(f64::NAN), 0.0);
        assert_eq!(clamp_stops(0.15), 0.15);
    }

    #[test]
    fn what_a_newer_version_keeps_stays() {
        let text = r#"{"stops":0.5,"on":true,"acts":"print","shape":{"kind":"brush","strokes":[{"points":[[0.5,0.5]],"radius":0.05,"softness":0.85}]},"keepToEdges":true}"#;
        let a: Adjustment = serde_json::from_str(text).unwrap();
        assert_eq!(a.other["keepToEdges"], Value::Bool(true));
        let back = serde_json::to_value(&a).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(text).unwrap());
        // One acting on something else changes nothing here.
        let other: Adjustment = serde_json::from_str(&text.replace("\"print\"", "\"scene\"")).unwrap();
        assert!(!other.acts());
    }

    #[test]
    fn the_command_carries_them_only_when_there_are_some() {
        let mut command = serde_json::json!({"command": "render"});
        add_to(&mut command, &[]);
        assert!(command.get("dodge_burn").is_none());
        add_to(&mut command, &[Adjustment::new(0.5, brush())]);
        assert_eq!(command["dodge_burn"][0]["acts"], "print");
        assert_eq!(command["dodge_burn"][0]["shape"]["kind"], "brush");
    }

    #[test]
    fn the_mask_shows_the_acting_ones() {
        let mut a = Adjustment::new(1.0, brush());
        assert!(stops_map(std::slice::from_ref(&a), 64, 32).unwrap()[16 * 64 + 32] > 0.9);
        a.on = false;
        assert!(stops_map(&[a], 64, 32).is_none());
    }
}
