//! The New Preset sheet's choices: which groups, and which of the
//! photograph's changed settings, a preset saves; and what a saved preset
//! says it holds. The groups and their params paths are the engine's (the
//! catalog's `preset_groups`, `spektrafilm_core::preset_selection`); the rows
//! are the edits list's ([`edits::edits`]), and one for every other changed
//! setting of a group.

use serde_json::{Map, Value, json};

use crate::border::{self, BorderColor, BorderSettings, BorderStyle};
use crate::edits::{self, Tab, Target};
use crate::inspector_view::InspectorFacts;
use crate::json;
use crate::state;

/// A group of the sheet, in the sheet's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Film,
    Lab,
    Scan,
    WhiteBalance,
    Prep,
    Vignette,
    Border,
}

impl Section {
    pub const ALL: [Section; 7] =
        [Section::Film, Section::Lab, Section::Scan, Section::WhiteBalance, Section::Prep, Section::Vignette, Section::Border];

    /// Its name in the preset file and in the remembered groups.
    pub fn id(self) -> &'static str {
        match self {
            Section::Film => "film",
            Section::Lab => "lab",
            Section::Scan => "scan",
            Section::WhiteBalance => "white_balance",
            Section::Prep => "prep",
            Section::Vignette => "vignette",
            Section::Border => "border",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Section::Film => "Film and paper",
            Section::Lab => "Lab",
            Section::Scan => "Scan",
            Section::WhiteBalance => "White balance and metering",
            Section::Prep => "Prep tone, color and detail",
            Section::Vignette => "Vignette",
            Section::Border => "Border",
        }
    }

    /// Its name in a saved preset's description.
    fn short(self) -> &'static str {
        match self {
            Section::Film => "film and paper",
            Section::Lab => "Lab",
            Section::Scan => "Scan",
            Section::WhiteBalance => "white balance",
            Section::Prep => "Prep",
            Section::Vignette => "vignette",
            Section::Border => "border",
        }
    }

    /// Whether it ends in "Everything else, at its default".
    pub fn has_rest(self) -> bool {
        !matches!(self, Section::Film | Section::Border)
    }

    /// Whether it starts ticked before any preset was saved.
    fn on_at_first(self) -> bool {
        !matches!(self, Section::Prep | Section::Border)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Off,
    On,
    /// A dash: some of it.
    Mixed,
}

/// What of the sheet can hold the keys, in Tab order; groups and their rows
/// by place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Name,
    All,
    NoneAll,
    Disclosure(usize),
    Group(usize),
    Row(usize, usize),
    Rest(usize),
    Cancel,
    Save,
}

/// One setting of an open group.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub title: String,
    pub value: String,
    /// Its entry in the file's choice: a params path, or a joined prefix.
    entry: String,
    pub ticked: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub section: Section,
    pub rows: Vec<Row>,
    /// "Everything else, at its default", where the group has the line; for a
    /// group with nothing changed, its tick, as for the border.
    pub rest: bool,
    pub open: bool,
    /// Why it can't be saved: nothing set, or not from a negative.
    pub dimmed: Option<&'static str>,
    /// The film on its paper, or the border.
    summary: String,
    /// The group tick as remembered, kept while dimmed.
    remembered: bool,
}

impl Group {
    pub fn tick(&self) -> Tick {
        if self.dimmed.is_some() {
            return Tick::Off;
        }
        // The border has one tick and no rows: `rest` holds it.
        let rest = self.section.has_rest() || self.section == Section::Border;
        let mut ticks = self.rows.iter().map(|r| r.ticked).chain(rest.then_some(self.rest));
        let first = ticks.next().unwrap_or(false);
        if ticks.any(|t| t != first) {
            Tick::Mixed
        } else if first {
            Tick::On
        } else {
            Tick::Off
        }
    }

    /// The line at the right of the group's row.
    pub fn value(&self) -> String {
        if let Some(reason) = self.dimmed {
            return reason.into();
        }
        if matches!(self.section, Section::Film | Section::Border) {
            return self.summary.clone();
        }
        let (all, ticked) = (self.rows.len(), self.rows.iter().filter(|r| r.ticked).count());
        match all {
            0 => "at default".into(),
            _ if ticked > 0 && ticked < all => format!("{ticked} of {all} changed"),
            _ => format!("{all} changed"),
        }
    }

    pub fn can_open(&self) -> bool {
        self.section != Section::Border && !self.rows.is_empty()
    }

    fn set_all(&mut self, on: bool) {
        if self.dimmed.is_none() {
            self.rows.iter_mut().for_each(|r| r.ticked = on);
            self.rest = on;
        }
    }
}

