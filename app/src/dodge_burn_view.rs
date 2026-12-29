//! Retouch › Dodge & Burn (r33, step 3): the pane's controls, and the
//! tool on the photograph: the brush's ring, the chosen adjustment's lines
//! and grips, every other one's label, the mask, and the strokes and drags.
//! What they do to the edit is `negs_app::model::dodge_burn`'s; how the
//! photograph lies on the screen is Heal's (`retouch_view::Lie`).

use std::cell::RefCell;
use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, Context, Corners, CursorStyle, Font, FontWeight, Hsla, IntoElement, KeyDownEvent, MouseDownEvent, MouseMoveEvent, Pixels,
    RenderImage, SharedString, TextRun, Window, div, fill, point, prelude::*, px, size,
};
use negs_app::crop::Point;
use negs_app::dodge_burn::{self as db, Adjustment, Shape, Tool};
use negs_app::inspector_view::{RowAction, RowView, SliderValue};
use negs_app::model::{Model, Pane};

use crate::NegsApp;
use crate::crop_view::{hint, ink_rule, pencil_underline, row_label, section};
use crate::focus::Stop;
use crate::retouch_view::{DRAG, LEAST_RING, Lie, REACH, in_hand, outline, stroke};
use crate::theme_gpui::GpuiTheme;
use crate::widgets::baseline::row_nudge;
use crate::widgets::controls::{GUTTER, ROW_HEIGHT, render_tick_box, render_word_button};
use crate::widgets::slider::{SliderCallbacks, TrackDrag, render_ink_slider, value_to_fraction};
use crate::widgets::text_input::{InlineTextState, TextInputOutcome, parse_number};

/// The pane's stops (`Stop::Retouch`), after Heal's.
pub const DODGE: u8 = 16;
pub const BURN: u8 = 17;
const BRUSH: u8 = 18;
const GRADIENT: u8 = 19;
const ELLIPSE: u8 = 20;
pub const STRENGTH: u8 = 21;
pub const SIZE: u8 = 22;
pub const SOFTNESS: u8 = 23;
const OUTSIDE: u8 = 24;
const NEW: u8 = 25;
const MASK: u8 = 26;
pub const EDGES: u8 = 27;
/// Each adjustment in the list: its tick, its name and its ×.
const LIST: u8 = 40;
const LISTED: usize = (255 - LIST as usize) / 3;

/// The sliders' numbers among the rows.
const SLIDER_ROWS: usize = 60_100;

/// What a press on the photograph began.
enum Drag {
    /// A stroke: the brush's path so far (`tail` holds the latest pointer
    /// position below the step threshold so short zoomed-in strokes don't lose
    /// their end); ⌥ rubs out.
    Paint { points: Vec<[f64; 2]>, tail: Option<[f64; 2]>, erase: bool },
    /// A gradient or an oval being dragged out from `from`; `made` once it
    /// has moved far enough to be one.
    New { tool: Tool, from: Point, at: (f64, f64), made: Option<usize> },
    /// The chosen adjustment's shape, by one of its grips.
    Grip { i: usize, from: Shape, grip: Grip, pressed: Point, at: (f64, f64), moved: bool },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Grip {
    /// A gradient's solid line (full strength) or dashed one (nothing).
    Full,
    None,
    /// An oval: its inside, its edge across or along, and the knob above.
    Move,
    Edge { across: bool },
    Turn,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Slide {
    Strength,
    Size,
    Softness,
}

impl Slide {
    fn part(self) -> u8 {
        match self {
            Slide::Strength => STRENGTH,
            Slide::Size => SIZE,
            Slide::Softness => SOFTNESS,
        }
    }

    fn index(self) -> usize {
        match self {
            Slide::Strength => 0,
            Slide::Size => 1,
            Slide::Softness => 2,
        }
    }

    /// Its steps from one end to the other.
    fn steps(self) -> f64 {
        match self {
            Slide::Strength => 2.0 * db::MAX_STOPS / db::STOPS_STEP,
            _ => 100.0,
        }
    }

    /// Where along it the value is, in steps.
    fn place(self, model: &Model) -> f64 {
        match self {
            Slide::Strength => ((model.burn_stops() + db::MAX_STOPS) / db::STOPS_STEP).round(),
            Slide::Size => (db::size_fraction(model.burn_radius()) * 100.0).round(),
            Slide::Softness => (model.burn_softness() * 100.0).round(),
        }
    }

    fn default_place(self) -> f64 {
        match self {
            Slide::Strength => self.steps() / 2.0,
            Slide::Size => (db::size_fraction(db::DEFAULT_RADIUS) * 100.0).round(),
            Slide::Softness => 100.0 * db::DEFAULT_SOFTNESS,
        }
    }

    fn set(self, app: &mut NegsApp, place: f64) {
        let place = place.clamp(0.0, self.steps());
        match self {
            Slide::Strength => app.model.set_burn_stops(place * db::STOPS_STEP - db::MAX_STOPS),
            Slide::Size => app.model.set_burn_radius(db::size_at(place / 100.0)),
            Slide::Softness => app.model.set_burn_softness(place / 100.0),
        }
    }

    /// What's typed: stops (a minus dodges), pixels of a 1600 px picture,
    /// or a softness of 0 to 100.
    fn typed(self, app: &mut NegsApp, value: f64) {
        match self {
            Slide::Strength => {
                let stops = if value < 0.0 || app.model.burns() { value } else { -value };
                app.model.set_burn_stops(stops);
            }
            Slide::Size => app.model.set_burn_radius(value / 1600.0),
            Slide::Softness => app.model.set_burn_softness(value / 100.0),
        }
    }

    fn text(self, model: &Model) -> String {
        match self {
            Slide::Strength => {
                let stops = model.burn_stops();
                if stops == 0.0 { "0".into() } else { db::label(stops).split_once(' ').map_or(String::new(), |(_, n)| n.to_string()) }
            }
            Slide::Size => format!("{}", (model.burn_radius() * 1600.0).round()),
            Slide::Softness => format!("{}", (model.burn_softness() * 100.0).round()),
        }
    }

    fn title(self, model: &Model) -> &'static str {
        match self {
            Slide::Strength => match model.burn_stops() {
                s if s > 0.0 => "Burn",
                s if s < 0.0 => "Dodge",
                _ => "Strength",
            },
            Slide::Size => "Size",
            Slide::Softness => "Softness",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Slide::Strength => "How much more or less light this part of the paper gets, in stops. Burning (right) prints darker, dodging (left) lighter.",
            Slide::Size if cfg!(target_os = "macos") => "The brush’s size. , and . change it too, or ⌥ and scroll.",
            Slide::Size => "The brush’s size. , and . change it too, or Alt and scroll.",
            Slide::Softness => "How gradually the edge fades: in the darkroom, how far from the paper you hold the card. < and > change it too.",
        }
    }
}

#[derive(Default)]
pub struct DodgeBurnState {
    drag: Option<Drag>,
    /// A slider being pressed or dragged, and its track.
    sliding: Option<(Slide, TrackDrag)>,
    tracks: [(f32, f32); 3],
    hovered: Option<Slide>,
    typing: Option<(Slide, InlineTextState)>,
    /// ⌥ held: the brush rubs out.
    pub erasing: bool,
    /// The mask's picture, for what it was made of; and old ones to free.
    mask: RefCell<Option<(String, Arc<RenderImage>)>>,
    drops: RefCell<Vec<Arc<RenderImage>>>,
    /// Where each adjustment's label was drawn, to click.
    labels: RefCell<Vec<(usize, Bounds<Pixels>)>>,
}

impl DodgeBurnState {
    /// The value being typed.
    pub fn value_field(&mut self) -> Option<&mut InlineTextState> {
        self.typing.as_mut().map(|(_, value)| value)
    }

