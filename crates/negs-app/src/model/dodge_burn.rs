//! Retouch › Dodge & Burn (handoff r33, step 3): the adjustments of the
//! open photograph, the one selected, and the tool in hand. Each stroke,
//! drag and change is one undo step, as in Heal. What they do to the print
//! is the engine's (`spektrafilm_core::dodge_burn`).

use std::sync::Arc;

use serde_json::json;

use super::retouch::RetouchTab;
use super::{Model, dirty};
use crate::crop::Size;
use crate::dodge_burn::{self as db, Adjustment, Shape, Stroke, Tool};
use crate::{engine, host, repair};
use crate::state::EditState;

/// A downsampled stops map computed by the helper (`dodge_burn_mask`) so Show
/// mask renders the real edge-following mask.
#[derive(Clone, Debug)]
pub struct MaskMap {
    pub key: String,
    pub width: u32,
    pub height: u32,
    pub stops: Vec<f32>,
}

/// Keys and sliders that repeat: changes in a row to one adjustment are
/// one undo step.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Step {
    Strength,
    Softness,
    Nudge,
}

pub(super) struct Burn {
    /// The selected adjustment, an index into the edit's.
    pub(super) selected: Option<usize>,
    /// A new adjustment burns (or dodges), as last chosen.
    burn: bool,
    tool: Tool,
    /// A new adjustment's strength, in stops.
    next: f64,
    /// A new brush adjustment keeps to edges, as last chosen (defaults off).
    edges: bool,
    mask: bool,
    /// Last edge-following Show mask map returned by the helper.
    pub(super) mask_map: Option<Arc<MaskMap>>,
    /// Key of an in-flight `dodge_burn_mask` request, if any.
    pub(super) mask_pending: Option<String>,
    pub(super) step: Option<(Step, usize, u64)>,
}

impl Default for Burn {
    fn default() -> Self {
        Self {
            selected: None,
            burn: true,
            tool: Tool::Brush,
            next: db::NEW_STOPS,
            edges: false,
            mask: false,
            mask_map: None,
            mask_pending: None,
            step: None,
        }
    }
}

/// `shape` moved by `dx`, `dy`, fractions of the photograph.
pub fn moved(shape: &Shape, dx: f64, dy: f64) -> Shape {
    let at = |p: [f64; 2]| [db::rounded(p[0] + dx), db::rounded(p[1] + dy)];
    match shape {
        Shape::Brush { strokes } => {
            Shape::Brush { strokes: strokes.iter().map(|s| Stroke { points: s.points.iter().map(|&p| at(p)).collect(), ..s.clone() }).collect() }
        }
        Shape::Gradient { full, none } => Shape::Gradient { full: at(*full), none: at(*none) },
        Shape::Ellipse { centre, radii, angle, softness, outside } => {
            Shape::Ellipse { centre: at(*centre), radii: *radii, angle: *angle, softness: *softness, outside: *outside }
        }
    }
}

impl Model {
    // MARK: The tool

    /// Dodge & Burn is in the hand: Retouch shows its pane over a photograph.
    pub fn dodging_and_burning(&self) -> bool {
        self.retouching() && self.retouch.tab == RetouchTab::DodgeBurn
    }

    pub fn adjustments(&self) -> &[Adjustment] {
        &self.state.dodge_burn
    }

    pub fn selected_adjustment(&self) -> Option<usize> {
        self.retouch.burn.selected.filter(|&i| i < self.state.dodge_burn.len())
    }

    fn selected_ref(&self) -> Option<&Adjustment> {
        self.selected_adjustment().map(|i| &self.state.dodge_burn[i])
    }

    /// The tool, the side and the strength follow the adjustment chosen.
    pub fn select_adjustment(&mut self, adjustment: Option<usize>) {
        let adjustment = adjustment.filter(|&i| i < self.state.dodge_burn.len());
        if self.retouch.burn.selected == adjustment {
            return;
        }
        self.retouch.burn.selected = adjustment;
        if let Some(a) = self.selected_ref().cloned() {
            self.retouch.burn.tool = a.tool();
            if a.stops != 0.0 {
                self.retouch.burn.burn = a.stops > 0.0;
            }
            if matches!(a.shape, Shape::Brush { .. }) {
                self.retouch.burn.edges = a.edges;
            }
        }
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        self.ensure_edge_mask();
    }

