//! Retouch › Heal (handoff r33, step 2): the repairs of the open
//! photograph, the one selected, and the brush in hand. A repair is an edit
//! like any other, one undo step each, but its source is the helper's
//! choice (`heal_sources`), so a stroke waits a moment for it, outlined.

use std::collections::VecDeque;

use serde_json::{Value, json};

use super::{Model, Pane, Rendered, dirty};
use crate::crop::Size;
use crate::engine;
use crate::host;
use crate::json;
use crate::repair::{self, Repair};
use crate::state::{self, EditState};

/// A stroke drawn and not yet a repair: the helper is finding its source.
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub points: Vec<[f64; 2]>,
    pub radius: f64,
}

/// The places a repair could copy from, best first, for R.
struct Alternatives {
    points: Vec<[f64; 2]>,
    radius: f64,
    found: Vec<[f64; 2]>,
}

/// Keys that repeat: presses in a row on one repair are one undo step.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    Size,
    Nudge,
}

/// Retouch's two tools, each a word at the top of its pane.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RetouchTab {
    #[default]
    Heal,
    DodgeBurn,
}

#[derive(Default)]
pub struct Retouch {
    pub(super) tab: RetouchTab,
    pub(super) burn: super::dodge_burn::Burn,
    /// The selected repair, an index into the edit's.
    selected: Option<usize>,
    dust: bool,
    pending: VecDeque<Stroke>,
    /// A `heal_sources` request for the first pending stroke is running.
    finding: bool,
    alternatives: Option<Alternatives>,
    /// The last repeated key: what, on which repair, and the edit it left.
    step: Option<(Step, usize, u64)>,
    /// `\` held: the edit's revision from which frames leave the repairs out.
    without: Option<u64>,
}

/// The helper takes at most this many points in a stroke.
const MAX_POINTS: usize = 2000;

impl Model {
    // MARK: The tool

    /// The helper can heal.
    pub fn can_heal(&self) -> bool {
        !self.uses_external_developer() && self.has_catalog() && !self.browsing() && json::boolean(&self.catalog["capabilities"]["heal"])
    }

    /// The tool is in hand: its panel shows, over a photograph to work on.
    pub fn retouching(&self) -> bool {
        self.pane() == Pane::Retouch
            && self.inspector_visible
            && self.image.is_some()
            && self.can_heal()
            && !self.cropping()
            && self.comparison().is_none()
            && self.negative_pick().is_none()
    }

    /// Leaving the pane puts the tool down: nothing selected, no grey view.
    pub(super) fn put_down_retouch(&mut self) {
        self.hold_without_retouching(false);
        self.retouch.selected = None;
        self.retouch.burn.selected = None;
        self.retouch.dust = false;
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
    }

    /// Another photograph: nothing of the last one's stays.
    pub(super) fn forget_retouch(&mut self) {
        let mut burn = std::mem::take(&mut self.retouch.burn);
        (burn.selected, burn.step, burn.mask_map, burn.mask_pending) = (None, None, None, None);
        self.retouch = Retouch { dust: self.retouch.dust, tab: self.retouch.tab, burn, ..Default::default() };
    }

    pub fn repairs(&self) -> &[Repair] {
        &self.state.repairs
    }

    pub fn selected_repair(&self) -> Option<usize> {
        self.retouch.selected.filter(|&i| i < self.state.repairs.len())
    }

    pub fn select_repair(&mut self, repair: Option<usize>) {
        let repair = repair.filter(|&i| i < self.state.repairs.len());
        if self.retouch.selected == repair {
            return;
        }
        self.retouch.selected = repair;
        // The brush takes its size, so the next one matches it.
        if let Some(i) = repair {
            self.keep_brush(self.state.repairs[i].radius);
        }
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
    }

    /// Undo and redo keep the selection only while the repairs line up.
    pub(super) fn follow_repairs(&mut self, old: &EditState) {
        if old.repairs.len() != self.state.repairs.len() {
            self.retouch.selected = None;
        }
        if old.dodge_burn.len() != self.state.dodge_burn.len() {
            self.retouch.burn.selected = None;
        }
    }