    pub fn sliding(&self) -> bool {
        self.sliding.is_some()
    }
}

/// The tool is in the hand.
pub fn in_use(app: &NegsApp) -> bool {
    in_hand(app) && app.model.dodging_and_burning()
}

// MARK: Shapes on the photograph

/// A point in the photograph's pixels, from fractions.
fn pixels(lie: &Lie, p: [f64; 2]) -> [f64; 2] {
    [p[0] * lie.photo.width, p[1] * lie.photo.height]
}

fn fractions(lie: &Lie, p: [f64; 2]) -> [f64; 2] {
    [p[0] / lie.photo.width, p[1] / lie.photo.height]
}

fn long(lie: &Lie) -> f64 {
    lie.photo.width.max(lie.photo.height)
}

/// An oval's axes in pixels: along (its first radius) and across.
fn axes(angle: f64) -> ([f64; 2], [f64; 2]) {
    let (sin, cos) = angle.to_radians().sin_cos();
    ([cos, sin], [-sin, cos])
}

fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

/// An oval's edge, as fractions of the photograph; `scale` grows it.
fn oval(lie: &Lie, centre: [f64; 2], radii: [f64; 2], angle: f64, scale: f64) -> Vec<[f64; 2]> {
    let (c, (u, v)) = (pixels(lie, centre), axes(angle));
    let (rx, ry) = (radii[0] * long(lie) * scale, radii[1] * long(lie) * scale);
    (0..=96)
        .map(|k| {
            let t = std::f64::consts::TAU * f64::from(k) / 96.0;
            let (a, b) = (rx * t.cos(), ry * t.sin());
            fractions(lie, [c[0] + a * u[0] + b * v[0], c[1] + a * u[1] + b * v[1]])
        })
        .collect()
}

/// Screen points from the knob above an oval to its edge.
const KNOB: f64 = 22.0;

fn knob(lie: &Lie, centre: [f64; 2], radii: [f64; 2], angle: f64) -> ([f64; 2], [f64; 2]) {
    let (c, (_, v)) = (pixels(lie, centre), axes(angle));
    let ry = radii[1] * long(lie);
    let up = [-v[0], -v[1]];
    let at = |d: f64| fractions(lie, [c[0] + up[0] * d, c[1] + up[1] * d]);
    (at(ry), at(ry + KNOB / lie.scale))
}

/// Where in an oval `p` (pixels) is: 1 on its edge.
fn oval_reach(lie: &Lie, centre: [f64; 2], radii: [f64; 2], angle: f64, p: [f64; 2]) -> (f64, f64, f64) {
    let (c, (u, v)) = (pixels(lie, centre), axes(angle));
    let d = [p[0] - c[0], p[1] - c[1]];
    let (a, b) = (dot(d, u) / (radii[0] * long(lie)).max(1e-9), dot(d, v) / (radii[1] * long(lie)).max(1e-9));
    (a.hypot(b), a, b)
}

/// A gradient's line through `through`, across its direction, long enough
/// to cross the photograph; None for one with no length.
fn gradient_line(lie: &Lie, full: [f64; 2], none: [f64; 2], through: [f64; 2]) -> Option<[[f64; 2]; 2]> {
    let (a, b) = (pixels(lie, full), pixels(lie, none));
    let d = [b[0] - a[0], b[1] - a[1]];
    let length = d[0].hypot(d[1]);
    if length < 1e-6 {
        return None;
    }
    let n = [-d[1] / length, d[0] / length];
    let (p, reach) = (pixels(lie, through), 2.0 * long(lie));
    Some([fractions(lie, [p[0] - n[0] * reach, p[1] - n[1] * reach]), fractions(lie, [p[0] + n[0] * reach, p[1] + n[1] * reach])])
}

/// How far `p` (pixels) is from a gradient's line through `through`, on screen.
fn line_distance(lie: &Lie, full: [f64; 2], none: [f64; 2], through: [f64; 2], p: [f64; 2]) -> f64 {
    let (a, b) = (pixels(lie, full), pixels(lie, none));
    let d = [b[0] - a[0], b[1] - a[1]];
    let length = d[0].hypot(d[1]).max(1e-9);
    let t = pixels(lie, through);
    (dot([p[0] - t[0], p[1] - t[1]], d) / length).abs() * lie.scale
}

/// Where an adjustment's label sits: where it begins.
fn anchor(a: &Adjustment) -> Option<[f64; 2]> {
    match &a.shape {
        Shape::Brush { strokes } => strokes.iter().find(|s| !s.erase).and_then(|s| s.points.first().copied()),
        Shape::Gradient { full, .. } => Some(*full),
        Shape::Ellipse { centre, .. } => Some(*centre),
    }
}

/// The chosen adjustment's grip under `at`, on screen.
fn grip_at(model: &Model, lie: &Lie, at: (f64, f64)) -> Option<Grip> {
    let i = model.selected_adjustment()?;
    let p = lie.to_photo(at);
    let p = pixels(lie, [p.x, p.y]);
    match &model.adjustments()[i].shape {
        Shape::Gradient { full, none } => {
            let (to_full, to_none) = (line_distance(lie, *full, *none, *full, p), line_distance(lie, *full, *none, *none, p));
            if to_full.min(to_none) > REACH + 2.0 {
                None
            } else if to_full <= to_none {
                Some(Grip::Full)
            } else {
                Some(Grip::None)
            }
        }
        Shape::Ellipse { centre, radii, angle, .. } => {
            let (_, top) = knob(lie, *centre, *radii, *angle);
            let k = lie.to_screen(top);
            if (k.0 - at.0).hypot(k.1 - at.1) <= REACH + 3.0 {
                return Some(Grip::Turn);
            }
            let (reach, a, b) = oval_reach(lie, *centre, *radii, *angle, p);
            // How far from the edge on screen, roughly: by the nearer radius.
            let r = lie.radius(radii[0].min(radii[1])).max(1.0);
            if (reach - 1.0).abs() * r <= REACH + 2.0 {
                Some(Grip::Edge { across: b.abs() > a.abs() })
            } else if reach < 1.0 {
                Some(Grip::Move)
            } else {
                None
            }
        }
        Shape::Brush { .. } => None,
    }
}

fn label_at(state: &DodgeBurnState, at: (f64, f64)) -> Option<usize> {
    let p = point(px(at.0 as f32), px(at.1 as f32));
    state.labels.borrow().iter().rev().find(|(_, b)| b.contains(&p)).map(|(i, _)| *i)
}

// MARK: The pointer

/// A press on the canvas with the tool in hand. True when it's the tool's.
pub fn press(app: &mut NegsApp, event: &MouseDownEvent, cx: &mut Context<NegsApp>) -> bool {
    let Some(lie) = Lie::of(app) else { return false };
    let at = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
    let pressed = lie.to_photo(at);
    app.dodge_burn.erasing = event.modifiers.alt;
    let selected = app.model.selected_adjustment();
    if let Some(i) = label_at(&app.dodge_burn, at).filter(|_| lie.in_band(at)) {
        app.model.select_adjustment(Some(i));
    } else if let (Some(i), Some(grip)) = (selected, grip_at(&app.model, &lie, at).filter(|_| lie.in_band(at))) {
        let from = app.model.adjustments()[i].shape.clone();
        app.dodge_burn.drag = Some(Drag::Grip { i, from, grip, pressed, at, moved: false });
    } else if !lie.on_photo(at) {
        if selected.is_none() {
            return false;
        }
        app.model.select_adjustment(None);
    } else {
        match app.model.burn_tool() {
            Tool::Brush => {
                // Rubbing out needs a brush adjustment to rub out of.
                let erase = event.modifiers.alt;
                if !erase || selected.is_some() {
                    app.dodge_burn.drag = Some(Drag::Paint { points: vec![negs_app::repair::point(pressed)], tail: None, erase });
                }
            }
            tool => {
                app.model.select_adjustment(None);
                app.dodge_burn.drag = Some(Drag::New { tool, from: pressed, at, made: None });
            }
        }
    }
    app.after_model_update(cx);
    cx.notify();
    true
}

/// A slider's drag, or the photograph's. True while either drags.
pub fn drag_move(app: &mut NegsApp, event: &MouseMoveEvent, cx: &mut Context<NegsApp>) -> bool {
    app.dodge_burn.erasing = event.modifiers.alt;
    if let Some((slide, drag)) = app.dodge_burn.sliding.as_mut() {
        let slide = *slide;
        if event.dragging() {
            if let Some((started, frac)) = drag.move_to(f32::from(event.position.x)) {
                if started {
                    app.model.begin_interaction();
                }
                slide.set(app, (f64::from(frac) * slide.steps()).round());
                app.after_model_update(cx);
                cx.notify();
            }
        } else {
            end(app, cx);
        }
        return true;
    }
    if app.dodge_burn.drag.is_none() {
        return false;
    }
    if !event.dragging() {
        end(app, cx);
        return false;
    }
    let Some(lie) = Lie::of(app) else { return true };
    let to = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
    app.retouch.pointer = Some(to);
    let p = lie.to_photo(to);
    let brush = lie.radius(app.model.burn_radius());
    let mut live: Option<(usize, Shape)> = None;
    let mut begin: Option<Shape> = None;
    match app.dodge_burn.drag.as_mut() {
        Some(Drag::Paint { points, tail, .. }) => {
            let last = lie.to_screen(points[points.len() - 1]);
            let q = negs_app::repair::point(p);
            if (to.0 - last.0).hypot(to.1 - last.1) > (brush * 0.25).clamp(2.0, 8.0) {
                points.push(q);
                *tail = None;
            } else {
                *tail = Some(q);
            }
        }
        Some(Drag::New { tool, from, at, made }) => {
            let far = (to.0 - at.0).hypot(to.1 - at.1) > DRAG;
            let shape = new_shape(&lie, *tool, *from, p, app.model.burn_softness());
            match made {
                Some(i) => live = Some((*i, shape)),
                None if far => begin = Some(shape),
                None => {}
            }
        }
        Some(Drag::Grip { i, from, grip, pressed, at, moved }) => {
            if !*moved && (to.0 - at.0).hypot(to.1 - at.1) > DRAG {
                *moved = true;
                app.model.begin_interaction();
            }
            if *moved {
                live = Some((*i, gripped(&lie, from, *grip, *pressed, p)));
            }
        }
        None => {}
    }
    if let Some(shape) = begin {
        app.model.begin_interaction();
        let made = app.model.add_adjustment_live(shape);
        if let Some(Drag::New { made: m, .. }) = app.dodge_burn.drag.as_mut() {
            *m = made;
        }
        app.after_model_update(cx);
    }
    if let Some((i, shape)) = live {
        app.model.shape_adjustment_live(i, shape);
        app.after_model_update(cx);
    }
    cx.notify();
    true
}

/// A gradient from `from` to `to`, or an oval from its middle out to `to`.
fn new_shape(lie: &Lie, tool: Tool, from: Point, to: Point, softness: f64) -> Shape {
    let (a, b) = ([db::rounded(from.x), db::rounded(from.y)], [db::rounded(to.x), db::rounded(to.y)]);
    match tool {
        Tool::Ellipse => {
            let (pa, pb) = (pixels(lie, a), pixels(lie, b));
            let r = |d: f64| db::rounded((d.abs() / long(lie)).max(0.002));
            Shape::Ellipse { centre: a, radii: [r(pb[0] - pa[0]), r(pb[1] - pa[1])], angle: 0.0, softness, outside: false }
        }
        _ => Shape::Gradient { full: a, none: b },
    }
}

/// `from` as moved by its grip from `pressed` to `p`.
fn gripped(lie: &Lie, from: &Shape, grip: Grip, pressed: Point, p: Point) -> Shape {
    let (dx, dy) = (p.x - pressed.x, p.y - pressed.y);
    let at = |q: [f64; 2]| [db::rounded(q[0] + dx), db::rounded(q[1] + dy)];
    match (from, grip) {
        (Shape::Gradient { full, none }, Grip::Full) => Shape::Gradient { full: at(*full), none: *none },
        (Shape::Gradient { full, none }, Grip::None) => Shape::Gradient { full: *full, none: at(*none) },
        (Shape::Ellipse { centre, radii, angle, softness, outside }, grip) => {
            let (mut centre, mut radii, mut angle) = (*centre, *radii, *angle);
            let c = pixels(lie, centre);
            let q = pixels(lie, [p.x, p.y]);
            let d = [q[0] - c[0], q[1] - c[1]];
            match grip {
                Grip::Move => centre = at(centre),
                Grip::Edge { across } => {
                    let (u, v) = axes(angle);
                    let r = db::rounded((if across { dot(d, v) } else { dot(d, u) }).abs() / long(lie)).max(0.002);
                    radii[usize::from(across)] = r;
                }
                Grip::Turn => {
                    let turned = d[0].atan2(-d[1]).to_degrees();
                    angle = (turned * 10.0).round() / 10.0;
                }
                _ => {}
            }
            Shape::Ellipse { centre, radii, angle, softness: *softness, outside: *outside }
        }
        (shape, _) => shape.clone(),
    }
}

/// The button came up: a stroke goes into its adjustment, a drag stays.
pub fn end(app: &mut NegsApp, cx: &mut Context<NegsApp>) -> bool {
    if let Some((slide, drag)) = app.dodge_burn.sliding.take() {
        if drag.moved {
            app.model.end_interaction(match slide {
                Slide::Strength => "Change Strength",
                Slide::Size => "",
                Slide::Softness => "Change Softness",
            });
            app.model.prefs.save();
            app.after_model_update(cx);
        } else {
            app.inspector.focus.mark_keyboard();
        }
        cx.notify();
        return true;
    } else {
        match app.dodge_burn.drag.take() {
            Some(Drag::Paint { mut points, tail, erase }) => {
                if let Some(q) = tail && points.last().copied() != Some(q) {
                    points.push(q);
                }
                app.model.paint(&points, erase);
            }
            Some(Drag::New { tool, made: Some(_), .. }) => {
                app.model.end_adjustment_drag(if tool == Tool::Ellipse { "Oval" } else { "Gradient" });
            }
            Some(Drag::Grip { grip, moved: true, .. }) => app.model.end_adjustment_drag(match grip {
                Grip::Full | Grip::None => "Move Gradient",
                Grip::Move => "Move Oval",
                Grip::Edge { .. } => "Change Oval",
                Grip::Turn => "Turn Oval",
            }),
            Some(_) => {}
            None => return false,
        }
    }
    app.after_model_update(cx);
    cx.notify();
    true
}

// MARK: The keys

/// A key with the tool in the hand, once no control has the keys. True
/// when it's the tool's.
pub fn key(app: &mut NegsApp, event: &KeyDownEvent, cx: &mut Context<NegsApp>) -> bool {
    let (k, m) = (event.keystroke.key.as_str(), &event.keystroke.modifiers);
    if m.platform || m.control || m.alt {
        return false;
    }
    let typed = event.keystroke.key_char.as_deref().unwrap_or(k);
    let selected = app.model.selected_adjustment().is_some();
    match k {
        "left" | "right" | "up" | "down" if selected => {
            let Some(lie) = Lie::of(app) else { return true };
            let d = if m.shift { 10.0 } else { 1.0 };
            let (dx, dy) = match k {
                "left" => (-d, 0.0),
                "right" => (d, 0.0),
                "up" => (0.0, -d),
                _ => (0.0, d),
            };
            let (a, b) = (lie.to_photo((0.0, 0.0)), lie.to_photo((dx, dy)));
            app.model.nudge_adjustment(b.x - a.x, b.y - a.y);
        }
        "escape" if !m.shift => {
            if app.dodge_burn.drag.is_some() {
                // A stroke being drawn is dropped; a drag stays where it is.
                if matches!(app.dodge_burn.drag, Some(Drag::Paint { .. })) {
                    app.dodge_burn.drag = None;
                }
            } else if selected {
                app.model.select_adjustment(None);
            } else {
                app.model.show_pane(Pane::Adjustments);
            }
        }
        "enter" if !m.shift => app.model.show_pane(Pane::Adjustments),
        "backspace" | "delete" if !m.shift => app.model.remove_selected_adjustment(),
        "space" => {
            if !app.retouch.space {
                app.retouch.space = true;
                cx.notify();
            }
            return true;
        }
        _ => match typed {
            "," => app.model.step_burn_brush(false),
            "." => app.model.step_burn_brush(true),
            "<" => app.model.step_burn_softness(false),
            ">" => app.model.step_burn_softness(true),
            "d" if !event.is_held => app.model.toggle_burn(),
            "m" if !event.is_held => app.model.toggle_mask(),
            "n" if !event.is_held => app.model.new_adjustment(),
            _ => return false,
        },
    }
    app.retouch.keyed = true;
    app.after_model_update(cx);
    cx.notify();
    true
}

// MARK: The marks

/// The mask's cells, in screen points.
const CELL: f64 = 3.0;
/// The most cells across the mask.
const MOST_CELLS: f64 = 480.0;
/// Show mask tint colours: always burning red, dodging blue across all themes
/// (including Plain / Plain Dark, where `theme.accent` is blue).
const MASK_BURN: gpui::Rgba = gpui::Rgba { r: 0.88, g: 0.25, b: 0.22, a: 1.0 };
const MASK_DODGE: gpui::Rgba = gpui::Rgba { r: 0.35, g: 0.60, b: 1.0, a: 1.0 };

/// The tint over the part being changed: the chosen adjustment's, or every
/// one's. Burning in red, dodging in blue. Uses the helper's pre-Prep edge
/// stops map when any displayed brush has `edges: true`.
fn mask_picture(model: &Model, lie: &Lie) -> Option<(String, Bounds<Pixels>, Box<dyn FnOnce() -> Arc<RenderImage>>)> {
    let shown = lie.rect.intersection(&lie.band);
    if shown.width < 1.0 || shown.height < 1.0 {
        return None;
    }
    let adjustments = model.mask_adjustments();
    let cell = CELL.max(shown.width.max(shown.height) / MOST_CELLS);
    let (nx, ny) = ((shown.width / cell).ceil() as u32, (shown.height / cell).ceil() as u32);
    let helper_map = model
        .mask_map_key()
        .and_then(|(ek, _)| model.edge_mask_map().filter(|m| m.key == ek));
    let helper_tag = match &helper_map {
        Some(m) => format!("edge:{}x{}:{}", m.width, m.height, m.key),
        None => "geom".into(),
    };
    let key = format!(
        "{}|{:?}|{helper_tag}|{nx}x{ny}|{:.2},{:.2},{:.2},{:.2}|{:.2},{:.2},{:.2},{:.2}|{:?}|{:?}|{}",
        serde_json::to_string(&adjustments).unwrap_or_default(),
        model.selected_adjustment(),
        lie.rect.x,
        lie.rect.y,
        lie.rect.width,
        lie.rect.height,
        lie.band.x,
        lie.band.y,
        lie.band.width,
        lie.band.height,
        lie.orientation,
        lie.crop,
        lie.upside_down,
    );
    let bounds = crate::print::bounds(negs_app::crop::Rect::new(shown.x, shown.y, f64::from(nx) * cell, f64::from(ny) * cell));
    let lie = *lie;
    let make = move || {
        let (w, h, map) = match helper_map {
            Some(m) => (m.width, m.height, m.stops.clone()),
            None => {
                // Pure geometry at about 512 on its long side, read per cell.
                let k = 512.0 / long(&lie);
                let (w, h) = (((lie.photo.width * k).round() as u32).max(1), ((lie.photo.height * k).round() as u32).max(1));
                (w, h, db::stops_map(&adjustments, w, h).unwrap_or_default())
            }
        };
        let most = map.iter().fold(0.0f32, |m, v| m.max(v.abs())).max(1e-6);
        let burn_rgb = crate::color_display::srgb_to_surface_f32([MASK_BURN.r, MASK_BURN.g, MASK_BURN.b]);
        let dodge_rgb = crate::color_display::srgb_to_surface_f32([MASK_DODGE.r, MASK_DODGE.g, MASK_DODGE.b]);
        let mut bgra = vec![0u8; (nx * ny * 4) as usize];
        for y in 0..ny {
            for x in 0..nx {
                let at = (shown.x + (f64::from(x) + 0.5) * cell, shown.y + (f64::from(y) + 0.5) * cell);
                let p = lie.to_photo(at);
                let (px_, py_) = ((p.x * f64::from(w)).floor(), (p.y * f64::from(h)).floor());
                if map.is_empty() || px_ < 0.0 || py_ < 0.0 || px_ >= f64::from(w) || py_ >= f64::from(h) {
                    continue;
                }
                let s = map[(py_ as u32 * w + px_ as u32) as usize];
                let ink = if s >= 0.0 { burn_rgb } else { dodge_rgb };
                let alpha = 0.6 * (s.abs() / most).min(1.0);
                let o = ((y * nx + x) * 4) as usize;
                bgra[o..o + 4].copy_from_slice(&[(ink[2] * 255.0) as u8, (ink[1] * 255.0) as u8, (ink[0] * 255.0) as u8, (alpha * 255.0) as u8]);
            }
        }
        crate::color_display::bgra_to_render_image(bgra, nx, ny)
    };
    Some((key, bounds, Box::new(make)))
}

/// Words to paint once the app is let go: the labels' names.
pub type Words = Vec<(gpui::ShapedLine, gpui::Point<Pixels>)>;

/// The marks over the photograph, and the brush's ring in place of the
/// pointer. They go when the pointer leaves the photograph's canvas. The
/// labels' words come back, to paint inside `band`.
pub fn paint(app: &NegsApp, hovered: bool, window: &mut Window, hitbox: &gpui::Hitbox) -> Words {
    let mut words = Words::new();
    let (Some(lie), state, model, shared) = (Lie::of(app), &app.dodge_burn, &app.model, &app.retouch) else { return words };
    let accent = app.theme.accent;
    let pointer = shared.pointer.filter(|_| hovered || state.drag.is_some());
    let on_photo = pointer.is_some_and(|p| lie.on_photo(p));
    let moving = app.canvas.dragging_pan.is_some();
    let over_label = pointer.filter(|_| state.drag.is_none()).and_then(|p| label_at(state, p)).filter(|_| on_photo);
    let grip = pointer.filter(|_| state.drag.is_none()).and_then(|p| grip_at(model, &lie, p));
    let dragging = matches!(state.drag, Some(Drag::Grip { .. } | Drag::New { .. }));
    let painting = matches!(state.drag, Some(Drag::Paint { .. }));
    let brush = model.burn_tool() == Tool::Brush;
    let ring = on_photo && brush && !dragging && !shared.space && over_label.is_none() && grip.is_none() && !moving;
    let cursor = if moving || dragging {
        Some(CursorStyle::ClosedHand)
    } else if painting {
        Some(CursorStyle::None)
    } else if shared.space {
        Some(CursorStyle::OpenHand)
    } else if over_label.is_some() {
        Some(CursorStyle::PointingHand)
    } else if grip.is_some() {
        Some(CursorStyle::OpenHand)
    } else if ring {
        Some(CursorStyle::None)
    } else if on_photo {
        Some(CursorStyle::Crosshair)
    } else {
        Some(CursorStyle::Arrow).filter(|_| app.canvas.hot.is_none())
    };
    if let Some(cursor) = cursor {
        crate::retouch_view::set_cursor(cursor, window, hitbox);
    }
    // Old masks go when the next frame paints.
    for image in state.drops.borrow_mut().drain(..) {
        let _ = window.drop_image(image);
    }
    if app.canvas.before_after {
        return words;
    }
    let cream: Hsla = gpui::rgb(0xf2ebdd).into();
    let font = app.theme.ui_font(FontWeight::SEMIBOLD);
    let screen = |points: &[[f64; 2]]| -> Vec<(f64, f64)> { points.iter().map(|p| lie.to_screen(*p)).collect() };
    window.with_content_mask(Some(gpui::ContentMask { bounds: crate::print::bounds(lie.band) }), |window| {
        if model.shows_mask()
            && let Some((key, bounds, make)) = mask_picture(model, &lie)
        {
            let mut cached = state.mask.borrow_mut();
            if cached.as_ref().is_none_or(|(k, _)| *k != key) {
                if let Some((_, old)) = cached.take() {
                    state.drops.borrow_mut().push(old);
                }
                *cached = Some((key, make()));
            }
            if let Some((_, image)) = cached.as_ref() {
                let _ = window.paint_image(bounds, bounds, Corners::default(), image.clone(), 0, false);
            }
        }
        let show = pointer.is_some() || shared.keyed || state.sliding.is_some() || model.shows_mask();
        state.labels.borrow_mut().clear();
        if !show {
            return;
        }
        let chosen = model.selected_adjustment();
        for (i, a) in model.adjustments().iter().enumerate() {
            if Some(i) == chosen {
                marks(window, &lie, a, &screen, accent, cream);
            } else if let Some(p) = anchor(a) {
                let lit = over_label == Some(i);
                let (bounds, word) = label(window, lie.to_screen(p), &a.label(), a.acts(), lit, &font, cream);
                state.labels.borrow_mut().push((i, bounds));
                words.push(word);
            }
        }
        let soft = model.brush_softness();
        let (half, feather) = brush_rings(&lie, model.burn_radius(), soft);
        if let Some(Drag::Paint { points, tail, erase }) = &state.drag {
            let tolerance = (model.burn_radius() * long(&lie) * 0.1).max(0.5);
            let mut full = points.clone();
            if let Some(q) = *tail && full.last().copied() != Some(q) {
                full.push(q);
            }
            let points = negs_app::repair::simplified(&full, lie.photo, tolerance);
            stroke(window, &outline(&screen(&points), half), 1.6, if *erase { cream } else { accent }, *erase);
        }
        if ring && let Some(p) = pointer {
            paint_brush_rings(window, p, half, feather, cream, state.erasing);
        } else if state.sliding.is_some_and(|(s, ..)| s != Slide::Strength) && brush && chosen.is_none_or(|i| model.adjustments()[i].tool() == Tool::Brush) {
            let shown = lie.rect.intersection(&lie.band);
            let middle = (shown.mid_x(), shown.mid_y());
            paint_brush_rings(window, middle, half, feather, cream, false);
        }
    });
    words
}

/// The brush's drawn radii on screen: its primary half-strength edge (matching
/// both the live stroke and the committed outline) and, when softened, the
/// outer zero-coverage feather edge.
fn brush_rings(lie: &Lie, radius: f64, softness: f64) -> (f64, Option<f64>) {
    let outer = lie.radius(radius).max(LEAST_RING);
    let half = lie.radius(radius * (1.0 - softness * 0.5)).max(LEAST_RING);
    let feather = (softness > 0.02 && outer - half > 2.0).then_some(outer);
    (half, feather)
}

fn paint_brush_rings(window: &mut Window, at: (f64, f64), half: f64, feather: Option<f64>, cream: Hsla, erase: bool) {
    stroke(window, &outline(&[at], half), 1.3, cream, erase);
    if let Some(outer) = feather {
        stroke(window, &outline(&[at], outer), 1.0, cream.opacity(0.55), true);
    }
}

/// The chosen adjustment's lines: a brush's strokes, a gradient's two lines,
/// an oval's edge and its knob.
fn marks(window: &mut Window, lie: &Lie, a: &Adjustment, screen: &dyn Fn(&[[f64; 2]]) -> Vec<(f64, f64)>, accent: Hsla, cream: Hsla) {
    match &a.shape {
        Shape::Brush { strokes } => {
            for s in strokes.iter().filter(|s| !s.erase) {
                let (half, _) = brush_rings(lie, s.radius, s.softness);
                stroke(window, &outline(&screen(&s.points), half), 1.6, accent, false);
            }
        }
        Shape::Gradient { full, none } => {
            let photo = crate::print::bounds(lie.rect.intersection(&lie.band));
            window.with_content_mask(Some(gpui::ContentMask { bounds: photo }), |window| {
                for (through, dashed) in [(full, false), (none, true)] {
                    if let Some(line) = gradient_line(lie, *full, *none, *through) {
                        stroke(window, &[screen(&line)], 1.8, accent, dashed);
                    }
                }
                let (a, b) = (lie.to_screen(*full), lie.to_screen(*none));
                stroke(window, &[vec![a, b]], 1.0, cream.opacity(0.7), true);
            });
        }
        Shape::Ellipse { centre, radii, angle, softness, .. } => {
            stroke(window, &[screen(&oval(lie, *centre, *radii, *angle, 1.0))], 1.8, accent, false);
            // Where the fade begins.
            let inner = 1.0 - softness.min(0.985);
            if inner > 0.05 {
                stroke(window, &[screen(&oval(lie, *centre, *radii, *angle, inner))], 1.0, cream.opacity(0.6), true);
            }
            let (edge, top) = knob(lie, *centre, *radii, *angle);
            let (e, t) = (lie.to_screen(edge), lie.to_screen(top));
            stroke(window, &[vec![e, t]], 1.2, accent, false);
            stroke(window, &outline(&[t], 4.5), 1.6, accent, false);
        }
    }
}

/// An adjustment's name on the photograph, where it begins; dim when off.
#[allow(clippy::too_many_arguments)]
fn label(window: &mut Window, at: (f64, f64), text: &str, on: bool, lit: bool, font: &Font, cream: Hsla) -> (Bounds<Pixels>, (gpui::ShapedLine, gpui::Point<Pixels>)) {
    let word: SharedString = text.to_string().into();
    let ink = if on { cream } else { cream.opacity(0.55) };
    let run = TextRun { len: word.len(), font: font.clone(), color: ink, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(word, px(11.0), &[run], None);
    let w = f32::from(line.width) + 10.0;
    let bounds = Bounds { origin: point(px(at.0 as f32 - w / 2.0), px(at.1 as f32 - 9.0)), size: size(px(w), px(18.0)) };
    window.paint_quad(fill(bounds, gpui::black().opacity(if lit { 0.75 } else { 0.55 })).corner_radii(px(9.0)));
    let origin = point(bounds.origin.x + px(5.0), bounds.origin.y + px(2.5));
    (bounds, (line, origin))
}

// MARK: The pane

fn usable(app: &NegsApp) -> bool {
    app.model.dodging_and_burning()
}

/// ← → on a focused slider.
pub fn nudge(app: &mut NegsApp, part: u8, steps: i32, cx: &mut Context<NegsApp>) -> bool {
    let Some(slide) = [Slide::Strength, Slide::Size, Slide::Softness].into_iter().find(|s| s.part() == part) else { return false };
    slide.set(app, slide.place(&app.model) + f64::from(steps));
    app.retouch.keyed = true;
    app.after_model_update(cx);
    true
}

pub fn is_slider(part: u8) -> bool {
    matches!(part, STRENGTH | SIZE | SOFTNESS)
}

fn type_value(app: &mut NegsApp, slide: Slide, window: &mut Window, cx: &mut Context<NegsApp>) {
    let text = slide.text(&app.model);
    let mut state = InlineTextState::new(cx.focus_handle(), text.clone());
    state.begin(text, true);
    window.focus(&state.focus_handle, cx);
    app.dodge_burn.typing = Some((slide, state));
    cx.notify();
}

fn value_key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) {
    let Some((slide, state)) = app.dodge_burn.typing.as_mut() else { return };
    let slide = *slide;
    match state.handle_key_event(event, cx) {
        TextInputOutcome::Commit(text) => {
            app.dodge_burn.typing = None;
            window.focus(&app.focus_handle, cx);
            if let Some(value) = parse_number(&text) {
                slide.typed(app, value);
                app.after_model_update(cx);
            }
        }
        TextInputOutcome::Cancel => {
            app.dodge_burn.typing = None;
            window.focus(&app.focus_handle, cx);
        }
        TextInputOutcome::Changed | TextInputOutcome::Handled => {}
        TextInputOutcome::Ignored => return,
    }
    cx.notify();
}

/// Space or Return on one of the pane's controls: what a click does.
pub fn activate(app: &mut NegsApp, part: u8, window: &mut Window, cx: &mut Context<NegsApp>) {
    let model = &mut app.model;
    match part {
        DODGE => model.choose_burn(false),
        BURN => model.choose_burn(true),
        BRUSH => model.choose_burn_tool(Tool::Brush),
        GRADIENT => model.choose_burn_tool(Tool::Gradient),
        ELLIPSE => model.choose_burn_tool(Tool::Ellipse),
        STRENGTH => return type_value(app, Slide::Strength, window, cx),
        SIZE => return type_value(app, Slide::Size, window, cx),
        SOFTNESS => return type_value(app, Slide::Softness, window, cx),
        OUTSIDE => {
            let on = model.burn_outside().unwrap_or(false);
            model.set_burn_outside(!on);
        }
        EDGES => {
            let on = model.burn_edges();
            model.set_burn_edges(!on);
        }
        NEW => model.new_adjustment(),
        MASK => model.toggle_mask(),
        p if p >= LIST => {
            let (i, what) = (usize::from(p - LIST) / 3, (p - LIST) % 3);
            match what {
                0 => model.toggle_adjustment(i),
                1 => model.select_adjustment(Some(i)),
                _ => model.remove_adjustment(i),
            }
        }
        _ => {}
    }
    app.after_model_update(cx);
    cx.notify();
}

fn how(model: &Model) -> &'static str {
    let tool = model.burn_tool();
    match (model.selected_adjustment().is_some(), tool) {
        (true, Tool::Brush) if cfg!(target_os = "macos") => "Paint to add to it. Hold ⌥ to rub out, Space to pan. N starts a new one.",
        (true, Tool::Brush) => "Paint to add to it. Hold Alt to rub out, Space to pan. N starts a new one.",
        (true, Tool::Gradient) => "The solid line is full strength, the dashed one nothing. Drag either.",
        (true, Tool::Ellipse) => "Drag the oval, its edge, or the knob above to turn it.",
        (false, Tool::Brush) => "Paint on the photograph. Hold Space to pan.",
        (false, Tool::Gradient) => "Drag across the photograph, from full strength to nothing.",
        (false, Tool::Ellipse) => "Drag out an oval on the photograph, from its middle.",
    }
}