/// The open sheet: the settings as they were at New, and the ticks.
#[derive(Clone, Debug, PartialEq)]
pub struct PresetSheet {
    /// The name the field starts with.
    pub suggested: String,
    /// Why the name was refused.
    pub error: Option<String>,
    pub groups: Vec<Group>,
    film: String,
    paper: String,
    params: Value,
    border: BorderSettings,
}

/// What the sheet reads besides the edit's facts.
pub struct SheetInfo<'a> {
    /// The engine's catalog, for the group table.
    pub catalog: &'a Value,
    pub film_name: String,
    /// The paper or lab scanner; `None` for a film shown directly.
    pub shown_on: Option<String>,
    /// The groups saved last, `None` before the first preset.
    pub remembered: Option<&'a [String]>,
}

impl PresetSheet {
    pub fn new(suggested: String, facts: &InspectorFacts, info: SheetInfo) -> Self {
        let state = facts.state();
        let negative = facts.is_negative();
        let rows = changed_rows(facts, info.catalog);
        let groups = Section::ALL
            .into_iter()
            .map(|section| {
                let remembered = info.remembered.map_or(section.on_at_first(), |saved| saved.iter().any(|id| id == section.id()));
                let mut group = Group {
                    section,
                    rows: rows.iter().filter(|(s, _)| *s == section).map(|(_, row)| row.clone()).collect(),
                    rest: false,
                    open: false,
                    dimmed: None,
                    summary: String::new(),
                    remembered,
                };
                match section {
                    Section::Film => {
                        let row = |title: &str, value: &str| Row { title: title.into(), value: value.into(), entry: String::new(), ticked: false };
                        let paper = info.shown_on.as_deref().unwrap_or("not printed");
                        group.rows = vec![row("Film", &info.film_name), row("Paper", paper)];
                        group.summary = match &info.shown_on {
                            Some(paper) => format!("{} on {paper}", info.film_name),
                            None => format!("{}, not printed", info.film_name),
                        };
                    }
                    Section::Prep if negative => {
                        group.rows.clear();
                        group.dimmed = Some("not on a negative");
                    }
                    Section::Prep if group.rows.is_empty() => group.dimmed = Some("nothing set"),
                    Section::Border => {
                        if state.border.enabled {
                            group.summary = border_summary(&state.border);
                        } else {
                            group.dimmed = Some("no border");
                        }
                    }
                    _ => {}
                }
                group.set_all(remembered);
                group
            })
            .collect();
        Self {
            suggested,
            error: None,
            groups,
            film: state.film.clone(),
            paper: state.paper.clone(),
            params: state.params.clone(),
            border: state.border,
        }
    }

    fn group(&mut self, section: Section) -> &mut Group {
        self.groups.iter_mut().find(|g| g.section == section).expect("every section has a group")
    }

    /// A group's tick: all on from a dash or off, else off.
    pub fn toggle(&mut self, section: Section) {
        let group = self.group(section);
        let on = group.tick() != Tick::On;
        group.set_all(on);
    }

    pub fn toggle_row(&mut self, section: Section, row: usize) {
        if let Some(row) = self.group(section).rows.get_mut(row) {
            row.ticked = !row.ticked;
        }
    }

    pub fn toggle_rest(&mut self, section: Section) {
        let group = self.group(section);
        group.rest = !group.rest;
    }

    pub fn set_open(&mut self, section: Section, open: bool) {
        let group = self.group(section);
        group.open = open && group.can_open();
    }

    pub fn set_all(&mut self, on: bool) {
        self.groups.iter_mut().for_each(|g| g.set_all(on));
    }

    pub fn can_save(&self) -> bool {
        self.groups.iter().any(|g| g.tick() != Tick::Off)
    }

    /// The parts that show now, in Tab order.
    pub fn parts(&self) -> Vec<Part> {
        let mut parts = vec![Part::Name, Part::All, Part::NoneAll];
        for (g, group) in self.groups.iter().enumerate() {
            if group.can_open() {
                parts.push(Part::Disclosure(g));
            }
            if group.dimmed.is_none() {
                parts.push(Part::Group(g));
            }
            if group.open {
                parts.extend((0..group.rows.len()).map(|r| Part::Row(g, r)));
                if group.section.has_rest() {
                    parts.push(Part::Rest(g));
                }
            }
        }
        parts.push(Part::Cancel);
        if self.can_save() {
            parts.push(Part::Save);
        }
        parts
    }