    /// The grey, very contrasty view: Heal's.
    pub fn shows_dust(&self) -> bool {
        self.retouch.dust && self.retouching() && self.retouch.tab == RetouchTab::Heal
    }

    pub fn retouch_tab(&self) -> RetouchTab {
        self.retouch.tab
    }

    /// Heal or Dodge & Burn in the hand; the other's selection is let go.
    pub fn show_retouch_tab(&mut self, tab: RetouchTab) {
        if self.retouch.tab == tab {
            return;
        }
        self.retouch.tab = tab;
        self.retouch.selected = None;
        self.retouch.burn.selected = None;
        self.mark(dirty::CANVAS | dirty::INSPECTOR | dirty::STATUS);
    }

    /// Heal's tool is in the hand.
    pub fn healing(&self) -> bool {
        self.retouching() && self.retouch.tab == RetouchTab::Heal
    }

    pub fn toggle_dust(&mut self) {
        self.retouch.dust = !self.retouch.dust;
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
    }

    // MARK: The brush

    /// Its radius, as a fraction of the photograph's long side.
    pub fn brush_radius(&self) -> f64 {
        repair::clamp_radius(self.prefs.heal_radius)
    }

    fn keep_brush(&mut self, radius: f64) {
        self.prefs.heal_radius = repair::clamp_radius(radius);
    }

    /// The size slider, `,` `.` and ⌥-scroll: the brush's, and the selected
    /// repair's with it.
    pub fn set_brush_radius(&mut self, radius: f64) {
        let radius = repair::clamp_radius(radius);
        self.keep_brush(radius);
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        if let Some(i) = self.selected_repair() {
            let mut next = self.state.clone();
            next.repairs[i].radius = radius;
            self.step_repair(Step::Size, i, next, "Change Repair Size");
        }
        if !self.interacting() {
            self.prefs.save();
        }
    }

    pub fn step_brush(&mut self, larger: bool) {
        self.scale_brush(if larger { repair::RADIUS_STEP } else { 1.0 / repair::RADIUS_STEP });
    }

    pub fn scale_brush(&mut self, factor: f64) {
        self.set_brush_radius(self.brush_radius() * factor);
    }

    /// An edit of repair `i` that a held or repeated key may carry on.
    fn step_repair(&mut self, step: Step, i: usize, next: EditState, action: &'static str) {
        if next == self.state {
            return;
        }
        if self.interacting() || self.retouch.step == Some((step, i, self.revision)) {
            self.replace_state(next);
        } else {
            self.apply(next, action);
        }
        self.retouch.step = Some((step, i, self.revision));
    }

    // MARK: Healing

    /// The photograph's size, in which a stroke is measured.
    pub fn repair_size(&self) -> Size {
        self.image_size
    }

    /// Strokes drawn and not yet healed.
    pub fn pending_strokes(&self) -> impl Iterator<Item = &Stroke> {
        self.retouch.pending.iter()
    }

    /// A stroke is let go: it becomes a repair once its source is found.
    pub fn heal(&mut self, points: &[[f64; 2]]) {
        if points.is_empty() || !self.healing() {
            return;
        }
        let (size, radius) = (self.repair_size(), self.brush_radius());
        // A tenth of the brush is less than the eye or the engine notices.
        let mut tolerance = (radius * size.width.max(size.height) * 0.1).max(0.5);
        let mut simple = repair::simplified(points, size, tolerance);
        while simple.len() > MAX_POINTS {
            tolerance *= 2.0;
            simple = repair::simplified(points, size, tolerance);
        }
        self.select_repair(None);
        self.retouch.pending.push_back(Stroke { points: simple, radius });
        self.mark(dirty::CANVAS | dirty::STATUS);
        self.find_source();
    }