    /// N: the next stroke or drag starts another adjustment.
    pub fn new_adjustment(&mut self) {
        self.select_adjustment(None);
    }

    pub fn burn_tool(&self) -> Tool {
        self.selected_ref().map_or(self.retouch.burn.tool, Adjustment::tool)
    }

    /// Another shape is another adjustment.
    pub fn choose_burn_tool(&mut self, tool: Tool) {
        if self.selected_ref().is_some_and(|a| a.tool() != tool) {
            self.select_adjustment(None);
        }
        self.retouch.burn.tool = tool;
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
    }

    /// Burning, not dodging: the chosen adjustment's, or the next one's.
    pub fn burns(&self) -> bool {
        match self.selected_ref() {
            Some(a) if a.stops != 0.0 => a.stops > 0.0,
            _ => self.retouch.burn.burn,
        }
    }

    /// Dodge or Burn, and D: the chosen adjustment turns over too.
    pub fn choose_burn(&mut self, burn: bool) {
        self.retouch.burn.burn = burn;
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        let Some(i) = self.selected_adjustment() else { return };
        let stops = self.state.dodge_burn[i].stops;
        if stops != 0.0 && (stops > 0.0) != burn {
            let mut next = self.state.clone();
            next.dodge_burn[i].stops = -stops;
            self.apply(next, if burn { "Burn" } else { "Dodge" });
        }
    }

    pub fn toggle_burn(&mut self) {
        self.choose_burn(!self.burns());
    }

    /// The strength slider: the chosen adjustment's stops, or the next one's.
    pub fn burn_stops(&self) -> f64 {
        self.selected_ref().map_or(if self.retouch.burn.burn { self.retouch.burn.next } else { -self.retouch.burn.next }, |a| a.stops)
    }

    pub fn set_burn_stops(&mut self, stops: f64) {
        let stops = db::clamp_stops(stops);
        if stops != 0.0 {
            self.retouch.burn.burn = stops > 0.0;
        }
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        match self.selected_adjustment() {
            Some(i) => {
                let mut next = self.state.clone();
                next.dodge_burn[i].stops = stops;
                self.step_adjustment(Step::Strength, i, next, "Change Strength");
            }
            None => self.retouch.burn.next = stops.abs(),
        }
    }

    /// An edit of adjustment `i` that a held or repeated key, or a slider's
    /// drag, may carry on.
    fn step_adjustment(&mut self, step: Step, i: usize, next: EditState, action: &'static str) {
        if next == self.state {
            return;
        }
        if self.interacting() || self.retouch.burn.step == Some((step, i, self.revision)) {
            self.replace_state(next);
        } else {
            self.apply(next, action);
        }
        self.retouch.burn.step = Some((step, i, self.revision));
    }

    // MARK: The brush

    pub fn burn_radius(&self) -> f64 {
        db::clamp_radius(self.prefs.burn_radius)
    }

    /// The size slider, `,` `.` and ⌥-scroll. Strokes made keep their size.
    pub fn set_burn_radius(&mut self, radius: f64) {
        self.prefs.burn_radius = db::clamp_radius(radius);
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        if !self.interacting() {
            self.prefs.save();
        }
    }

    pub fn step_burn_brush(&mut self, larger: bool) {
        self.scale_burn_brush(if larger { db::RADIUS_STEP } else { 1.0 / db::RADIUS_STEP });
    }

    pub fn scale_burn_brush(&mut self, factor: f64) {
        self.set_burn_radius(self.burn_radius() * factor);
    }

    /// The softness slider shows for the brush and a chosen oval.
    pub fn burn_softness_shows(&self) -> bool {
        match self.selected_ref() {
            Some(a) => matches!(a.shape, Shape::Brush { .. } | Shape::Ellipse { .. }),
            None => self.retouch.burn.tool == Tool::Brush,
        }
    }

    /// The chosen oval's softness, or the brush's.
    pub fn burn_softness(&self) -> f64 {
        match self.selected_ref().map(|a| &a.shape) {
            Some(Shape::Ellipse { softness, .. }) => *softness,
            _ => db::clamp_softness(self.prefs.burn_softness),
        }
    }