    /// The part after (or before) `from`, wrapping.
    pub fn step(&self, from: Part, forward: bool) -> Part {
        let parts = self.parts();
        let n = parts.len();
        let i = parts.iter().position(|p| *p == from).unwrap_or(0);
        parts[if forward { (i + 1) % n } else { (i + n - 1) % n }]
    }

    /// Where `part`'s row is in the list, if it has one: the group rows and
    /// the open groups' own rows above it, and whether it's one of the latter.
    pub fn row_of(&self, part: Part) -> Option<(usize, usize, bool)> {
        let mut subs = 0;
        for (g, group) in self.groups.iter().enumerate() {
            if matches!(part, Part::Disclosure(at) | Part::Group(at) if at == g) {
                return Some((g, subs, false));
            }
            if group.open {
                let rows = group.rows.len();
                match part {
                    Part::Row(at, r) if at == g && r < rows => return Some((g + 1, subs + r, true)),
                    Part::Rest(at) if at == g && group.section.has_rest() => return Some((g + 1, subs + rows, true)),
                    _ => {}
                }
                subs += rows + usize::from(group.section.has_rest());
            }
        }
        None
    }

    /// The groups to start ticked next time: a partial one counts as on.
    pub fn remembered(&self) -> Vec<String> {
        self.groups
            .iter()
            .filter(|g| if g.dimmed.is_some() { g.remembered } else { g.tick() != Tick::Off })
            .map(|g| g.section.id().to_string())
            .collect()
    }

    /// The choice as the file and the helper take it.
    fn selection(&self) -> Value {
        let mut out = Map::new();
        for group in &self.groups {
            match group.section {
                Section::Film => {
                    out.insert("film".into(), group.rows[0].ticked.into());
                    out.insert("paper".into(), group.rows[1].ticked.into());
                }
                Section::Border => {}
                _ if group.tick() == Tick::Off => {}
                section => {
                    let entries = |ticked: bool| -> Vec<&str> {
                        group.rows.iter().filter(|r| r.ticked == ticked).map(|r| r.entry.as_str()).collect()
                    };
                    let pick = if group.rest { json!({"except": entries(false)}) } else { json!({"only": entries(true)}) };
                    out.insert(section.id().into(), pick);
                }
            }
        }
        Value::Object(out)
    }

    /// The helper's `preset_export` for the settings as they were at New.
    pub fn command(&self) -> Value {
        let mut command = json!({"command": "preset_export", "film": self.film, "paper": self.paper, "params": self.params,
            "selection": self.selection()});
        let border = self.groups.iter().any(|g| g.section == Section::Border && g.tick() == Tick::On);
        if border {
            command["border"] = serde_json::to_value(self.border).expect("BorderSettings serializes");
        }
        command
    }
}

fn under(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn strings(value: &Value) -> Vec<&str> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

/// Equal but for how an f32 is written: the catalog's widened values against a
/// file's decimals, as `Params::is_modified` allows.
fn close(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(a), Value::Number(b)) => {
            let (a, b) = (a.as_f64().unwrap_or(0.0), b.as_f64().unwrap_or(0.0));
            (a - b).abs() <= 1e-6 * b.abs().max(1.0)
        }
        (Value::Array(a), Value::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| close(a, b)),
        _ => json::same(a, b),
    }
}

/// Whether the value at `path` is a change: neither the default nor the
/// film's own or paper's own, which a whole preset writes out as a number.
fn changed(facts: &InspectorFacts, catalog: &Value, path: &str) -> bool {
    // Whatever weight it has, a vignette that renders is a change.
    if path == "vignette.amount" {
        return !facts.state().vignette().is_identity();
    }
    let now = facts.value(path);
    if close(now, facts.default_value(path)) {
        return false;
    }
    let stock = |paper: bool, id: &str| catalog["profiles"].as_array()?.iter().find(|p| p["paper"] == paper && p["id"] == id);
    let film = || stock(false, &facts.state().film);
    let own = match path {
        edits::FILM_DEVELOPMENT => film().and_then(|film| film.get("default_development_time")),
        edits::PRINT_DEVELOPMENT => stock(true, &facts.state().paper).and_then(|paper| paper.get("default_development_time")),
        _ => path
            .strip_prefix("film_render.")
            .and_then(|rest| rest.split_once('.'))
            .and_then(|(module, field)| film()?.get(module)?.get(field)),
    };
    !own.is_some_and(|own| close(now, own))
}

/// Whether the setting does nothing to this photograph, so that the engine
/// saves its default (`preset_selection::without_effect`).
fn without_effect(facts: &InspectorFacts, path: &str) -> bool {
    if under(path, "lab_scan") {
        !state::lab_scan_active(&facts.state().params) || facts.film_is_bw() && state::lab_tuning_color_only(path)
    } else {
        facts.state().vignette().is_identity() && ["vignette.midpoint", "vignette.roundness", "vignette.feather"].contains(&path)
    }
}