    /// One at a time, so each sees the repairs made before it.
    fn find_source(&mut self) {
        if self.retouch.finding || self.closing {
            return;
        }
        let Some(stroke) = self.retouch.pending.front().cloned() else { return };
        self.retouch.finding = true;
        let made = self.state.repairs.clone();
        let asked = self.ask_for_sources(&stroke.clone(), &made, move |model, found| {
            model.retouch.finding = false;
            // Undo took the stroke back meanwhile.
            if model.retouch.pending.front() != Some(&stroke) {
                return model.find_source();
            }
            model.retouch.pending.pop_front();
            model.mark(dirty::CANVAS | dirty::STATUS);
            match found {
                Ok(found) => match found.first() {
                    Some(&source) => model.add_repair(stroke, source, found),
                    None => {
                        model.notice = Some((
                            "There is nothing nearby to copy from.".into(),
                            "The stroke is larger than any clean patch around it. Use a smaller brush, or heal it in parts.".into(),
                        ));
                        model.mark(dirty::ERROR);
                    }
                },
                Err(error) => model.report(&error),
            }
            model.find_source();
        });
        if !asked {
            self.retouch.finding = false;
            self.retouch.pending.clear();
        }
    }

    fn ask_for_sources(
        &mut self,
        stroke: &Stroke,
        made: &[Repair],
        done: impl FnOnce(&mut Model, anyhow::Result<Vec<[f64; 2]>>) + Send + 'static,
    ) -> bool {
        let (Some(source), Some(engine)) = (self.source.clone(), self.engine.clone()) else { return false };
        let generation = self.source_generation;
        let command = json!({
            "command": "heal_sources", "input": source, "source_generation": generation,
            "params": self.render_state().params, "repairs": made, "points": stroke.points, "radius": stroke.radius,
        });
        engine.request(command, engine::timeout_for("heal_sources"), move |result| {
            let found = result.map(|(_, r)| {
                let place = |s: &Value| Some([s["source"][0].as_f64()?, s["source"][1].as_f64()?]);
                r["sources"].as_array().map_or_else(Vec::new, |all| all.iter().filter_map(place).collect())
            });
            host::post(move |model: &mut Model| {
                if generation == model.source_generation && !model.closing {
                    done(model, found);
                }
            });
        });
        true
    }

    pub fn lens_corrected(&self) -> bool {
        state::lens_corrected(&self.state, self.database_lens.is_some())
    }

    fn add_repair(&mut self, stroke: Stroke, source: [f64; 2], found: Vec<[f64; 2]>) {
        let mut next = self.state.clone();
        let repair = Repair::new(stroke.points.clone(), stroke.radius, source, self.lens_corrected() && (self.lens_supported || !self.is_raw));
        self.retouch.alternatives = Some(Alternatives { points: repair.points.clone(), radius: repair.radius, found });
        next.repairs.push(repair);
        let last = next.repairs.len() - 1;
        self.apply(next, "Heal");
        // A stroke begun meanwhile draws without another's outline by it.
        if self.retouch.pending.is_empty() && self.pane() == Pane::Retouch {
            self.retouch.selected = Some(last);
        }
        self.mark(dirty::INSPECTOR);
    }

    /// Undo while a stroke waits for its source takes back the stroke.
    pub(super) fn undo_pending_stroke(&mut self) -> bool {
        let dropped = self.retouch.pending.pop_back().is_some();
        if dropped {
            self.mark(dirty::CANVAS | dirty::STATUS);
        }
        dropped
    }

    /// R: the next best place nearby, and after the last the first again.
    pub fn another_source(&mut self) {
        let Some(i) = self.selected_repair() else { return };
        let (points, radius) = (self.state.repairs[i].points.clone(), self.state.repairs[i].radius);
        if self.retouch.alternatives.as_ref().is_some_and(|a| a.points == points && a.radius == radius) {
            return self.next_source(i);
        }
        let made = self.state.repairs[..i].to_vec();
        self.ask_for_sources(&Stroke { points: points.clone(), radius }, &made, move |model, found| {
            let same = model.state.repairs.get(i).is_some_and(|r| r.points == points && r.radius == radius);
            match found {
                Ok(found) if same => {
                    model.retouch.alternatives = Some(Alternatives { points, radius, found });
                    model.next_source(i);
                }
                Ok(_) => {}
                Err(error) => model.report(&error),
            }
        });
    }