    pub fn set_burn_softness(&mut self, softness: f64) {
        let softness = db::clamp_softness(softness);
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        if let Some(i) = self.selected_adjustment()
            && let Shape::Ellipse { .. } = self.state.dodge_burn[i].shape
        {
            let mut next = self.state.clone();
            if let Shape::Ellipse { softness: s, .. } = &mut next.dodge_burn[i].shape {
                *s = softness;
            }
            return self.step_adjustment(Step::Softness, i, next, "Change Softness");
        }
        self.prefs.burn_softness = softness;
        if !self.interacting() {
            self.prefs.save();
        }
    }

    /// `<` and `>`.
    pub fn step_burn_softness(&mut self, softer: bool) {
        let step = if softer { db::SOFTNESS_STEP } else { -db::SOFTNESS_STEP };
        self.set_burn_softness(self.burn_softness() + step);
    }

    /// The Keep to edges tick box shows for brush adjustments and the brush tool.
    pub fn burn_edges_shows(&self) -> bool {
        match self.selected_ref() {
            Some(a) => matches!(a.shape, Shape::Brush { .. }),
            None => self.retouch.burn.tool == Tool::Brush,
        }
    }

    /// Whether the selected brush (or the next brush) keeps to edges.
    pub fn burn_edges(&self) -> bool {
        match self.selected_ref() {
            Some(a) if matches!(a.shape, Shape::Brush { .. }) => a.edges,
            _ => self.retouch.burn.edges,
        }
    }

    pub fn set_burn_edges(&mut self, on: bool) {
        self.retouch.burn.edges = on;
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        if let Some(i) = self.selected_adjustment()
            && matches!(self.state.dodge_burn[i].shape, Shape::Brush { .. })
            && self.state.dodge_burn[i].edges != on
        {
            let mut next = self.state.clone();
            next.dodge_burn[i].edges = on;
            self.apply(next, "Keep to Edges");
        }
        self.ensure_edge_mask();
    }

    /// The chosen oval works outside itself; None for any other.
    pub fn burn_outside(&self) -> Option<bool> {
        match self.selected_ref().map(|a| &a.shape) {
            Some(Shape::Ellipse { outside, .. }) => Some(*outside),
            _ => None,
        }
    }

    pub fn set_burn_outside(&mut self, on: bool) {
        let Some(i) = self.selected_adjustment() else { return };
        let mut next = self.state.clone();
        if let Shape::Ellipse { outside, .. } = &mut next.dodge_burn[i].shape {
            *outside = on;
        }
        self.apply(next, "Outside the Oval");
    }

    // MARK: Painting and drawing

    /// The photograph's size, in which strokes and shapes are measured.
    pub fn burn_size(&self) -> Size {
        self.image_size
    }

    /// A stroke let go: into the chosen brush adjustment, or a new one. With
    /// ⌥ it rubs out of the chosen one, and needs one.
    pub fn paint(&mut self, points: &[[f64; 2]], erase: bool) {
        if points.is_empty() || !self.dodging_and_burning() {
            return;
        }
        let (size, radius) = (self.burn_size(), self.burn_radius());
        let mut tolerance = (radius * size.width.max(size.height) * 0.1).max(0.5);
        let mut simple = repair::simplified(points, size, tolerance);
        while simple.len() > db::MAX_POINTS {
            tolerance *= 2.0;
            simple = repair::simplified(points, size, tolerance);
        }
        let stroke = Stroke { points: simple, radius: db::rounded(radius), softness: self.brush_softness(), erase };
        let mut next = self.state.clone();
        match self.selected_adjustment() {
            Some(i) if matches!(next.dodge_burn[i].shape, Shape::Brush { .. }) => {
                let Shape::Brush { strokes } = &mut next.dodge_burn[i].shape else { unreachable!() };
                if strokes.len() >= db::MAX_STROKES {
                    return self.too_many("This adjustment has as many strokes as it can hold.", "Press N to start another adjustment.");
                }
                strokes.push(stroke);
                let action = if erase { "Rub Out" } else if next.dodge_burn[i].stops < 0.0 { "Dodge" } else { "Burn" };
                self.apply(next, action);
            }
            _ if erase => {}
            _ => {
                self.add_adjustment(Shape::Brush { strokes: vec![stroke] });
            }
        }
    }