/// A value of a setting without a control, as the web writes it.
fn plain(value: &Value) -> String {
    match value {
        Value::Null => "Off".into(),
        Value::Bool(on) => if *on { "On" } else { "Off" }.into(),
        Value::Number(n) => {
            let text = format!("{:.4}", n.as_f64().unwrap_or(0.0));
            let text = text.trim_end_matches('0').trim_end_matches('.');
            if text == "-0" { "0".into() } else { text.into() }
        }
        // An illuminant's name, not the negative's backlight choice.
        Value::String(s) if matches!(s.as_str(), "D50" | "D55" | "D65") => s.clone(),
        Value::String(s) => state::option_title(s),
        // A null element is an infinite Langmuir knee.
        Value::Array(items) => items.iter().map(|v| if v.is_null() { "∞".into() } else { plain(v) }).collect::<Vec<_>>().join(" / "),
        Value::Object(_) => value.to_string(),
    }
}

/// The changed settings a preset can carry, with their group: as the edits
/// list has them, and white balance also where the photograph isn't a RAW;
/// then, from the catalog's groups, every one the list has no row for, so that
/// none is saved unseen. Settings chosen together (`preset_joined`) are one
/// row.
fn changed_rows(facts: &InspectorFacts, catalog: &Value) -> Vec<(Section, Row)> {
    let groups: Vec<(Section, Vec<&str>)> = catalog["preset_groups"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| {
            // The engine's "paper" is the sheet's "Film and paper".
            let id = json::string(&group["id"]);
            let section = if id == "paper" { Some(Section::Film) } else { Section::ALL.into_iter().find(|s| s.id() == id) };
            Some((section?, strings(&group["paths"])))
        })
        .collect();
    let joined = strings(&catalog["preset_joined"]);
    let frame = strings(&catalog["preset_not_from_negative"]);
    let negative = facts.is_negative();
    let mut rows: Vec<(Section, Row)> = vec![];
    let not_raw = if facts.is_raw { vec![] } else { edits::white_balance_edits(facts, '.') };
    for edit in not_raw.into_iter().chain(Tab::WITH_SCAN.into_iter().flat_map(|tab| edits::edits(tab, facts, '.'))) {
        let path = match edit.target {
            Target::Param(path) => path,
            Target::ScanFilm => "io.scan_film",
            Target::FilmFormat => state::FILM_FORMAT.path(),
            // Never saved: the photograph's brightness match and the preview.
            Target::MatchBrightness | Target::Exposure | Target::PreviewSpace | Target::Lens | Target::Border => continue,
        };
        // The list has the stock's own development time once it's written out.
        if [edits::FILM_DEVELOPMENT, edits::PRINT_DEVELOPMENT].contains(&path) && !changed(facts, catalog, path) {
            continue;
        }
        let joined = joined.iter().find(|j| under(path, j)).copied();
        let entry = joined.unwrap_or(path);
        let section = groups.iter().find(|(_, paths)| paths.iter().any(|leaf| under(entry, leaf) || under(leaf, entry)));
        let Some(&(section, _)) = section else { continue };
        // The film and paper rows are the sheet's own.
        if section == Section::Film || (negative && frame.iter().any(|f| under(entry, f))) || rows.iter().any(|(_, r)| r.entry == entry) {
            continue;
        }
        let (title, value) = match joined {
            Some(joined) => (edits::title(joined), joined_value(facts, joined)),
            None => (edit.title, edit.value),
        };
        rows.push((section, Row { title, value, entry: entry.into(), ticked: false }));
    }
    for &(section, ref paths) in &groups {
        // The film and paper rows are the sheet's own.
        if section == Section::Film {
            continue;
        }
        for &path in paths {
            let joined = joined.iter().find(|j| under(path, j)).copied();
            let entry = joined.unwrap_or(path);
            let listed = |rows: &[(Section, Row)], entry: &str| rows.iter().any(|(_, r)| under(entry, &r.entry));
            if listed(&rows, entry) || (negative && frame.iter().any(|f| under(entry, f))) || without_effect(facts, path) {
                continue;
            }
            let add = |rows: &mut Vec<(Section, Row)>, title, value, entry| rows.push((section, Row { title, value, entry, ticked: false }));
            if let Some(joined) = joined {
                if paths.iter().any(|p| under(p, joined) && changed(facts, catalog, p)) {
                    add(&mut rows, edits::title(joined), joined_value(facts, joined), entry.into());
                }
            } else if rows.iter().any(|(_, r)| under(&r.entry, path)) {
                // An array with rows for some of its elements: the others by element.
                for i in 0..facts.value(path).as_array().map_or(0, Vec::len) {
                    let element = format!("{path}.{i}");
                    if changed(facts, catalog, &element) && !listed(&rows, &element) {
                        add(&mut rows, format!("{} {}", edits::title(path), i + 1), plain(facts.value(&element)), element);
                    }
                }
            } else if changed(facts, catalog, path) {
                add(&mut rows, edits::title(path), plain(facts.value(path)), path.into());
            }
        }
    }
    rows
}