    fn next_source(&mut self, i: usize) {
        let Some(all) = &self.retouch.alternatives else { return };
        let now = self.state.repairs[i].source;
        let near = |s: &[f64; 2]| (s[0] - now[0]).abs() < 1e-5 && (s[1] - now[1]).abs() < 1e-5;
        // A source moved by hand starts again at the best.
        let next = all.found.iter().position(near).map_or(0, |at| (at + 1) % all.found.len().max(1));
        let Some(&source) = all.found.get(next) else { return };
        let mut state = self.state.clone();
        state.repairs[i] = Repair { source, ..state.repairs[i].clone() };
        self.apply(state, "Another Source");
    }

    /// Repair `i` as dragged: it, or its source, `dx`, `dy` from where
    /// `from` was when pressed. Between `begin_interaction` and
    /// `end_repair_drag`.
    pub fn drag_repair(&mut self, i: usize, from: &Repair, dx: f64, dy: f64, source: bool) {
        if i >= self.state.repairs.len() {
            return;
        }
        let mut next = self.state.clone();
        next.repairs[i] = if source { from.source_moved(dx, dy) } else { from.moved(dx, dy) };
        if next != self.state {
            self.replace_state(next);
        }
    }

    pub fn end_repair_drag(&mut self, source: bool) {
        self.end_interaction(if source { "Move Source" } else { "Move Repair" });
    }

    /// The arrow keys: the selected repair, by fractions of the photograph.
    pub fn nudge_repair(&mut self, dx: f64, dy: f64) {
        let Some(i) = self.selected_repair() else { return };
        let mut next = self.state.clone();
        next.repairs[i] = next.repairs[i].moved(dx, dy);
        self.step_repair(Step::Nudge, i, next, "Move Repair");
    }

    pub fn remove_selected_repair(&mut self) {
        let Some(i) = self.selected_repair() else { return };
        let mut next = self.state.clone();
        next.repairs.remove(i);
        self.apply(next, "Remove Repair");
    }

    pub fn remove_all_repairs(&mut self) {
        let mut next = self.state.clone();
        next.repairs.clear();
        self.apply(next, "Remove All Repairs");
    }

    /// Retouch's Reset: every repair and every adjustment, in one step.
    pub fn remove_all_retouching(&mut self) {
        let mut next = self.state.clone();
        next.repairs.clear();
        next.dodge_burn.clear();
        self.apply(next, "Remove All Retouching");
    }

    // MARK: Lens corrections

    /// How many repairs were made with lens corrections the other way: they
    /// bend the photograph, so these may no longer cover their dust.
    pub fn unfitting_repairs(&self) -> usize {
        if self.is_raw && self.lens_supported { repair::unfitting(&self.state, self.lens_corrected()) } else { 0 }
    }

    // MARK: Before

    /// `\` in Retouch: the photograph without the repairs while held. Its
    /// frames are only shown over the photograph (`show_without`), so
    /// nothing files them, and the repaired picture is back the moment the
    /// key is up.
    pub fn hold_without_retouching(&mut self, held: bool) {
        if held == self.retouch.without.is_some() || (held && (!self.retouching() || !self.state.retouched() || self.interacting())) {
            return;
        }
        if held {
            self.retouch.without = Some(self.revision + 1);
            self.begin_interaction();
            self.changed();
        } else {
            self.retouch.without = None;
            self.original = None;
            self.changed();
            self.end_interaction("");
        }
        self.mark(dirty::CANVAS | dirty::STATUS);
    }

    pub fn without_retouching(&self) -> bool {
        self.retouch.without.is_some()
    }

    /// A frame without the repairs, shown over the photograph rather than
    /// as it. False for any other.
    pub(super) fn show_without(&mut self, rendered: &Rendered) -> bool {
        if self.retouch.without.is_none_or(|from| rendered.revision < from) {
            return false;
        }
        self.original = Some(rendered.picture.clone());
        self.mark(dirty::CANVAS | dirty::STATUS);
        true
    }
}