fn tip(part: u8) -> &'static str {
    match part {
        DODGE => "Give a part of the print less light, so it prints lighter (B, then D to switch)",
        BURN => "Give a part of the print more light, so it prints darker (B, then D to switch)",
        BRUSH if cfg!(target_os = "macos") => "Paint the part by hand. Hold ⌥ to rub it out again.",
        BRUSH => "Paint the part by hand. Hold Alt to rub it out again.",
        GRADIENT => "Drag from where the change is full to where it ends: a sky, a foreground",
        _ => "Drag out an oval: a face, or the corners with Outside the oval ticked",
    }
}

/// Dodge & Burn's controls, under the histogram and the tool's words.
pub fn rows(app: &NegsApp, print_exposure: Option<AnyElement>, theme: &GpuiTheme, window: &mut Window, cx: &mut Context<NegsApp>) -> Vec<AnyElement> {
    let usable = usable(app);
    let model = &app.model;
    let ring = &app.inspector.focus;
    let ink = theme.paper;
    let look = |part: u8, works: bool, window: &Window, cx: &mut Context<NegsApp>| (usable && works).then(|| ring.look(Stop::Retouch(part), None, ink, window, cx));
    let wrap = |look: Option<crate::focus::Look>, el: AnyElement| match look {
        Some(look) => look.wrap(el),
        None => el,
    };
    let (word_font, word_size) = theme.serif_spec(14.5, 400.0, false);
    let nudge = row_nudge(window, theme, ROW_HEIGHT + 4.0, &word_font, word_size);
    let mut out: Vec<AnyElement> = vec![];

    // Tool: Light and Shape.
    let burns = model.burns();
    let tool = model.burn_tool();
    let word = |id: &'static str, title: &'static str, part: u8, chosen: bool, cx: &mut Context<NegsApp>| -> AnyElement {
        div()
            .id(id)
            .relative()
            .when(usable, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| activate(this, part, window, cx))))
            .tooltip(crate::tooltip::tip(tip(part), theme))
            .when(chosen, |d| d.child(pencil_underline(theme, 5.0, 3.0)))
            .child(div().font(word_font.clone()).text_size(px(word_size)).line_height(px(word_size * 1.25)).text_color(if chosen { theme.paper } else { theme.dim }).child(title))
            .into_any_element()
    };
    let words_row = |label: &'static str, words: Vec<AnyElement>| {
        div()
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT + 4.0))
            .px(px(GUTTER))
            .gap(px(8.0))
            .when(!usable, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
            .child(row_label(label, false, theme).flex_1())
            .child(div().relative().top(px(nudge)).flex().items_center().gap(px(14.0)).children(words))
            .into_any_element()
    };
    out.push(section("Tool", true, theme, window));
    let light = vec![
        wrap(look(DODGE, true, window, cx), word("burn-dodge", "Dodge", DODGE, !burns, cx)),
        wrap(look(BURN, true, window, cx), word("burn-burn", "Burn", BURN, burns, cx)),
    ];
    out.push(words_row("Light", light));
    let shapes = Tool::ALL
        .into_iter()
        .zip([("burn-brush", BRUSH), ("burn-gradient", GRADIENT), ("burn-ellipse", ELLIPSE)])
        .map(|(t, (id, part))| wrap(look(part, true, window, cx), word(id, t.word(), part, tool == t, cx)))
        .collect();
    out.push(words_row("Shape", shapes));
    out.push(hint(how(model), false, theme));

    // The adjustment's sliders.
    let chosen = model.selected_adjustment();
    let title = match chosen {
        Some(i) => format!("{} · {}", model.adjustments()[i].label(), model.adjustments()[i].tool().word().to_lowercase()),
        None => "Next adjustment".into(),
    };
    let new_look = look(NEW, chosen.is_some(), window, cx);
    let new = chosen.map(|_| {
        let button = render_word_button("burn-new", negs_app::i18n::tr_static("New"), 14.0, usable, Some(negs_app::i18n::tr_static("Leave this one and start another (N)").into()), theme, cx, |this, window, cx| activate(this, NEW, window, cx));
        wrap(new_look, button)
    });
    out.push(ink_rule(theme).into_any_element());
    out.push(
        div()
            .flex()
            .items_end()
            .justify_between()
            .child(div().flex_1().child(section(&title, true, theme, window)))
            .children(new.map(|b| div().pr(px(GUTTER)).pb(px(2.0)).child(b)))
            .into_any_element(),
    );
    let mut slides = vec![Slide::Strength];
    if chosen.is_none() && tool == Tool::Brush || chosen.is_some_and(|i| model.adjustments()[i].tool() == Tool::Brush) {
        slides.push(Slide::Size);
    }
    if model.burn_softness_shows() {
        slides.push(Slide::Softness);
    }
    for slide in slides {
        let el = slider(app, slide, usable, theme, window, cx);
        out.push(el);
    }
    let model = &app.model;
    if model.burn_edges_shows() {
        let edges = model.burn_edges();
        let paper = theme.paper;
        let row = div()
            .id("burn-edges")
            .group("burn-edges")
            .tooltip(crate::tooltip::tip(negs_app::i18n::tr_static("Keeps brush strokes to edges in the photograph: a sky along a roofline or trees"), theme))
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(GUTTER))
            .when(!usable, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
            .when(usable, |d| d.cursor_pointer().on_click(cx.listener(|this, _, window, cx| activate(this, EDGES, window, cx))))
            .child(row_label(negs_app::i18n::tr_static("Keep to edges"), edges, theme).flex_1().group_hover("burn-edges", move |s| s.text_color(paper)))
            .child(render_tick_box("burn-edges-box".into(), edges, usable, theme, cx, |this: &mut NegsApp, _, window, cx| activate(this, EDGES, window, cx)))
            .into_any_element();
        out.push(wrap(look(EDGES, true, window, cx), row));
    }
    if let Some(outside) = model.burn_outside() {
        let paper = theme.paper;
        let row = div()
            .id("burn-outside")
            .group("burn-outside")
            .tooltip(crate::tooltip::tip(negs_app::i18n::tr_static("Works on everything outside the oval instead: burned-in corners"), theme))
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(GUTTER))
            .when(!usable, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
            .when(usable, |d| d.cursor_pointer().on_click(cx.listener(|this, _, window, cx| activate(this, OUTSIDE, window, cx))))
            .child(row_label(negs_app::i18n::tr_static("Outside the oval"), outside, theme).flex_1().group_hover("burn-outside", move |s| s.text_color(paper)))
            .child(render_tick_box("burn-outside-box".into(), outside, usable, theme, cx, |this: &mut NegsApp, _, window, cx| activate(this, OUTSIDE, window, cx)))
            .into_any_element();
        out.push(wrap(look(OUTSIDE, true, window, cx), row));
    }

    // This print: its exposure, the adjustments and the mask.
    out.push(section(negs_app::i18n::tr_static("This print"), false, theme, window));
    if let Some(row) = print_exposure {
        out.push(row);
    }
    let count = model.adjustments().len();
    for i in 0..count {
        out.push(list_row(app, i, usable, theme, window, cx));
    }
    let model = &app.model;
    if count == 0 {
        out.push(hint(negs_app::i18n::tr_static("Nothing dodged or burned yet."), false, theme));
    } else {
        let mask = model.shows_mask();
        let paper = theme.paper;
        let row = div()
            .id("burn-mask")
            .group("burn-mask")
            .tooltip(crate::tooltip::tip(negs_app::i18n::tr_static("Tints the part being changed (M): burning red, dodging blue. Only a way of looking."), theme))
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(GUTTER))
            .when(!usable, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
            .when(usable, |d| d.cursor_pointer().on_click(cx.listener(|this, _, window, cx| activate(this, MASK, window, cx))))
            .child(row_label(negs_app::i18n::tr_static("Show mask"), mask, theme).flex_1().group_hover("burn-mask", move |s| s.text_color(paper)))
            .child(render_tick_box("burn-mask-box".into(), mask, usable, theme, cx, |this: &mut NegsApp, _, window, cx| activate(this, MASK, window, cx)))
            .into_any_element();
        out.push(wrap(look(MASK, true, window, cx), row));
    }
    if !model.burn_prints() {
        out.push(hint("There’s no paper in a film scan, so this lightens and darkens the scan itself.", false, theme));
    }
    out
}