fn joined_value(facts: &InspectorFacts, path: &str) -> String {
    let text = |path: &str| edits::value_text(facts.value(path), '.');
    if path == "io.raw_white_balance" {
        let mode = json::string(facts.value("io.raw_white_balance.mode"));
        let title = state::option_title(mode);
        return if mode == "custom" {
            format!("{title}, {} K, {}", text("io.raw_white_balance.temperature"), text("io.raw_white_balance.tint"))
        } else {
            title
        };
    }
    // A B&W film has one channel, but three grain sublayers like any other.
    let lanes = if facts.film_is_bw() && !path.ends_with("particle_scale_sublayers") { 1 } else { 3 };
    (0..lanes).map(|i| text(&format!("{path}.{i}"))).collect::<Vec<_>>().join(" / ")
}

/// "Solid, white, 3%".
pub fn border_summary(border: &BorderSettings) -> String {
    let mut parts = vec![border::title(border.style).to_string()];
    if matches!(border.style, BorderStyle::Solid | BorderStyle::Keyline) {
        parts.push(match border.color {
            BorderColor::WHITE => "white".into(),
            BorderColor::BLACK => "black".into(),
            other => other.hex(),
        });
    }
    if let Some(width) = border.style_width().filter(|w| *w > 0.0) {
        parts.push(format!("{}%", edits::value_text(&json!(width * 100.0), '.')));
    }
    parts.join(", ")
}

/// What a preset saved from a choice says it holds, from its file's
/// `negs_includes`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Holds {
    pub film: bool,
    pub paper: bool,
    pub prep: bool,
    pub border: bool,
    /// One phrase for each group it includes, in the sheet's order.
    pub names: Vec<String>,
}

impl Holds {
    pub fn new(includes: &Value) -> Self {
        let flag = |key: &str| includes[key] == Value::Bool(true);
        let border = includes["border"].is_object();
        let mut holds = Holds { film: flag("film"), paper: flag("paper"), prep: includes["prep"].is_object(), border, names: vec![] };
        // "Grain · Amount" is the module's main setting: "Grain".
        let named = |path: &str| edits::title(path).trim_end_matches(" · Amount").to_string();
        for section in Section::ALL {
            match section {
                Section::Film => match (holds.film, holds.paper) {
                    (true, true) => holds.names.push(section.short().into()),
                    (true, false) => holds.names.push("film".into()),
                    (false, true) => holds.names.push("paper".into()),
                    (false, false) => {}
                },
                Section::Border if holds.border => holds.names.push(section.short().into()),
                Section::Border => {}
                _ => {
                    let pick = &includes[section.id()];
                    let only: Vec<String> = strings(&pick["only"]).into_iter().map(named).collect();
                    if !only.is_empty() {
                        holds.names.push(only.join(", "));
                    } else if pick["except"].is_array() {
                        let without: Vec<String> = strings(&pick["except"]).into_iter().map(named).collect();
                        holds.names.push(match without.is_empty() {
                            true => section.short().into(),
                            false => format!("{} without {}", section.short(), without.join(", ")),
                        });
                    }
                }
            }
        }
        holds
    }

    /// The names as one line: "Grain only", "Lab, Prep".
    pub fn summary(&self) -> String {
        let joined = self.names.join(", ");
        let mut chars = joined.chars();
        let text: String = chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect());
        if self.names.len() == 1 { format!("{text} only") } else { text }
    }

    pub fn tooltip(&self) -> String {
        format!("Saves {}", self.names.join("; "))
    }
}