    /// A stroke's softness is the brush's, whatever is chosen.
    pub fn brush_softness(&self) -> f64 {
        db::clamp_softness(self.prefs.burn_softness)
    }

    fn too_many(&mut self, title: &str, detail: &str) {
        self.notice = Some((title.into(), detail.into()));
        self.mark(dirty::ERROR);
    }

    fn new_from(&self, shape: Shape) -> Adjustment {
        let stops = if self.retouch.burn.burn { self.retouch.burn.next } else { -self.retouch.burn.next };
        let mut a = Adjustment::new(stops, shape);
        if matches!(a.shape, Shape::Brush { .. }) {
            a.edges = self.retouch.burn.edges;
        }
        a
    }

    /// A new adjustment, chosen, as one undo step.
    fn add_adjustment(&mut self, shape: Shape) -> Option<usize> {
        if self.state.dodge_burn.len() >= db::MAX_ADJUSTMENTS {
            self.too_many("This photograph has as many adjustments as it can hold.", "Remove one to make another.");
            return None;
        }
        let adjustment = self.new_from(shape);
        let action = if adjustment.stops < 0.0 { "Dodge" } else { "Burn" };
        let mut next = self.state.clone();
        next.dodge_burn.push(adjustment);
        let i = next.dodge_burn.len() - 1;
        self.apply(next, action);
        self.retouch.burn.selected = Some(i);
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        Some(i)
    }

    /// A gradient or oval being dragged out: a new adjustment, chosen.
    /// Between `begin_interaction` and `end_adjustment_drag`.
    pub fn add_adjustment_live(&mut self, shape: Shape) -> Option<usize> {
        if self.state.dodge_burn.len() >= db::MAX_ADJUSTMENTS || !self.dodging_and_burning() {
            return None;
        }
        let mut next = self.state.clone();
        next.dodge_burn.push(self.new_from(shape));
        self.replace_state(next);
        let i = self.state.dodge_burn.len() - 1;
        self.retouch.burn.selected = Some(i);
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        Some(i)
    }

    /// Adjustment `i`'s shape, as dragged. Between `begin_interaction` and
    /// `end_adjustment_drag`.
    pub fn shape_adjustment_live(&mut self, i: usize, shape: Shape) {
        if i >= self.state.dodge_burn.len() || shape.validate().is_err() {
            return;
        }
        let mut next = self.state.clone();
        next.dodge_burn[i].shape = shape;
        if next != self.state {
            self.replace_state(next);
        }
    }

    pub fn end_adjustment_drag(&mut self, action: &'static str) {
        self.end_interaction(action);
    }

    /// The arrow keys: the chosen adjustment, by fractions of the photograph.
    pub fn nudge_adjustment(&mut self, dx: f64, dy: f64) {
        let Some(i) = self.selected_adjustment() else { return };
        let mut next = self.state.clone();
        next.dodge_burn[i].shape = moved(&next.dodge_burn[i].shape, dx, dy);
        self.step_adjustment(Step::Nudge, i, next, "Move Adjustment");
    }

    // MARK: The list

    pub fn toggle_adjustment(&mut self, i: usize) {
        if i >= self.state.dodge_burn.len() {
            return;
        }
        let mut next = self.state.clone();
        next.dodge_burn[i].on = !next.dodge_burn[i].on;
        let action = if next.dodge_burn[i].on { "Switch Adjustment On" } else { "Switch Adjustment Off" };
        self.apply(next, action);
    }

    pub fn remove_adjustment(&mut self, i: usize) {
        if i >= self.state.dodge_burn.len() {
            return;
        }
        let mut next = self.state.clone();
        next.dodge_burn.remove(i);
        self.apply(next, "Remove Adjustment");
    }

    pub fn remove_selected_adjustment(&mut self) {
        if let Some(i) = self.selected_adjustment() {
            self.remove_adjustment(i);
        }
    }

    // MARK: Showing

    /// M: the part being changed, tinted.
    pub fn shows_mask(&self) -> bool {
        self.retouch.burn.mask && self.dodging_and_burning()
    }