/// One of the adjustment's sliders.
fn slider(app: &NegsApp, slide: Slide, usable: bool, theme: &GpuiTheme, window: &mut Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let model = &app.model;
    let place = slide.place(model);
    let default = slide.default_place();
    let value = SliderValue { value: place, default, low: 0.0, high: slide.steps(), step: 1.0, position: place as isize, default_position: default as isize };
    // Only the strength is the edit's; the brush is no edit.
    let changed = slide == Slide::Strength && model.burn_stops() != 0.0;
    let row = RowView {
        id: SLIDER_ROWS + slide.index(),
        visible: true,
        enabled: usable,
        changed,
        title: slide.title(model).into(),
        value: slide.text(model),
        slider: Some(value),
        ..Default::default()
    };
    let look = usable.then(|| app.inspector.focus.look(Stop::Retouch(slide.part()), None, theme.paper, window, cx));
    let boxed = look.as_ref().is_some_and(|l| l.boxed);
    let state = &app.dodge_burn;
    let typing = state.typing.as_ref().filter(|(s, _)| *s == slide).map(|(_, t)| t);
    let el = render_ink_slider(
        &row,
        value,
        state.sliding.is_some_and(|(s, ..)| s == slide),
        state.hovered == Some(slide),
        typing,
        theme,
        window,
        cx,
        SliderCallbacks {
            on_bounds: Box::new(move |this: &mut NegsApp, _, b: Bounds<Pixels>| {
                let (left, width) = (f32::from(b.origin.x), f32::from(b.size.width));
                this.dodge_burn.tracks[slide.index()] = (left, width);
                if let Some((active, drag)) = this.dodge_burn.sliding.as_mut()
                    && *active == slide
                {
                    drag.set_track(left, width);
                }
            }),
            on_select: Box::new(move |this, _, window, cx| {
                this.dodge_burn.typing = None;
                this.inspector.focus.keyboard_to(Stop::Retouch(slide.part()), window, cx);
                cx.notify();
            }),
            on_track_down: Box::new(move |this, _, sv, event, window, cx| {
                this.dodge_burn.typing = None;
                if event.click_count >= 2 {
                    slide.set(this, slide.default_place());
                    this.after_model_update(cx);
                } else {
                    this.inspector.focus.focus(Stop::Retouch(slide.part()), window, cx);
                    let (left, width) = this.dodge_burn.tracks[slide.index()];
                    let press_x = f32::from(event.position.x);
                    let frac = value_to_fraction(sv.value, sv.low, sv.high);
                    let drag = TrackDrag::press(left, width, frac, press_x);
                    if drag.moved {
                        this.model.begin_interaction();
                        let fraction = f64::from(drag.fraction_for_x(press_x));
                        slide.set(this, (fraction * slide.steps()).round());
                        this.after_model_update(cx);
                    }
                    this.dodge_burn.sliding = Some((slide, drag));
                }
                cx.notify();
            }),
            on_action: Box::new(move |this, _, action, _, cx| {
                if matches!(action, RowAction::Reset { .. }) {
                    slide.set(this, slide.default_place());
                    this.after_model_update(cx);
                    cx.notify();
                }
            }),
            on_begin_edit: Box::new(move |this, _, _, window, cx| type_value(this, slide, window, cx)),
            on_edit_key: Box::new(|this, _, event, window, cx| value_key(this, event, window, cx)),
            edit_field: Box::new(|this| this.dodge_burn.value_field()),
            on_hover: Box::new(move |this, _, inside, cx| {
                if inside {
                    this.dodge_burn.hovered = Some(slide);
                } else if this.dodge_burn.hovered == Some(slide) {
                    this.dodge_burn.hovered = None;
                }
                cx.notify();
            }),
        },
        boxed.then_some(theme.paper),
    );
    let el = div().id(("burn-slider-tip", slide.index())).tooltip(crate::tooltip::tip(slide.help(), theme)).child(el);
    match look {
        Some(look) => look.wrap_with(el, false),
        None => el.into_any_element(),
    }
}