/// The corner tag of a preset's tile: Prep and Border come with it. Not for
/// one that holds nothing else, which its lines already say.
pub fn tag(holds: &Holds) -> Option<String> {
    let tags: Vec<&str> = [(holds.prep, "Prep"), (holds.border, "Border")].into_iter().filter(|(on, _)| *on).map(|(_, tag)| tag).collect();
    (holds.names.len() > 1 && !tags.is_empty()).then(|| tags.join(" · "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inspector_view::fixture::Fixture;

    /// The parts of the engine's catalog the sheet reads.
    fn catalog() -> Value {
        json!({
            "preset_groups": [
                {"id": "paper", "paths": ["io.scan_film", "lab_scan.active", "lab_scan.scanner"]},
                {"id": "lab", "paths": ["camera.lens_blur_um", "camera.exposure_compensation_ev", "enlarger.print_exposure",
                    "film_render.grain.active", "film_render.grain.amount", "film_render.grain.rms_granularity"]},
                {"id": "scan", "paths": ["scanner.lens_blur", "scanner.unsharp_mask"]},
                {"id": "white_balance", "paths": ["camera.auto_exposure", "camera.auto_exposure_method",
                    "io.raw_white_balance.mode", "io.raw_white_balance.temperature", "io.raw_white_balance.tint"]},
                {"id": "prep", "paths": ["prep.highlights", "prep.shadows"]},
                {"id": "vignette", "paths": ["vignette.amount", "vignette.midpoint"]},
            ],
            "preset_joined": ["io.raw_white_balance", "film_render.grain.rms_granularity"],
            "preset_not_from_negative": ["enlarger.print_exposure", "io.raw_white_balance"],
        })
    }

    fn sheet(fixture: &Fixture, remembered: Option<&[String]>) -> PresetSheet {
        let info = SheetInfo { catalog: &catalog(), film_name: "Portra 400".into(), shown_on: Some("Endura".into()), remembered };
        PresetSheet::new("Portra 400".into(), &fixture.facts(), info)
    }

    fn group(sheet: &PresetSheet, section: Section) -> &Group {
        sheet.groups.iter().find(|g| g.section == section).unwrap()
    }

    fn edited() -> Fixture {
        let mut fixture = Fixture::new();
        fixture.is_raw = true;
        fixture.set("camera.lens_blur_um", json!(4.0));
        fixture.set("enlarger.print_exposure", json!(1.2));
        fixture.set("io.raw_white_balance", json!({"mode": "custom", "temperature": 5200.0, "tint": 1.02}));
        fixture.set("io.output_cctf_encoding", json!(false));
        fixture.set("prep.exposure_ev", json!(0.5));
        fixture
    }

    fn titles(group: &Group) -> Vec<&str> {
        group.rows.iter().map(|r| r.title.as_str()).collect()
    }

    #[test]
    fn the_first_sheet_ticks_all_but_prep_and_border_and_starts_closed() {
        let sheet = sheet(&edited(), None);
        for group in &sheet.groups {
            let off = matches!(group.section, Section::Prep | Section::Border);
            assert_eq!(group.tick(), if off { Tick::Off } else { Tick::On }, "{:?}", group.section);
            assert!(!group.open);
        }
        assert_eq!(group(&sheet, Section::Film).value(), "Portra 400 on Endura");
        assert_eq!(group(&sheet, Section::Lab).value(), "2 changed");
        assert_eq!(group(&sheet, Section::Vignette).value(), "at default");
        assert_eq!(group(&sheet, Section::Prep).value(), "nothing set");
        assert_eq!(group(&sheet, Section::Border).value(), "no border");
        // Prep's exposure, the output encoding and lens corrections aren't offered.
        assert!(group(&sheet, Section::Prep).rows.is_empty());
        assert_eq!(titles(group(&sheet, Section::Lab)), ["Lens blur (µm)", "Enlarger · Print exposure"]);
        assert!(!group(&sheet, Section::Scan).can_open());
        // White balance's mode, temperature and tint are one row.
        let wb = &group(&sheet, Section::WhiteBalance).rows;
        assert_eq!(wb.len(), 1);
        assert_eq!((wb[0].title.as_str(), wb[0].value.as_str()), ("White balance", "Custom, 5200 K, 1.02"));
        assert_eq!(
            sheet.command()["selection"],
            json!({"film": true, "paper": true, "lab": {"except": []}, "scan": {"except": []}, "white_balance": {"except": []},
                "vignette": {"except": []}})
        );
        assert!(sheet.command().get("border").is_none());
    }

    #[test]
    fn white_balance_is_listed_whether_or_not_the_photograph_is_a_raw() {
        let mut fixture = edited();
        fixture.is_raw = false;
        fixture.set("camera.auto_exposure_method", json!("median"));
        let mut sheet = sheet(&fixture, None);
        let wb = group(&sheet, Section::WhiteBalance);
        assert_eq!(titles(wb), ["White balance", "Metering"]);
        assert_eq!(wb.rows[0].value, "Custom, 5200 K, 1.02");
        sheet.toggle_row(Section::WhiteBalance, 0);
        assert_eq!(sheet.command()["selection"]["white_balance"], json!({"except": ["io.raw_white_balance"]}));
    }

    #[test]
    fn ticks_make_a_dash_and_a_dash_turns_everything_on() {
        let mut sheet = sheet(&edited(), None);
        sheet.toggle_row(Section::Lab, 0);
        assert_eq!(group(&sheet, Section::Lab).tick(), Tick::Mixed);
        assert_eq!(group(&sheet, Section::Lab).value(), "1 of 2 changed");
        assert_eq!(sheet.command()["selection"]["lab"], json!({"except": ["camera.lens_blur_um"]}));
        sheet.toggle_rest(Section::Lab);
        assert_eq!(sheet.command()["selection"]["lab"], json!({"only": ["enlarger.print_exposure"]}));
        sheet.toggle(Section::Lab);
        assert_eq!(group(&sheet, Section::Lab).tick(), Tick::On);
        sheet.toggle(Section::Lab);
        assert_eq!(group(&sheet, Section::Lab).tick(), Tick::Off);
        assert!(sheet.command()["selection"].get("lab").is_none());
        // Nothing changed: the tick is "everything else" alone.
        sheet.set_all(false);
        assert!(!sheet.can_save());
        sheet.toggle(Section::Vignette);
        assert!(sheet.can_save());
        assert_eq!(sheet.command()["selection"], json!({"film": false, "paper": false, "vignette": {"except": []}}));
        // A dimmed group can't be ticked.
        sheet.toggle(Section::Border);
        assert_eq!(group(&sheet, Section::Border).tick(), Tick::Off);
    }

    #[test]
    fn groups_are_remembered_with_single_ticks_starting_on() {
        let mut fixture = edited();
        fixture.set("prep.highlights", json!(-20.0));
        fixture.state.border.enabled = true;
        let mut first = sheet(&fixture, None);
        assert_eq!(group(&first, Section::Border).value(), "Solid, white, 3%");
        first.set_all(false);
        first.toggle(Section::Lab);
        first.toggle_row(Section::Lab, 0);
        first.toggle(Section::Prep);
        first.toggle(Section::Border);
        let remembered = first.remembered();
        assert_eq!(remembered, ["lab", "prep", "border"]);
        assert_eq!(first.command()["border"]["style"], "white");
        let next = sheet(&fixture, Some(&remembered));
        for group in &next.groups {
            let on = remembered.iter().any(|id| id == group.section.id());
            assert_eq!(group.tick(), if on { Tick::On } else { Tick::Off }, "{:?}", group.section);
        }
        // Dimmed on another photograph, Prep and Border keep their tick.
        let plain = sheet(&edited(), Some(&remembered));
        assert_eq!(plain.remembered(), ["lab", "prep", "border"]);
        assert!(plain.command().get("border").is_none() && plain.command()["selection"].get("prep").is_none());
    }

    #[test]
    fn a_negative_offers_nothing_of_its_frame() {
        let mut fixture = edited();
        fixture.set("workflow.route", json!(crate::negative::ROUTE));
        fixture.set("prep.highlights", json!(-20.0));
        fixture.state.border.enabled = true;
        let sheet = sheet(&fixture, None);
        assert_eq!(group(&sheet, Section::Prep).value(), "not on a negative");
        assert_eq!(titles(group(&sheet, Section::Lab)), ["Lens blur (µm)"]);
        assert!(group(&sheet, Section::WhiteBalance).rows.is_empty());
        assert_eq!(group(&sheet, Section::Border).tick(), Tick::Off);
        assert!(group(&sheet, Section::Border).dimmed.is_none());
    }

    #[test]
    fn settings_without_a_row_of_their_own_are_listed_after_the_others() {
        let mut fixture = edited();
        for (path, default, value) in [
            ("film_render.halation.boost_ev", json!(0.0), json!(0.7)),
            ("enlarger.diffusion_filter.filter_family", json!("black_pro_mist"), json!("cinebloom")),
            ("camera.diffusion_filter.core_size", json!(1.0), json!(1.5)),
            ("io.output_gamut_compress.knee", json!([0.95, 1.0, 1.6]), json!([0.5, 1.0, 1.6])),
            ("film_render.dir_couplers.gamma_samelayer_rgb", json!(null), json!([0.125, 0.25, 0.5])),
            ("film_render.halation.halation_strength", json!(null), json!([0.08, 0.02, 0.0])),
            ("lab_scan.contrast", json!(0.0), json!(1.0)),
            ("vignette.midpoint", json!(50.0), json!(10.0)),
        ] {
            json::set(&mut fixture.defaults, path, default);
            json::set(&mut fixture.state.params, path, value);
        }
        let catalog = json!({
            "preset_groups": [
                {"id": "lab", "paths": ["camera.diffusion_filter.core_size", "camera.lens_blur_um",
                    "enlarger.diffusion_filter.filter_family", "film_render.dir_couplers.gamma_samelayer_rgb",
                    "film_render.halation.boost_ev", "film_render.halation.halation_strength"]},
                {"id": "scan", "paths": ["io.output_gamut_compress.knee", "lab_scan.contrast"]},
                {"id": "vignette", "paths": ["vignette.amount", "vignette.midpoint"]},
            ],
            "preset_joined": [], "preset_not_from_negative": [],
            // The film's own, written out as a whole preset does: no change.
            "profiles": [{"id": "portra", "paper": false, "halation": {"halation_strength": [0.08, 0.02, 0.0]}}],
        });
        let info = SheetInfo { catalog: &catalog, film_name: "Portra 400".into(), shown_on: None, remembered: None };
        let sheet = PresetSheet::new("Portra 400".into(), &fixture.facts(), info);
        let rows = |section| group(&sheet, section).rows.iter().map(|r| (r.title.as_str(), r.value.as_str())).collect::<Vec<_>>();
        assert_eq!(
            rows(Section::Lab),
            [
                ("Lens blur (µm)", "4"),
                ("Lens Diffusion · Core size", "1.5"),
                ("Print Diffusion · Filter", "CineBloom"),
                ("DIR Couplers · Gamma samelayer rgb", "0.125 / 0.25 / 0.5"),
                ("Halation · Boost ev", "0.7"),
            ]
        );
        assert_eq!(rows(Section::Scan), [("Output gamut · Knee", "0.5 / 1 / 1.6")]);
        // The lab scanner is off and the vignette's amount 0.
        assert!(rows(Section::Vignette).is_empty());
    }

    #[test]
    fn a_preset_says_what_it_holds() {
        let holds = |includes: Value| Holds::new(&includes);
        let all = holds(json!({"film": true, "paper": true, "lab": {"except": []}, "prep": {"except": []}}));
        assert_eq!(all.tooltip(), "Saves film and paper; Lab; Prep");
        assert_eq!(tag(&all).as_deref(), Some("Prep"));
        let grain = holds(json!({"film": false, "paper": false, "lab": {"only": ["film_render.grain.amount"]}}));
        assert_eq!((grain.summary().as_str(), grain.tooltip().as_str()), ("Grain only", "Saves Grain"));
        assert_eq!(tag(&grain), None);
        let border = holds(json!({"border": {"enabled": true}}));
        assert_eq!((border.summary().as_str(), tag(&border)), ("Border only", None));
        let without = holds(json!({"film": true, "lab": {"except": ["film_render.grain.amount"]}, "border": {}}));
        assert_eq!(without.tooltip(), "Saves film; Lab without Grain; border");
        assert_eq!(tag(&without).as_deref(), Some("Border"));
    }

    #[test]
    fn tab_steps_through_what_shows_and_wraps() {
        let mut sheet = sheet(&edited(), None);
        let at = |section: Section| Section::ALL.iter().position(|s| *s == section).unwrap();
        let (lab, border) = (at(Section::Lab), at(Section::Border));
        let closed = sheet.parts();
        assert!(closed.contains(&Part::Disclosure(lab)) && !closed.contains(&Part::Row(lab, 0)));
        assert!(!closed.contains(&Part::Group(border)), "a dimmed group can't be ticked");
        assert_eq!((sheet.step(Part::Save, true), sheet.step(Part::Name, false)), (Part::Name, Part::Save));
        assert_eq!(sheet.row_of(Part::Group(lab)), Some((lab, 0, false)));
        assert_eq!(sheet.row_of(Part::Row(lab, 0)), None);
        sheet.set_open(Section::Lab, true);
        let rows = group(&sheet, Section::Lab).rows.len();
        assert_eq!(sheet.step(Part::Group(lab), true), Part::Row(lab, 0));
        assert_eq!(sheet.step(Part::Row(lab, rows - 1), true), Part::Rest(lab));
        assert_eq!(sheet.row_of(Part::Rest(lab)), Some((lab + 1, rows, true)));
        assert_eq!(sheet.row_of(Part::Disclosure(lab + 1)), Some((lab + 1, rows + 1, false)));
        assert_eq!(sheet.row_of(Part::Save), None);
        sheet.set_all(false);
        assert_eq!(sheet.parts().last(), Some(&Part::Cancel), "Save is out of reach with nothing ticked");
    }

}