    pub fn toggle_mask(&mut self) {
        self.retouch.burn.mask = !self.retouch.burn.mask;
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        self.ensure_edge_mask();
    }

    /// The adjustments Show mask visualises: the chosen one (forced on, and
    /// given a unit sign if at 0 stops), or every adjustment when none is chosen.
    pub fn mask_adjustments(&self) -> Vec<Adjustment> {
        match self.selected_adjustment() {
            Some(i) => {
                let mut a = self.state.dodge_burn[i].clone();
                a.on = true;
                if a.stops == 0.0 {
                    a.stops = if self.burns() { 1.0 } else { -1.0 };
                }
                vec![a]
            }
            None => self.state.dodge_burn.clone(),
        }
    }

    /// Key and adjustments when Show mask needs the helper's pre-Prep edge
    /// guide (`edges: true` on at least one displayed brush). `None` when pure
    /// geometry suffices locally.
    pub fn mask_map_key(&self) -> Option<(String, Vec<Adjustment>)> {
        let adjustments = self.mask_adjustments();
        if !adjustments.iter().any(|a| a.acts() && a.edges && matches!(a.shape, Shape::Brush { .. })) {
            return None;
        }
        let source = self.source.as_ref()?;
        let params = &self.render_state().params;
        let key = json!({
            "source": source,
            "gen": self.source_generation,
            "repairs": &self.state.repairs,
            "wb": crate::json::get(params, "io.raw_white_balance"),
            "lens": crate::json::get(params, "io.lens_correction"),
            "interp": crate::json::get(params, "io.input_interpretation"),
            "adjustments": &adjustments,
        })
        .to_string();
        Some((key, adjustments))
    }

    /// The cached helper mask map, if any, and whether it matches the current
    /// state.
    pub fn edge_mask_map(&self) -> Option<Arc<MaskMap>> {
        self.retouch.burn.mask_map.clone()
    }

    /// Requests a ~512 px edge-following stops map from the helper whenever
    /// Show mask is on and any displayed brush uses `edges: true`.
    pub fn ensure_edge_mask(&mut self) {
        if !self.shows_mask() {
            return;
        }
        let Some((key, adjustments)) = self.mask_map_key() else { return };
        if self.retouch.burn.mask_map.as_ref().is_some_and(|m| m.key == key)
            || self.retouch.burn.mask_pending.as_deref() == Some(key.as_str())
        {
            return;
        }
        let (Some(source), Some(engine)) = (self.source.clone(), self.engine.clone()) else { return };
        let generation = self.source_generation;
        let output_path = engine.directory().join(format!("burn-mask-{}.f32", engine::unique_id()));
        let command = json!({
            "command": "dodge_burn_mask",
            "input": source,
            "source_generation": generation,
            "params": self.render_state().params,
            "repairs": self.state.repairs,
            "dodge_burn": adjustments,
            "long_side": 512,
            "output_path": output_path,
        });
        self.retouch.burn.mask_pending = Some(key.clone());
        engine.request(command, engine::timeout_for("dodge_burn_mask"), move |result| {
            let loaded = result.and_then(|(_, r)| {
                let w = r["width"].as_u64().unwrap_or(0) as u32;
                let h = r["height"].as_u64().unwrap_or(0) as u32;
                let empty = r["empty"].as_bool().unwrap_or(false);
                let stops = if empty {
                    Vec::new()
                } else {
                    let bytes = std::fs::read(&output_path)?;
                    bytes
                        .chunks_exact(4)
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                        .collect()
                };
                let _ = std::fs::remove_file(&output_path);
                Ok((w, h, stops))
            });
            let _ = std::fs::remove_file(&output_path);
            host::post(move |model: &mut Model| {
                if model.retouch.burn.mask_pending.as_deref() == Some(key.as_str()) {
                    model.retouch.burn.mask_pending = None;
                }
                if let Ok((width, height, stops)) = loaded {
                    model.retouch.burn.mask_map = Some(Arc::new(MaskMap { key: key.clone(), width, height, stops }));
                    model.mark(dirty::CANVAS);
                }
                model.ensure_edge_mask();
            });
        });
    }

    /// Printed on paper: Dodge & Burn changes the print. Otherwise the scan.
    pub fn burn_prints(&self) -> bool {
        db::prints(&self.state)
    }
}