/// An adjustment in the list: on or off, its name, its shape, and ×.
fn list_row(app: &NegsApp, i: usize, usable: bool, theme: &GpuiTheme, window: &mut Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let model = &app.model;
    let a = &model.adjustments()[i];
    let (on, name, shape) = (a.on, a.label(), a.tool().word().to_lowercase());
    let chosen = model.selected_adjustment() == Some(i);
    let ring = &app.inspector.focus;
    let focusable = usable && i < LISTED;
    let part = move |k: usize| LIST + (i * 3 + k) as u8;
    let looks: Vec<Option<crate::focus::Look>> = (0..3).map(|k| focusable.then(|| ring.look(Stop::Retouch(part(k)), None, theme.paper, window, cx))).collect();
    let mut looks = looks.into_iter();
    let mut wrap = |el: AnyElement| match looks.next().flatten() {
        Some(look) => look.wrap(el),
        None => el,
    };
    let label_font = theme.ui_font(FontWeight::NORMAL);
    let tick = render_tick_box(format!("burn-on-{i}").into(), on, usable, theme, cx, move |this: &mut NegsApp, _, window, cx| activate(this, part(0), window, cx));
    let tick = div().id(("burn-on-tip", i)).tooltip(crate::tooltip::tip("Switch this adjustment off and on, to see what it does", theme)).child(tick).into_any_element();
    let name_el = div()
        .id(("burn-name", i))
        .w_full()
        .when(usable, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| activate(this, part(1), window, cx))))
        .font(label_font.clone())
        .text_size(px(12.0))
        .text_color(if chosen { theme.paper } else if on { theme.label } else { theme.dim })
        .child(name)
        .into_any_element();
    let x = div()
        .id(("burn-remove", i))
        .px(px(4.0))
        .when(usable, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| activate(this, part(2), window, cx))))
        .tooltip(crate::tooltip::tip("Remove this adjustment (Delete)", theme))
        .font(label_font.clone())
        .text_size(px(13.0))
        .text_color(theme.dim)
        .hover(|s| s.text_color(theme.paper))
        .child("×")
        .into_any_element();
    div()
        .flex()
        .items_center()
        .h(px(ROW_HEIGHT))
        .px(px(GUTTER))
        .when(chosen, |d| d.bg(theme.line.opacity(0.35)))
        .when(!usable, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
        .child(wrap(tick))
        .child(div().flex_1().min_w_0().pl(px(10.0)).child(wrap(name_el)))
        .child(div().font(label_font).text_size(px(12.0)).text_color(theme.dim).pr(px(10.0)).child(shape))
        .child(wrap(x))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use negs_app::crop::{CropSettings, Orientation, Rect, Size};

    fn lie() -> Lie {
        // A 6000 × 4000 photograph at a tenth.
        let rect = Rect::new(0.0, 0.0, 600.0, 400.0);
        Lie::new(rect, rect, Orientation::default(), CropSettings::default(), Size::new(6000.0, 4000.0), false).unwrap()
    }

    #[test]
    fn an_oval_is_its_edge_and_turns_by_its_knob() {
        let lie = lie();
        let (centre, radii) = ([0.5, 0.5], [0.1, 0.05]);
        // Its edge is where the engine has it at 1.
        for p in oval(&lie, centre, radii, 30.0, 1.0) {
            let (reach, ..) = oval_reach(&lie, centre, radii, 30.0, pixels(&lie, p));
            assert!((reach - 1.0).abs() < 1e-9);
        }
        // The knob is straight above when it isn't turned: 300 px up, and
        // dragging it to the right turns it a quarter clockwise.
        let (edge, _) = knob(&lie, centre, radii, 0.0);
        assert!((edge[0] - 0.5).abs() < 1e-12 && (pixels(&lie, edge)[1] - (2000.0 - 300.0)).abs() < 1e-9);
        let from = Shape::Ellipse { centre, radii, angle: 0.0, softness: 0.8, outside: false };
        let turned = gripped(&lie, &from, Grip::Turn, Point { x: 0.5, y: 0.2 }, Point { x: 0.9, y: 0.5 });
        let Shape::Ellipse { angle, .. } = turned else { unreachable!() };
        assert!((angle - 90.0).abs() < 1e-9, "{angle}");
    }

    #[test]
    fn a_gradient_s_lines_cross_its_direction() {
        let lie = lie();
        let (full, none) = ([0.5, 0.8], [0.5, 0.4]);
        let line = gradient_line(&lie, full, none, full).unwrap();
        assert!((line[0][1] - 0.8).abs() < 1e-12 && (line[1][1] - 0.8).abs() < 1e-12, "level across a vertical gradient");
        // 40 photograph pixels off the full line is 4 on screen.
        assert!((line_distance(&lie, full, none, full, [3000.0, 3240.0]) - 4.0).abs() < 1e-9);
        assert!(gradient_line(&lie, full, full, full).is_none());
    }

    #[test]
    fn a_new_oval_reaches_where_it_was_dragged() {
        let lie = lie();
        let shape = new_shape(&lie, Tool::Ellipse, Point { x: 0.5, y: 0.5 }, Point { x: 0.6, y: 0.4 }, 0.8);
        let Shape::Ellipse { radii, .. } = shape else { unreachable!() };
        // 600 px across and 400 down, of a 6000 px long side.
        assert!((radii[0] - 0.1).abs() < 1e-9 && (radii[1] - 400.0 / 6000.0).abs() < 1e-6, "{radii:?}");
    }

    #[test]
    fn mask_burn_is_red_and_dodge_is_blue() {
        assert!(MASK_BURN.r > 0.7 && MASK_BURN.b < 0.4, "burn mask must stay red: {MASK_BURN:?}");
        assert!(MASK_DODGE.b > 0.8 && MASK_DODGE.r < 0.5, "dodge mask must stay blue: {MASK_DODGE:?}");
    }

    #[test]
    fn brush_rings_align_half_strength_primary_and_outer_feather() {
        let lie = lie();
        // Hard brush: single ring at full radius (0.1 * 6000 * 0.1 = 60 pt), no feather ring.
        let (half, feather) = brush_rings(&lie, 0.1, 0.0);
        assert!((half - 60.0).abs() < 1e-9);
        assert_eq!(feather, None);

        // Soft brush (default 85%): primary ring at 50% coverage (0.575 * 60 = 34.5 pt),
        // dashed outer ring at 0% coverage (60 pt).
        let (half, feather) = brush_rings(&lie, 0.1, 0.85);
        assert!((half - 34.5).abs() < 1e-9);
        assert!((feather.unwrap() - 60.0).abs() < 1e-9);

        // 100% softness still keeps a visible half-strength primary ring (never collapses to 0).
        let (half, feather) = brush_rings(&lie, 0.1, 1.0);
        assert!((half - 30.0).abs() < 1e-9);
        assert!((feather.unwrap() - 60.0).abs() < 1e-9);
    }
}
