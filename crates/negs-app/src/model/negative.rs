//! Your negative (ticket 33; `EditorModel`'s negative half): reading the
//! photograph as a scan of a colour negative, finding its film base,
//! balancing and metering its print, the pickers and Crop to picture. The
//! words and pure rules are in `crate::negative`.
//!
//! Each request runs on a thread of its own that asks the helper in turn
//! (the picture's survey, the base, the meter) and lands on the UI thread
//! only if it's still the newest and the photograph is still read the way
//! it asked about; a newer request supersedes it.

use super::*;
use super::library_map as map;
use crate::negative::{self as neg, BaseStatus, Pick};
use negs_library::Item;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// How long a detection or balance that follows an edit waits for the next.
const SETTLE: Duration = Duration::from_millis(200);

/// What the negative's requests remember about this photograph.
#[derive(Default)]
pub struct Memory {
    /// A request about the negative is running: what Prep says meanwhile.
    pub working: Option<String>,
    /// The canvas takes the next click as a point to read.
    pub pick: Option<Pick>,
    /// The newest request; an older one's answer is dropped.
    request: Arc<AtomicU64>,
    /// The newest request finds the base (and balances for it).
    detecting: bool,
    /// What the rebate finder read, for each way of reading lately.
    surveys: Vec<Survey>,
    /// Each base found or picked on this photograph, and how, newest last.
    bases: Vec<(u64, Value, BaseStatus)>,
    /// Where the base was picked, kept for a re-detect after a change of
    /// film or scan light.
    point: Option<(u64, [f64; 2])>,
    /// Answers folded into the edit that asked: undo or redo putting that
    /// edit back puts the answer back too.
    folded: Vec<(u64, EditState, Vec<(String, Value)>)>,
    /// What `fold_auto` is reading now: the paths, and the state it asked for.
    folding: Option<(Vec<&'static str>, EditState)>,
    /// Edits whose answer hasn't come, and what they asked for: the
    /// enlarger's paths, or None for the base and all. One undone or
    /// followed by another change before its answer is asked again when
    /// undo or redo puts it back.
    unanswered: Vec<(u64, EditState, Option<Vec<&'static str>>)>,
    /// Your negative was tried in the tray: crop to the picture if it's kept.
    crop_pending: Option<u64>,
    /// The next `replace_state` is Undo or Redo putting an edit back.
    pub(super) undoing: bool,
    /// The next `replace_state` is a photograph opening with its saved edits.
    pub(super) opening: bool,
    /// Prep's "Backlight…" was clicked: the Backlight row shows, until
    /// another photograph opens.
    pub backlight_shown: bool,
    /// The helper's last word on the flat field (`flat_field` of a render
    /// or a negative request) and the photograph it was about (`input`).
    flat_answer: Value,
    /// Whether the photograph looks like a colour negative (`negative_check`),
    /// for its source generation; asked when the film tray opens.
    looks: Option<(u64, bool)>,
    checking: Option<u64>,
    /// Surveys running unasked, by source generation and reading.
    surveying: Vec<(u64, String)>,
}

/// What `negative_base` read along the film's edge for one reading.
#[derive(Clone, Debug)]
pub struct Survey {
    generation: u64,
    key: Option<String>,
    picture: Value,
    looks_negative: bool,
    base: Value,
    found: bool,
    edge: Option<String>,
}

impl Survey {
    fn of(generation: u64, key: Option<String>, reply: &Value) -> Self {
        let status = BaseStatus::of(reply);
        Self {
            generation,
            key,
            picture: reply["picture"].clone(),
            looks_negative: json::boolean(&reply["looks_negative"]),
            base: reply["base"].clone(),
            found: status.found,
            edge: status.edge,
        }
    }
}

/// A request's helper calls, off the UI thread.
struct Asker {
    engine: Arc<EngineClient>,
    /// The command's common fields: the photograph, film, paper and params asked about.
    template: Value,
    generation: u64,
    key: Option<String>,
    survey: Option<Survey>,
    /// The survey was read by this request: the model keeps it.
    fresh: bool,
    /// The last answer's word on the flat field.
    flat: Arc<std::sync::Mutex<Option<Value>>>,
}

impl Asker {
    fn ask(&self, name: &str, changes: &[(String, Value)], extra: &[(&str, Value)]) -> Result<Value> {
        let mut command = self.template.clone();
        command["command"] = json!(name);
        for (path, value) in changes {
            json::set(&mut command["params"], path, value.clone());
        }
        for (key, value) in extra {
            command[*key] = value.clone();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.engine.request(command, engine::timeout_for(name), move |result| {
            let _ = tx.send(result);
        });
        let reply = rx.recv().map_err(|_| anyhow!("The helper stopped"))??.1;
        if !reply["flat_field"].is_null() {
            *self.flat.lock().unwrap() = Some(reply["flat_field"].clone());
        }
        Ok(reply)
    }

    /// The picture and base a detection finds on this reading, read once.
    fn survey(&mut self) -> Result<&Survey> {
        if self.survey.is_none() {
            let reply = self.ask("negative_base", &[], &[])?;
            self.note_survey(&reply);
        }
        Ok(self.survey.as_ref().expect("surveyed"))
    }

    /// A detection without a point is this reading's survey too.
    fn note_survey(&mut self, reply: &Value) {
        self.survey = Some(Survey::of(self.generation, self.key.clone(), reply));
        self.fresh = true;
    }

    /// The picture Auto and the meter read in; None for the frame less a border.
    fn bounds(&mut self) -> Option<Value> {
        self.survey().ok().and_then(|s| neg::bounds(&s.picture))
    }

    /// The print exposure the params with `changes` meter to; None if it
    /// can't be metered (the exposure then stays).
    fn meter(&mut self, changes: &[(String, Value)]) -> Option<Value> {
        let bounds = self.bounds();
        let extra: Vec<(&str, Value)> = bounds.into_iter().map(|b| ("bounds", b)).collect();
        self.ask("negative_meter", changes, &extra).ok().map(|r| r["print_exposure"].clone()).filter(|v| !v.is_null())
    }
}

fn answer_key(state: &EditState) -> Option<String> {
    neg::key(state).map(|k| format!("{k}|{}", state.paper))
}

const MAGENTA: &str = "enlarger.m_filter_shift";
const YELLOW: &str = "enlarger.y_filter_shift";
const EXPOSURE: &str = "enlarger.print_exposure";

fn filtration(state: &EditState) -> (Value, Value) {
    (state.value("enlarger.m_filter_shift").clone(), state.value("enlarger.y_filter_shift").clone())
}

/// "Magenta 4.4, yellow −1.8, print exposure 0.87".
fn balance_sentence(changes: &[(String, Value)], decimal: char) -> String {
    let get = |path: &str| changes.iter().find(|(p, _)| p == path).map(|(_, v)| json::number(v));
    let f = |v: f64, places: usize| format!("{v:.places$}").replace('-', "−").replace('.', &decimal.to_string());
    let exposure = get("enlarger.print_exposure").map_or_else(String::new, |e| format!(", print exposure {}", f(e, 2)));
    format!("Magenta {}, yellow {}{exposure}", f(get("enlarger.m_filter_shift").unwrap_or(0.0), 1), f(get("enlarger.y_filter_shift").unwrap_or(0.0), 1))
}

/// What reading one frame of a roll found for it (`RollFrame`).
#[derive(Default)]
struct RollFrame {
    /// Its own base (from its rebate) or the roll's exposure shifted by its
    /// EXIF, and its metered print exposure.
    changes: Vec<(String, Value)>,
    /// The crop to its picture, for a frame not cropped yet.
    crop: Option<crate::crop::CropSettings>,
    /// Read with the roll's settings, it looks like a colour negative; one
    /// that doesn't is left as it was.
    looks_negative: bool,
}

/// One frame of a roll, read with the roll's settings on `helper`
/// (`readRollFrame`).
fn read_roll_frame(
    helper: &EngineClient,
    photo: &Path,
    target: &EditState,
    generation: u64,
    roll: &state::Roll,
    reference: &EditState,
    facts: Option<&crate::photo_facts::PhotoFacts>,
) -> Result<RollFrame> {
    let joined = neg::joining(roll, reference, target);
    let ask = |name: &str, params: &Value, extra: Option<(&str, Value)>| -> Result<Value> {
        let mut command = json!({"command": name, "input": photo, "source_generation": generation, "film": joined.film, "paper": joined.paper, "params": params});
        if let Some((key, value)) = extra {
            command[key] = value;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        helper.request(command, engine::timeout_for(name), move |result| {
            let _ = tx.send(result);
        });
        Ok(rx.recv().map_err(|_| anyhow!("The helper stopped"))??.1)
    };
    let found = ask("negative_base", &joined.params, None)?;
    let mut frame = RollFrame { looks_negative: json::boolean(&found["looks_negative"]), ..RollFrame::default() };
    if !frame.looks_negative {
        return Ok(frame);
    }
    let bounds = neg::bounds(&found["picture"]).map(|b| ("bounds", b));
    if json::boolean(&found["found"]) {
        frame.changes.push(("film_render.base".into(), found["base"].clone()));
        frame.changes.push(("film_render.convert.exposure_compensation_ev".into(), found["exposure_ev"].clone()));
        // Frame used its own detected base & exposure, matching `found["cast_fit"]`.
        frame.changes.push(("film_render.convert.cast_fit".into(), found["cast_fit"].clone()));
    } else {
        let light = |f: Option<&crate::photo_facts::PhotoFacts>| f.map_or((None, None, None), |f| (f.exposure, f.aperture, f.iso));
        let own = crate::photo_facts::PhotoFacts::read(photo);
        let stops = neg::scan_stops(light(own.as_ref()), light(facts));
        let ev = neg::exposure_ev(json::number(reference.value("film_render.convert.exposure_compensation_ev")), stops);
        frame.changes.push(("film_render.convert.exposure_compensation_ev".into(), json!(ev)));
        // Rebate-free roll frames inherit the reference base and EXIF-adjusted
        // exposure, so measure crossover against those settled params instead
        // of reusing the fallback-base fit returned by `negative_base`.
        let mut settled = joined.params.clone();
        for (path, value) in &frame.changes {
            json::set(&mut settled, path, value.clone());
        }
        let cast_fit = ask("negative_cast", &settled, bounds.clone())
            .ok()
            .map(|r| r["cast_fit"].clone())
            .filter(|v| !v.is_null())
            .unwrap_or(Value::Null);
        frame.changes.push(("film_render.convert.cast_fit".into(), cast_fit));
    }
    let mut metered = joined.params.clone();
    for (path, value) in &frame.changes {
        json::set(&mut metered, path, value.clone());
    }
    if let Ok(result) = ask("negative_meter", &metered, bounds) {
        if !result["print_exposure"].is_null() {
            frame.changes.push(("enlarger.print_exposure".into(), result["print_exposure"].clone()));
        }
    }
    if !target.crop.cropped() {
        frame.crop = neg::crop(&found["picture"]);
    }
    Ok(frame)
}

impl Model {
    pub fn is_negative(&self) -> bool {
        neg::is_negative(&self.state)
    }

    /// The film a negative is read as: the current one if it's a colour
    /// negative, else Portra 400 (decision 2: say so, no averaged profile).
    fn negative_film(&self, state: &EditState) -> Option<String> {
        let films = || self.stocks.iter().filter(|s| !s.paper);
        if let Some(film) = films().find(|s| s.id == state.film && neg::readable(s)) {
            return Some(film.id.clone());
        }
        if films().any(|s| s.id == neg::DEFAULT_FILM) {
            return Some(neg::DEFAULT_FILM.into());
        }
        films().find(|s| neg::readable(s)).map(|s| s.id.clone())
    }

    /// `state` read as a negative.
    pub fn negative_state(&self, from: &EditState) -> EditState {
        let mut next = from.clone();
        json::set(&mut next.params, neg::ROUTE_PATH, json!(neg::ROUTE));
        if let Some(film) = self.negative_film(from).filter(|f| *f != from.film) {
            // Entering, from a slide say, the film's own paper comes too
            // (unless the paper is locked); changing the read-as film later keeps it.
            next = state::choosing(&next, &film, false, true, &self.stocks);
            state::pair_film(&mut next, &self.stocks, !self.prefs.keep_paper);
        }
        // A negative is read and printed, never scanned as film.
        json::set(&mut next.params, "io.scan_film", json!(false));
        // The camera's preview is of the orange negative: nothing to match.
        next.brightness_match = None;
        next.undeveloped = false;
        neg::balance_scanner(&mut next, from);
        next
    }

    /// `id` chosen in the tray or a menu: a film leaves a negative (unless
    /// it's the film the negative is read as), a paper keeps it.
    pub fn choosing_stock(&self, state: &EditState, id: &str, paper: bool, read_as: bool) -> EditState {
        if read_as && !paper {
            let mut next = state::choosing(state, id, false, true, &self.stocks);
            json::set(&mut next.params, "io.scan_film", json!(false));
            return next;
        }
        let from = if !paper && neg::is_negative(state) { neg::leaving(state, &self.defaults) } else { state.clone() };
        state::choosing(&from, id, paper, self.prefs.keep_paper, &self.stocks)
    }

    /// A stock tile's helper request: as choosing it would develop, and on
    /// a negative its base found for another film, or Auto for another paper.
    pub(super) fn tile_command(&self, state: &EditState, stock: &Stock, source: &Path, generation: u64) -> Value {
        let read_as = self.tray().is_some_and(|t| t.read_as);
        let negative = neg::is_negative(state);
        let from = if negative && !stock.paper && !read_as { neg::leaving(state, &self.defaults) } else { state.clone() };
        let keep_paper = self.prefs.keep_paper || (read_as && !stock.paper);
        let mut command = previews::stock_command(&from, stock, &self.stocks, keep_paper, source, generation);
        if negative && read_as && !stock.paper && stock.id != state.film {
            command["params"]["io"]["scan_film"] = json!(false);
            let point = self.negative.point.filter(|(g, _)| *g == generation).map(|(_, p)| p);
            command["read_negative"] = point.map_or_else(|| json!({}), |p| json!({"point": p}));
        }
        if negative && stock.paper && stock.id != state.paper {
            let bounds = self.negative_survey().and_then(|s| neg::bounds(&s.picture));
            command["auto_negative"] = bounds.map_or_else(|| json!({}), |b| json!({"bounds": b}));
        }
        command
    }

    /// The label's "Your negative" outside the tray: reads the photograph
    /// as a negative, finds its base and prints it as Auto does, one undo step.
    pub fn choose_negative(&mut self) {
        if self.is_negative() || self.source.is_none() || self.cropping() {
            return;
        }
        let next = self.negative_state(&self.state);
        self.apply(next, "Read as Negative");
    }

    /// The film a negative is read as, from the plain menu.
    pub fn choose_negative_film(&mut self, id: &str) {
        let next = self.choosing_stock(&self.state, id, false, true);
        self.apply(next, "Change Negative Film");
    }

    /// The tray's "Your negative" tried: read as a negative; the base is
    /// found as part of the try.
    pub(super) fn try_negative(&mut self) {
        if !self.is_negative() {
            let next = self.negative_state(&self.state);
            self.replace_state(next);
            self.mark(dirty::TRAY);
        }
    }

    /// The film tray kept Your negative: crop to the picture it found.
    pub(super) fn negative_tray_ended(&mut self) {
        if self.negative.crop_pending.take() == Some(self.source_generation) && self.is_negative() {
            self.crop_to_found_picture();
        }
    }

    /// What the rebate finder read on this photograph as it's read now.
    fn negative_survey(&self) -> Option<&Survey> {
        let key = neg::key(&self.state)?;
        self.negative.surveys.iter().rev().find(|s| s.generation == self.source_generation && s.key.as_deref() == Some(key.as_str()))
    }

    fn keep_survey(&mut self, survey: Survey) {
        self.negative.surveys.retain(|s| s.generation == survey.generation && s.key != survey.key);
        self.negative.surveys.push(survey);
        if self.negative.surveys.len() > 8 {
            self.negative.surveys.remove(0);
        }
    }

    fn record_base(&mut self, base: Value, status: BaseStatus, generation: u64) {
        self.negative.bases.retain(|(g, b, _)| *g == generation && !neg::same_base(b, &base));
        self.negative.bases.push((generation, base, status));
        if self.negative.bases.len() > 32 {
            self.negative.bases.remove(0);
        }
    }

    /// Where the film base now shown came from, for Prep: what the
    /// detection that made it said, else how it compares with what a
    /// detection finds. None while that isn't known.
    pub fn negative_base(&self) -> Option<BaseStatus> {
        if !self.is_negative() {
            return None;
        }
        let base = self.state.value("film_render.base");
        if let Some((_, _, status)) = self.negative.bases.iter().rev().find(|(g, b, _)| *g == self.source_generation && neg::same_base(b, base)) {
            return Some(status.clone());
        }
        if neg::same_base(base, json::get(&self.defaults, "film_render.base")) {
            return None;
        }
        let survey = self.negative_survey().filter(|s| !s.base.is_null())?;
        if neg::same_base(&survey.base, base) {
            return Some(BaseStatus { found: survey.found, picked: false, edge: survey.edge.clone(), by_hand: false, from_roll: false });
        }
        // Not what a detection finds: a frame of a roll without clear film
        // of its own has the roll's; otherwise it was picked or set by hand.
        let from_roll = self.state.roll.is_some() && !survey.found;
        Some(BaseStatus { found: false, picked: false, edge: None, by_hand: !from_roll, from_roll })
    }

    /// The scan doesn't look like a colour negative, in Prep's words.
    pub fn negative_warning(&self) -> Option<&'static str> {
        let survey = self.negative_survey()?;
        (self.is_negative() && !survey.looks_negative).then(|| neg::not_negative(self.is_raw))
    }

    /// Prep's Film base line.
    pub fn negative_sentence(&self) -> String {
        if let Some(working) = &self.negative.working {
            return working.clone();
        }
        match self.negative_base() {
            Some(base) => base.sentence(self.state.orientation()),
            None => format!("Reading the negative as {}.", self.film_name()),
        }
    }

    pub fn negative_busy(&self) -> bool {
        self.negative.working.is_some()
    }

    pub fn negative_pick(&self) -> Option<Pick> {
        self.negative.pick
    }

    /// Prep's pickers: the canvas takes the next click as a point to read.
    pub fn begin_negative_pick(&mut self, pick: Pick) {
        if !self.is_negative() || self.negative_busy() {
            return;
        }
        self.end_tray(true);
        self.negative.pick = Some(pick);
        self.mark(dirty::CANVAS | dirty::INSPECTOR | dirty::STATUS);
    }

    /// Esc while picking.
    pub fn cancel_negative_pick(&mut self) -> bool {
        let picking = self.negative.pick.take().is_some();
        if picking {
            self.mark(dirty::CANVAS | dirty::INSPECTOR | dirty::STATUS);
        }
        picking
    }

    /// The crop the canvas shows: picking the base shows the whole frame,
    /// unstraightened but still flipped and turned, since the rebate is
    /// usually cropped off (`NegsApp.canvas`).
    pub fn shown_crop(&self) -> crate::crop::CropSettings {
        if self.negative.pick == Some(Pick::Base) { crate::crop::CropSettings::default() } else { self.state.crop }
    }

    /// A click on the canvas while picking, at `shown` (fractions of the
    /// photograph as shown): back through the crop, its straightening, the
    /// turns and the flip to the whole photograph
    /// (`PhotographView.photographFraction`).
    pub fn picked_shown_point(&mut self, shown: [f64; 2]) {
        let point = crate::crop::unshown_point(self.state.orientation(), &self.shown_crop(), self.shown_image_size(), shown).map_or([-1.0, -1.0], |p| [p.x, p.y]);
        self.picked_negative_point(point);
    }

    /// A click on the canvas while picking: `point` is a fraction of the
    /// whole, uncropped photograph, from its top left.
    pub fn picked_negative_point(&mut self, point: [f64; 2]) {
        let Some(pick) = self.negative.pick.take() else { return };
        self.mark(dirty::CANVAS | dirty::INSPECTOR | dirty::STATUS);
        if !(0.0..=1.0).contains(&point[0]) || !(0.0..=1.0).contains(&point[1]) {
            return;
        }
        match pick {
            Pick::Base => self.detect_negative_base(Some(point), true, false, self.kept_roll()),
            Pick::Neutral => self.negative_print("negative_neutral", Some(point), "Balancing on the grey…", "Pick Neutral"),
        }
    }

    fn begin_negative(&mut self, working: &str, detecting: bool) -> u64 {
        let request = self.negative.request.fetch_add(1, Ordering::Relaxed) + 1;
        self.negative.working = Some(working.into());
        self.negative.detecting = detecting;
        self.negative.folding = None;
        self.mark(dirty::INSPECTOR);
        request
    }

    fn end_negative(&mut self, request: u64) {
        if self.negative.request.load(Ordering::Relaxed) == request {
            self.negative.working = None;
            self.negative.detecting = false;
            self.negative.folding = None;
            self.mark(dirty::INSPECTOR);
        }
    }

    /// Runs `work` off the UI thread with the helper, then `done` with its
    /// answer if it's still the newest request and the photograph is still
    /// read as it asked. `settle`: wait a moment first, so trying film after
    /// film reads only the last.
    fn run_negative<T: Send + 'static>(
        &mut self,
        working: &str,
        detecting: bool,
        settle: bool,
        work: impl FnOnce(&mut Asker) -> Result<T> + Send + 'static,
        done: impl FnOnce(&mut Model, T) + Send + 'static,
    ) {
        let (Some(engine), Some(source)) = (self.engine.clone(), self.source.clone()) else { return };
        let snapshot = self.render_state();
        let generation = self.source_generation;
        let mut asker = Asker {
            engine,
            template: json!({"input": source, "source_generation": generation, "film": snapshot.film, "paper": snapshot.paper, "params": snapshot.params}),
            generation,
            key: neg::key(&snapshot),
            survey: self.negative_survey().cloned(),
            fresh: false,
            flat: Default::default(),
        };
        let request = self.begin_negative(working, detecting);
        let newest = self.negative.request.clone();
        let asked = answer_key(&self.state);
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::Builder::new()
            .name("negative".into())
            .spawn(move || {
                #[cfg(test)]
                let _background = background;
                if settle {
                    std::thread::sleep(SETTLE);
                }
                let result = if newest.load(Ordering::Relaxed) == request { Some(work(&mut asker)) } else { None };
                let flat = asker.flat.lock().unwrap().take();
                let survey = asker.fresh.then_some(asker.survey).flatten();
                host::post(move |model: &mut Model| {
                    if let Some(flat) = flat.filter(|_| generation == model.source_generation) {
                        model.note_flat_field(&flat);
                    }
                    if let Some(survey) = survey.filter(|s| s.generation == model.source_generation) {
                        model.keep_survey(survey);
                    }
                    let current = model.negative.request.load(Ordering::Relaxed) == request
                        && generation == model.source_generation
                        && answer_key(&model.state) == asked
                        && !model.closing;
                    match result {
                        Some(Ok(answer)) if current => done(model, answer),
                        Some(Err(error)) if current => model.report(&error),
                        _ => {}
                    }
                    model.end_negative(request);
                    model.mark(dirty::INSPECTOR | dirty::STATUS);
                });
            })
            .ok();
    }

    /// The roll this frame prints with the filtration of: finding its base
    /// again keeps that, so the roll stays alike.
    pub(super) fn kept_roll(&self) -> Option<state::Roll> {
        self.state.roll.clone().filter(|r| r.filtered(&self.state) && r.paper.as_ref().is_none_or(|p| *p == self.state.paper))
    }

    /// Finds the film base (or reads it at `point`, fractions of the whole
    /// photograph) and prints the frame as Auto does, or with `roll`'s
    /// filtration and its own metered exposure. `undoable`: its own undo
    /// step (Find again, a pick); else folded into the edit that asked.
    /// `crop`: then crops to the picture found, as its own undo step,
    /// unless the photograph is cropped.
    fn detect_negative_base(&mut self, point: Option<[f64; 2]>, undoable: bool, crop: bool, roll: Option<state::Roll>) {
        if !self.is_negative() {
            return;
        }
        let generation = self.source_generation;
        if let Some(point) = point {
            self.negative.point = Some((generation, point));
        }
        let point = point.or_else(|| self.negative.point.filter(|(g, _)| *g == generation).map(|(_, p)| p));
        let asked = self.state.clone();
        if !undoable {
            self.note_unanswered(None);
        }
        let working = if point.is_none() { "Finding the film base…" } else { "Reading the base…" };
        self.run_negative(
            working,
            true,
            !undoable,
            move |asker| {
                let extra: Vec<(&str, Value)> = point.map(|p| ("point", json!(p))).into_iter().collect();
                let reply = asker.ask("negative_base", &[], &extra)?;
                if point.is_none() {
                    asker.note_survey(&reply);
                }
                let mut changes: Vec<(String, Value)> = vec![
                    ("film_render.base".into(), reply["base"].clone()),
                    ("film_render.convert.exposure_compensation_ev".into(), reply["exposure_ev"].clone()),
                    ("film_render.convert.cast_fit".into(), reply["cast_fit"].clone()),
                ];
                // No exposure when there was no picture to meter: it stays.
                let exposure = if let Some(roll) = roll {
                    changes.extend([(MAGENTA.into(), json!(roll.magenta)), (YELLOW.into(), json!(roll.yellow))]);
                    asker.meter(&changes)
                } else {
                    changes.extend([(MAGENTA.into(), reply["m_filter_shift"].clone()), (YELLOW.into(), reply["y_filter_shift"].clone())]);
                    Some(reply["print_exposure"].clone()).filter(|v| !v.is_null())
                };
                changes.extend(exposure.map(|e| (EXPOSURE.to_string(), e)));
                Ok((reply, changes))
            },
            move |model, (reply, changes)| {
                let status = BaseStatus::of(&reply);
                model.record_base(reply["base"].clone(), status.clone(), generation);
                if undoable {
                    let next = model.answered(&changes, &asked);
                    model.apply(next, if point.is_none() { "Detect Film Base" } else { "Pick Film Base" });
                } else {
                    model.fold_negative(changes, asked, generation);
                }
                model.status = status.sentence(model.state.orientation());
                if crop {
                    // Trying Your negative in the tray: crop once it's kept.
                    if model.tray().is_some() {
                        model.negative.crop_pending = Some(generation);
                    } else {
                        model.crop_to_found_picture();
                    }
                }
            },
        );
    }

    /// The edit now shown waits for `paths` of the enlarger, or its base.
    fn note_unanswered(&mut self, paths: Option<Vec<&'static str>>) {
        let (generation, state) = (self.source_generation, self.state.clone());
        self.negative.unanswered.retain(|(g, a, _)| *g == generation && *a != state);
        self.negative.unanswered.push((generation, state, paths));
        if self.negative.unanswered.len() > 16 {
            self.negative.unanswered.remove(0);
        }
    }

    /// The state with an answer's `changes`, except where a value was set
    /// since it was `asked` for: the newer hand wins.
    fn answered(&self, changes: &[(String, Value)], asked: &EditState) -> EditState {
        let mut next = self.state.clone();
        for (path, value) in changes {
            if json::same(self.state.value(path), asked.value(path)) {
                json::set(&mut next.params, path, value.clone());
            }
        }
        next
    }

    fn fold_negative(&mut self, changes: Vec<(String, Value)>, asked: EditState, generation: u64) {
        let next = self.answered(&changes, &asked);
        self.negative.unanswered.retain(|(g, a, _)| *g == generation && *a != asked);
        self.negative.folded.retain(|(g, a, _)| *g == generation && *a != asked);
        self.negative.folded.push((generation, asked, changes));
        if self.negative.folded.len() > 16 {
            self.negative.folded.remove(0);
        }
        self.replace_state(next);
    }

    /// Undo or redo put back a negative's edit: one undone before its
    /// answer came gets it back; one whose base was never found finds it now.
    fn restore_negative_answer(&mut self) {
        if !self.is_negative() {
            return;
        }
        let generation = self.source_generation;
        if let Some((_, _, changes)) = self.negative.folded.iter().rev().find(|(g, a, _)| *g == generation && *a == self.state).cloned() {
            let mut next = self.state.clone();
            for (path, value) in changes {
                json::set(&mut next.params, &path, value);
            }
            self.replace_state(next);
        } else if let Some((_, _, Some(paths))) = self.negative.unanswered.iter().find(|(g, a, _)| *g == generation && *a == self.state).cloned() {
            self.fold_auto(&paths);
        } else if self.negative.unanswered.iter().any(|(g, a, _)| *g == generation && *a == self.state)
            || neg::same_base(self.state.value("film_render.base"), json::get(&self.defaults, "film_render.base"))
        {
            self.detect_negative_base(None, false, false, None);
        }
    }

    /// After an edit (`replace_state`): entering negative mode, or a new
    /// film, scan light or white balance, finds the base and prints it as Auto does;
    /// a new paper prints it as Auto does there. Both are part of that edit.
    /// Entering also crops to the picture, as a step of its own.
    pub(super) fn follow_negative(&mut self, old: &EditState, undoing: bool) {
        // Opening isn't an edit: what's saved is what shows.
        if self.negative.opening {
            return;
        }
        let Some(key) = neg::key(&self.state) else {
            if neg::key(old).is_some() {
                self.negative.pick = None;
                self.negative.crop_pending = None;
                // Back to a scene: Match camera brightness as for a new photograph.
                if self.state.brightness_match.is_none() && !undoing {
                    if let Some(found) = self.new_match() {
                        let mut next = self.state.clone();
                        next.brightness_match = Some(found);
                        self.replace_state(next);
                    }
                }
            }
            return;
        };
        if undoing {
            return self.restore_negative_answer();
        }
        let before = neg::key(old);
        if before.as_deref() != Some(key.as_str()) {
            self.detect_negative_base(None, false, before.is_none(), None);
        } else if self.state.paper != old.paper {
            if self.negative.detecting && self.negative_busy() {
                // A detection still running prints for the old paper.
                self.detect_negative_base(None, false, false, None);
            } else if filtration(&self.state) == filtration(old) {
                self.fold_auto(&[MAGENTA, YELLOW, EXPOSURE]);
            }
        }
    }

    /// After a reset on a negative that put back its base, balance or print
    /// exposure (`paths`, None for all): found again as part of the reset.
    /// The filtration or print exposure alone is Auto's for those on the
    /// base it has, so the rest stays as set. `roll`: the roll whose
    /// filtration it had before (`kept_roll`).
    pub(super) fn refind_negative(&mut self, paths: Option<&[&str]>, roll: Option<state::Roll>) {
        if !self.is_negative() {
            return;
        }
        let found: Option<Vec<&str>> = paths.map(|p| p.iter().copied().filter(|p| neg::is_found(p)).collect());
        match found {
            Some(found) if found.is_empty() => {}
            Some(found) if found.iter().all(|p| [MAGENTA, YELLOW, EXPOSURE].contains(p)) && !(self.negative.detecting && self.negative_busy()) => {
                let asked = [MAGENTA, YELLOW, EXPOSURE].into_iter().filter(|p| found.contains(p)).collect::<Vec<_>>();
                self.fold_auto(&asked);
            }
            _ => self.detect_negative_base(None, false, false, roll),
        }
    }

    /// `paths` of the enlarger as Auto prints this frame on the base it
    /// has, folded into the edit that asked: a new paper, or a reset. The
    /// print exposure alone is metered for the filtration as it is.
    fn fold_auto(&mut self, paths: &[&'static str]) {
        let (asked, generation) = (self.state.clone(), self.source_generation);
        let decimal = host::decimal_separator();
        let mut paths = paths.to_vec();
        // One still on its way is cancelled by this: its paths come too,
        // unless set by hand since.
        if let Some((owing, before)) = self.negative.folding.take().filter(|_| self.negative_busy()) {
            paths.extend(owing.into_iter().filter(|p| json::same(self.state.value(p), before.value(p))));
            paths = [MAGENTA, YELLOW, EXPOSURE].into_iter().filter(|p| paths.contains(p)).collect();
        }
        self.note_unanswered(Some(paths.clone()));
        let folding = (paths.clone(), asked.clone());
        self.run_negative(
            "Printing like a minilab…",
            false,
            true,
            move |asker| {
                let bounds = asker.bounds();
                let extra: Vec<(&str, Value)> = bounds.into_iter().map(|b| ("bounds", b)).collect();
                let name = if paths == [EXPOSURE] { "negative_meter" } else { "negative_auto" };
                let reply = asker.ask(name, &[], &extra)?;
                Ok(paths.iter().map(|p| (p.to_string(), reply[p.trim_start_matches("enlarger.")].clone())).collect::<Vec<_>>())
            },
            move |model, changes| {
                model.negative.folding = None;
                model.fold_negative(changes, asked, generation);
                model.status = model.enlarger_sentence(decimal);
            },
        );
        self.negative.folding = Some(folding);
    }

    /// Prep › Find again, forgetting a picked point.
    pub fn redetect_negative_base(&mut self) {
        self.negative.point = None;
        self.detect_negative_base(None, true, false, self.kept_roll());
    }

    /// Prep › Auto: a minilab's print of this frame.
    pub fn auto_print_negative(&mut self) {
        self.negative_print("negative_auto", None, "Printing like a minilab…", "Auto Print");
    }

    /// Auto, or the neutral picker: the magenta and yellow, then the print
    /// exposure metered for them, as one undo step.
    fn negative_print(&mut self, name: &'static str, point: Option<[f64; 2]>, working: &str, action: &'static str) {
        if self.browsing() {
            return;
        }
        if !self.is_negative() || self.negative_busy() {
            return;
        }
        let decimal = host::decimal_separator();
        let asked = self.state.clone();
        self.run_negative(
            working,
            false,
            false,
            move |asker| {
                let mut extra: Vec<(&str, Value)> = point.map(|p| ("point", json!(p))).into_iter().collect();
                if point.is_none() {
                    extra.extend(asker.bounds().map(|b| ("bounds", b)));
                }
                let reply = asker.ask(name, &[], &extra)?;
                let mut changes: Vec<(String, Value)> =
                    vec![("enlarger.m_filter_shift".into(), reply["m_filter_shift"].clone()), ("enlarger.y_filter_shift".into(), reply["y_filter_shift"].clone())];
                let exposure = Some(reply["print_exposure"].clone()).filter(|v| !v.is_null()).or_else(|| asker.meter(&changes));
                changes.extend(exposure.map(|e| ("enlarger.print_exposure".to_string(), e)));
                Ok(changes)
            },
            move |model, changes| {
                let next = model.answered(&changes, &asked);
                model.apply(next, action);
                model.status = model.enlarger_sentence(decimal);
            },
        );
    }

    /// The enlarger as set now, for the status line.
    fn enlarger_sentence(&self, decimal: char) -> String {
        balance_sentence(&[MAGENTA, YELLOW, EXPOSURE].map(|p| (p.to_string(), self.value(p).clone())), decimal)
    }

    /// Prep › Crop to picture: the picture inside the clear film, levelled
    /// by the rebate, as one undo step.
    pub fn crop_to_picture(&mut self) {
        if !self.is_negative() || self.negative_busy() || self.cropping() {
            return;
        }
        self.run_negative(
            "Finding the picture…",
            false,
            false,
            |asker| Ok(asker.survey()?.picture.clone()),
            |model, picture| match neg::crop(&picture) {
                Some(crop) if !model.cropping() => {
                    let mut next = model.state.clone();
                    next.crop = crop;
                    model.apply(next, "Crop to Picture");
                }
                Some(_) => {}
                None => model.status = "No clear film round the picture to crop to: crop it by hand.".into(),
            },
        );
    }

    /// The crop to the picture last found, as its own undo step, unless the
    /// photograph is cropped already (its crop is the user's).
    fn crop_to_found_picture(&mut self) {
        if !self.is_negative() || self.state.crop.cropped() || self.cropping() {
            return;
        }
        let Some(crop) = self.negative_survey().and_then(|s| neg::crop(&s.picture)) else { return };
        let mut next = self.state.clone();
        next.crop = crop;
        self.apply(next, "Crop to Picture");
    }

    /// The helper found the photograph looks like a colour negative: the
    /// film tray opens on Scan. False while that isn't known yet.
    pub fn looks_like_a_negative(&self) -> bool {
        self.negative.looks.is_some_and(|(generation, looks)| generation == self.source_generation && looks)
    }

    /// Asks whether the photograph looks like a colour negative, read as the
    /// film it would be read as, from the source its preview decoded
    /// (`checkLooksNegative`). Once per source generation, and only once a
    /// develop has decoded the source; an open film tray moves to Scan on a yes.
    pub(super) fn check_looks_negative(&mut self) {
        let generation = self.source_generation;
        if self.negative.looks.is_some_and(|(g, _)| g == generation) || self.negative.checking == Some(generation) || !self.has_developed_frame() {
            return;
        }
        let (Some(engine), Some(source), Some(film)) = (self.engine.clone(), self.source.clone(), self.negative_film(&self.state)) else { return };
        self.negative.checking = Some(generation);
        let command = json!({"command": "negative_check", "input": source, "source_generation": generation, "film": film, "params": self.render_state().params});
        engine.request(command, engine::timeout_for("negative_check"), move |result| {
            host::post(move |model: &mut Model| {
                if model.negative.checking == Some(generation) {
                    model.negative.checking = None;
                }
                let Ok((_, result)) = result else { return };
                if generation != model.source_generation {
                    return;
                }
                model.negative.looks = Some((generation, json::boolean(&result["looks_negative"])));
                if model.looks_like_a_negative()
                    && let Some(tray) = model.previews.tray.as_mut().filter(|t| !t.paper && !t.read_as)
                {
                    tray.opens_on_scan = true;
                    model.mark(dirty::TRAY);
                }
            });
        });
    }

    /// A negative shown without its survey (opened again, at launch, or put
    /// back by undo with another reading) is surveyed once its preview is
    /// in, so Prep's warning and Film base line are there unasked
    /// (`surveyNegativeIfNeeded`). Not while a detection that answers it runs.
    pub(super) fn survey_negative_if_needed(&mut self) {
        if !self.is_negative() || self.negative_survey().is_some() || (self.negative.detecting && self.negative_busy()) {
            return;
        }
        let snapshot = self.render_state();
        let (Some(engine), Some(source), Some(key)) = (self.engine.clone(), self.source.clone(), neg::key(&snapshot)) else { return };
        let generation = self.source_generation;
        let tag = (generation, key.clone());
        if self.negative.surveying.contains(&tag) {
            return;
        }
        self.negative.surveying.push(tag.clone());
        let command = json!({"command": "negative_base", "input": source, "source_generation": generation, "film": snapshot.film, "paper": snapshot.paper, "params": snapshot.params});
        engine.request(command, engine::timeout_for("negative_base"), move |result| {
            host::post(move |model: &mut Model| {
                model.negative.surveying.retain(|t| *t != tag);
                let Ok((_, reply)) = result else { return };
                if generation != model.source_generation {
                    return;
                }
                model.note_flat_field(&reply["flat_field"]);
                model.keep_survey(Survey::of(generation, Some(key), &reply));
                model.mark(dirty::INSPECTOR);
            });
        });
    }

    /// Keeps the helper's answer about the flat field for this photograph.
    pub(super) fn note_flat_field(&mut self, answer: &Value) {
        let Some(source) = &self.source else { return };
        if answer.is_null() {
            return;
        }
        let mut answer = answer.clone();
        answer["input"] = json!(source);
        if answer != self.negative.flat_answer {
            self.negative.flat_answer = answer;
            self.mark(dirty::INSPECTOR);
        }
    }

    /// Prep's Flat field row: this frame's light frame and whether it was used.
    pub fn flat_field(&self) -> neg::FlatField {
        let answer = &self.negative.flat_answer;
        let mine = self.source.as_ref().is_some_and(|s| answer["input"] == json!(s));
        neg::FlatField::of(json::string(self.value(neg::FLAT_FIELD)), if mine { answer } else { &Value::Null })
    }

    /// Prep › Flat field › Choose…: the light frame for this negative (and,
    /// with Use for whole roll, its roll). Finding the base again follows.
    pub fn choose_flat_field(&mut self, light: &Path) {
        if !self.is_negative() || self.cropping() || self.negative_busy() {
            return;
        }
        let mut next = self.state.clone();
        json::set(&mut next.params, neg::FLAT_FIELD, json!(light.to_string_lossy()));
        self.apply(next, "Choose Flat Field");
    }

    /// Prep › Flat field › Off.
    pub fn clear_flat_field(&mut self) {
        if !self.is_negative() || self.cropping() || self.negative_busy() || !self.flat_field().is_on() {
            return;
        }
        let mut next = self.state.clone();
        json::set(&mut next.params, neg::FLAT_FIELD, json!(""));
        self.apply(next, "Flat Field Off");
    }

    /// Prep › DCP profile › Choose…: load an Adobe DNG Camera Profile (`.dcp`).
    pub fn choose_dcp_profile(&mut self, path: &Path) {
        if !self.is_raw {
            return;
        }
        let name = spektrafilm_io::dcp::read_profile_name(path)
            .or_else(|| path.file_stem().and_then(|s| s.to_str()).map(String::from))
            .unwrap_or_default();
        let mut next = self.state.clone();
        json::set(&mut next.params, state::RAW_COLOR_PROFILE_MODE, json!("dcp"));
        json::set(&mut next.params, state::DCP_PATH, json!(path.to_string_lossy()));
        json::set(&mut next.params, state::DCP_NAME, json!(name));
        self.apply(next, "Choose DCP Profile");
    }

    /// Prep › DCP profile › Off.
    pub fn clear_dcp_profile(&mut self) {
        let mut next = self.state.clone();
        json::set(&mut next.params, state::DCP_PATH, json!(""));
        json::set(&mut next.params, state::DCP_NAME, json!(""));
        self.apply(next, "Clear DCP Profile");
    }

    // MARK: Darkroom roll (§9.2, §9.3)

    /// Prep › Roll's filtration: a frame that set its own goes back to the
    /// roll's magenta and yellow, its exposure metered again.
    pub fn use_roll_filtration(&mut self) {
        if !self.is_negative() || self.negative_busy() || self.cropping() {
            return;
        }
        let Some(roll) = self.state.roll.clone().filter(|r| !r.filtered(&self.state)) else { return };
        let decimal = host::decimal_separator();
        let (m, y) = (roll.magenta, roll.yellow);
        self.run_negative(
            "Metering the print…",
            false,
            false,
            move |asker| {
                let mut changes: Vec<(String, Value)> = vec![("enlarger.m_filter_shift".into(), json!(m)), ("enlarger.y_filter_shift".into(), json!(y))];
                if let Some(exposure) = asker.meter(&changes) {
                    changes.push(("enlarger.print_exposure".into(), exposure));
                }
                Ok(changes)
            },
            move |model, changes| {
                if model.state.roll.as_ref() != Some(&roll) {
                    return;
                }
                let mut next = model.state.clone();
                for (path, value) in &changes {
                    json::set(&mut next.params, path, value.clone());
                }
                model.apply(next, "Use Roll\u{2019}s Filtration");
                model.status = balance_sentence(&changes, decimal);
            },
        );
    }

    /// Prep › Use for whole roll (`useNegativeForRoll`): every photograph in
    /// view is printed as a frame of this roll (§9.2), as one undo step.
    /// The film, paper, backlight, base tuning and filtration are this
    /// frame's; a frame of the roll that set its own filtration keeps it.
    /// Each other frame is read first, on a helper of its own: its base
    /// from its own rebate when it shows clear film, else this frame's
    /// with the exposure shifted by the camera's settings (§9.3); its print
    /// exposure metered; and, if uncropped, the crop to its picture. One
    /// that doesn't look like a colour negative read so is skipped. This
    /// one is checked too; if it doesn't, nothing changes.
    pub fn use_negative_for_roll(&mut self) {
        if !self.is_negative() || self.negative_busy() || self.cropping() || self.source.is_none() {
            return;
        }
        let Some(paths) = self.engine_paths().cloned() else { return };
        let open = self.library_item();
        let mut items = self.shown_items();
        if let Some(open) = &open
            && !items.contains(open)
        {
            items.insert(0, open.clone());
        }
        let reference = self.state.clone();
        let id = match (&reference.roll, self.shelf.library.as_mut()) {
            (Some(roll), _) => roll.id.clone(),
            (None, Some(library)) => library.new_id(),
            (None, None) => format!("{:08x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u32)),
        };
        let roll = state::Roll {
            id,
            magenta: json::number(reference.value("enlarger.m_filter_shift")),
            yellow: json::number(reference.value("enlarger.y_filter_shift")),
            paper: Some(reference.paper.clone()),
        };
        // Without sidecars only the open photograph changes.
        let sidecars = self.shelf.library.as_ref().is_some_and(|_| self.prefs.library.sidecars());
        let limit = self.state.limit_preview;
        let others: Vec<(Item, Option<EditState>)> = if sidecars {
            let library = self.shelf.library.as_mut().expect("library");
            items
                .iter()
                .filter(|i| Some(*i) != open.as_ref())
                .map(|i| (i.clone(), library.opening_state(i).and_then(|s| map::from_library(&s, limit).ok())))
                .collect()
        } else {
            vec![]
        };
        let source = self.source.clone().expect("source");
        let (job_roll, job_reference) = (roll.clone(), reference.clone());
        self.run_negative(
            "Reading the roll…",
            false,
            false,
            move |asker| {
                // This frame is checked like the others, never taken on trust.
                if !asker.survey()?.looks_negative {
                    return Ok(None);
                }
                let mut frames: HashMap<Item, RollFrame> = HashMap::new();
                if others.is_empty() {
                    return Ok(Some(frames));
                }
                // A helper of its own, so the open photograph's decode stays.
                let helper = EngineClient::start(paths)?;
                let facts = crate::photo_facts::PhotoFacts::read(&source);
                let count = others.len();
                for (index, (item, target)) in others.into_iter().enumerate() {
                    let words = format!("Reading frame {} of {count}…", index + 1);
                    host::post(move |model: &mut Model| {
                        if model.negative.working.as_deref().is_some_and(|w| w.starts_with("Reading")) {
                            model.negative.working = Some(words);
                            model.mark(dirty::INSPECTOR);
                        }
                    });
                    let Some(target) = target else { continue };
                    let frame = read_roll_frame(&helper, &item.photo, &target, index as u64 + 1, &job_roll, &job_reference, facts.as_ref())?;
                    frames.insert(item, frame);
                }
                helper.stop();
                Ok(Some(frames))
            },
            move |model, frames: Option<HashMap<Item, RollFrame>>| {
                let Some(frames) = frames else {
                    model.status = "The roll wasn't shared: this photograph doesn't look like a negative.".into();
                    model.show_note(negs_library::Note { text: "Roll Not Shared".into(), detail: Some("this photograph doesn't look like a negative".into()), count: 1 });
                    return;
                };
                if model.library_item() != open {
                    model.status = "The roll wasn't changed: the photograph changed meanwhile.".into();
                    return;
                }
                let skipped: Vec<Item> = items.iter().filter(|i| frames.get(*i).is_some_and(|f| !f.looks_negative)).cloned().collect();
                let joining: Vec<Item> = items.iter().filter(|i| !skipped.contains(i)).cloned().collect();
                if model.shelf.library.is_none() || open.is_none() {
                    // Not in a library: this photograph alone becomes the roll's first frame.
                    let mut next = model.state.clone();
                    next.roll = Some(roll);
                    model.apply(next, "Use for Whole Roll");
                } else {
                    let open = open.clone().expect("open");
                    let (limit, reference) = (model.state.limit_preview, reference.clone());
                    model.library_action(
                        |library| {
                            library.change_each_edit(&joining, "Use for Whole Roll", "Roll Shared", |item, target| {
                                let Ok(target) = map::from_library(target, limit) else { return target.clone() };
                                let next = if *item == open {
                                    EditState { roll: Some(roll.clone()), ..target }
                                } else {
                                    let mut next = neg::joining(&roll, &reference, &target);
                                    if let Some(frame) = frames.get(item) {
                                        for (path, value) in &frame.changes {
                                            json::set(&mut next.params, path, value.clone());
                                        }
                                        if let Some(crop) = frame.crop.filter(|_| !next.crop.cropped()) {
                                            next.crop = crop;
                                        }
                                    }
                                    next
                                };
                                map::to_library(&next)
                            })
                        },
                        None,
                    );
                }
                if !skipped.is_empty() {
                    let words = neg::skipped(skipped.len());
                    if let Some((note, _)) = model.shelf.note.as_mut() {
                        let detail = words.trim_end_matches('.').to_string();
                        note.detail = Some(note.detail.take().map_or(detail.clone(), |d| format!("{d} · {detail}")));
                    }
                    model.status = words;
                }
            },
        );
    }

    /// A new photograph: nothing read on the last one applies.
    pub(super) fn forget_negative(&mut self) {
        self.negative.pick = None;
        self.negative.crop_pending = None;
        self.negative.point = None;
        self.negative.request.fetch_add(1, Ordering::Relaxed);
        self.negative.working = None;
        self.negative.detecting = false;
        self.negative.backlight_shown = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_balance_reads_as_the_macs() {
        let changes = vec![
            ("enlarger.m_filter_shift".to_string(), json!(4.43)),
            ("enlarger.y_filter_shift".to_string(), json!(-1.81)),
            ("enlarger.print_exposure".to_string(), json!(0.8712)),
        ];
        assert_eq!(balance_sentence(&changes, '.'), "Magenta 4.4, yellow −1.8, print exposure 0.87");
        assert_eq!(balance_sentence(&changes[..2], ','), "Magenta 4,4, yellow −1,8");
    }
}
