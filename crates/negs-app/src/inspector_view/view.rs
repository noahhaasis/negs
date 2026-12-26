//! What the inspector shows, from the facts and the inspector's own state:
//! each tab's edit count, every row's visibility, and for each row that
//! shows its words, value, range, state and hints (`AdjustmentInspector`).
//! A platform draws `InspectorView` as it is.

use std::borrow::Cow;

use crate::border::{self, BorderColor, BorderSettings, BorderStyle};
use crate::edits::{self, MoreAction, Tab};
use crate::json;
use crate::model::lens;
use crate::state::{self, ADJUSTMENT_GROUPS, Adjustment, Section};

use super::facts::InspectorFacts;
use super::output::{COLOR_SPACES, OutputFormat, QUALITY_RANGE, effective_space, percent};
use super::schema::{Kind, LAB_SCAN_SKIPS, More, NEGATIVE_SKIPS, Note, Row, RowId, When, rows, tone_channel};

/// Which module headers are open.
#[derive(Clone, Copy, Debug)]
pub enum Expanded<'a> {
    /// The open modules' titles, comma-separated
    /// (`Preferences::expanded_adjustments`).
    Titles(&'a str),
    /// Every module (tests).
    #[cfg_attr(not(test), allow(dead_code))]
    All,
}

impl Expanded<'_> {
    pub fn contains(&self, title: &str) -> bool {
        match self {
            Expanded::Titles(titles) => titles.split(',').any(|t| t == title),
            Expanded::All => true,
        }
    }
}

/// What the inspector keeps itself: the tab shown, the open modules and
/// the locale's decimal separator.
#[derive(Clone, Copy, Debug)]
pub struct InspectorUi<'a> {
    pub tab: Tab,
    pub expanded: Expanded<'a>,
    pub decimal: char,
}

/// A slider's place: the value, its default, the range and step, and both
/// as steps from the low end (a trackbar's positions).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderValue {
    pub value: f64,
    pub default: f64,
    pub low: f64,
    pub high: f64,
    pub step: f64,
    pub position: isize,
    pub default_position: isize,
}

/// One row as it shows now. Fields a row's kind doesn't use stay at their
/// defaults; rows that don't show have only `id`, `kind` and `visible`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct RowView {
    pub id: RowId,
    pub kind: Option<Kind>,
    pub visible: bool,
    /// Its controls take input.
    pub enabled: bool,
    /// Off its default: the changed mark (a section's or module's dot).
    pub changed: bool,
    /// A module or section the photograph skips: Print while scanning film
    /// directly, the camera and the negative's grain, halation and couplers
    /// on a negative. Struck through.
    pub skipped: bool,
    /// A module header: open (expanded, and not skipped by scanning).
    pub open: bool,
    /// A module whose switch is off.
    pub off: bool,
    /// A toggle's tick, a module's switch.
    pub checked: bool,
    /// A module's switch takes input.
    pub switch_enabled: bool,
    /// The row's words: a label, a button's title, a "N more" line.
    pub title: Cow<'static, str>,
    /// The value as text: a slider's box, a readout, the light frame's name.
    pub value: String,
    /// A note's or footer's text, the colour filter's hint.
    pub hint: String,
    /// The colour filter's warning on colour film.
    pub warning: String,
    /// The hint reads as a warning.
    pub warn: bool,
    /// A tooltip that follows the model (Match brightness's; a slider's
    /// reset: "Reset to 0"); fixed ones are `Kind::help`.
    pub help: Option<Cow<'static, str>>,
    /// A folded module's value, a colour well's colour name.
    pub summary: String,
    /// A module's state for screen readers: expanded, collapsed, skipped…
    pub status: &'static str,
    pub slider: Option<SliderValue>,
    /// A list's choice; None selects nothing.
    pub selected: Option<usize>,
    /// A development time's choices ("Profile default", then the times).
    pub options: Vec<String>,
    /// Each of the row's buttons takes input (border styles; flat field's
    /// Choose… and Off).
    pub buttons: Vec<bool>,
    /// A colour well's colour.
    pub color: Option<BorderColor>,
    /// Longest side: an error keeps the typed text for correction.
    pub keep_typed: bool,
}

/// The border's swatches: its colour, its line's, the style chosen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Swatches {
    pub color: BorderColor,
    pub line_color: BorderColor,
    pub style: usize,
}

/// The whole inspector.
#[derive(Clone, Debug, PartialEq)]
pub struct InspectorView {
    pub tab: Tab,
    /// Each tab's edits, Prep · Lab · Output (`TabRow`).
    pub counts: [usize; 3],
    /// The Scan tab's (0 without it).
    pub scan_count: usize,
    /// The pane header's "N edits": all of them, none without a photograph.
    pub total: usize,
    /// Every row of `schema::rows()`, by id.
    pub rows: Vec<RowView>,
    /// Over Output's Export: "6048 × 4024 · PNG 16-bit · sRGB".
    pub export_summary: String,
    pub can_export: bool,
    pub swatches: Swatches,
    /// A tone graph shows (its curves are computed only then).
    pub tone_graph: bool,
    /// The development times the film's and the paper's profiles were
    /// measured at (a development time list fills again when they change).
    pub dev_times: [Vec<f64>; 2],
}

impl InspectorView {
    pub fn row(&self, id: RowId) -> &RowView {
        &self.rows[id]
    }

    /// `tab`'s edits.
    pub fn count(&self, tab: Tab) -> usize {
        match tab {
            Tab::Prep => self.counts[0],
            Tab::Lab => self.counts[1],
            Tab::Output => self.counts[2],
            Tab::Scan => self.scan_count,
        }
    }
}

/// A tab's title with its count, for its word's screen-reader name.
pub fn count_words(count: usize) -> &'static str {
    crate::i18n::tr_static(match crate::i18n::current() {
        crate::i18n::Lang::En => {
            if count == 1 { "edit" } else { "edits" }
        }
        crate::i18n::Lang::Cs => match count {
            1 => "edit",
            2..=4 => "edits[few]",
            _ => "edits",
        },
    })
}

/// Builds one row whether or not it shows on the active Adjustments tab:
/// Dodge & Burn borrows Lab's Print exposure row.
pub fn build_row(facts: &InspectorFacts, ui: &InspectorUi, id: RowId) -> RowView {
    let schema = rows();
    let scanning = skips_print(facts);
    let group_off: Vec<bool> = schema
        .iter()
        .map(|row| {
            let off = matches!(row.kind, Kind::Group { enable: Some(path), .. } if path != state::ColorFilter::PATH && !switch_on(facts, path));
            let skip = matches!(row.kind, Kind::Group { title, .. } if module_skipped(facts, title));
            off || skip
        })
        .collect();
    row_view(facts, ui, id, &schema[id], false, &group_off, scanning)
}

/// Builds the view.
pub fn build(facts: &InspectorFacts, ui: &InspectorUi) -> InspectorView {
    let schema = rows();
    let counts = Tab::ALL.map(|t| edits::count(t, facts));
    let scan_count = edits::count(Tab::Scan, facts);
    let total = if facts.has_source { counts.iter().sum::<usize>() + scan_count } else { 0 };
    // Without the Scan tab, its rows are the Lab's.
    let tab = ui.tab.shows_on(facts.scan_tab);
    let scanning = skips_print(facts);
    // Scanning the film skips the print's modules: struck, their bodies hidden.
    let expanded: Vec<bool> = schema.iter().map(|r| matches!(r.kind, Kind::Group { .. }) && ui.expanded.contains(r.kind.group_title()) && !(r.print && scanning)).collect();
    // A group's rows show only below its header, on screen and open.
    let mut want = vec![false; schema.len()];
    for (i, row) in schema.iter().enumerate() {
        let shown = row.tab.shows_on(facts.scan_tab) == tab && visible(row, facts, &|g| want[g] && expanded[g]);
        want[i] = shown;
    }
    // A group's controls are off while its effect is.
    let mut group_off = vec![false; schema.len()];
    for (i, row) in schema.iter().enumerate() {
        if let Kind::Group { enable: Some(path), .. } = row.kind {
            // The glass can be changed with the filter off (`disablesContent: false`).
            group_off[i] = path != state::ColorFilter::PATH && !switch_on(facts, path);
        }
        if let Kind::Group { title, .. } = row.kind {
            group_off[i] |= module_skipped(facts, title);
        }
    }
    let rows: Vec<RowView> = schema
        .iter()
        .enumerate()
        .map(|(i, row)| if want[i] { row_view(facts, ui, i, row, expanded[i], &group_off, scanning) } else { RowView { id: i, kind: Some(row.kind), ..Default::default() } })
        .collect();
    let tone_graph = rows.iter().any(|r| r.visible && r.kind == Some(Kind::ToneGraph));
    let b = facts.state().border;
    InspectorView {
        tab,
        counts,
        scan_count,
        total,
        rows,
        export_summary: export_summary(facts),
        can_export: facts.can_export && !facts.cropping,
        swatches: Swatches { color: b.color, line_color: b.line_color, style: border::STYLES.iter().position(|s| *s == b.style).unwrap_or(0) },
        tone_graph,
        dev_times: [facts.stock_times(false), facts.stock_times(true)],
    }
}

/// A "N more" line's words and what a click does; None hides it.
pub fn more_line(facts: &InspectorFacts, more: More) -> Option<(String, MoreAction)> {
    match more {
        More::Module(index) => edits::module_more(facts, index),
        More::Section(section) => edits::section_more(facts, section),
        More::All => facts.prefs.lab_all_controls.then(|| (crate::i18n::tr("Showing all controls. Show fewer").into_owned(), MoreAction::ShowFewer)),
        More::Backlight => (facts.is_negative() && !facts.negative.as_ref().is_some_and(|n| n.backlight_shown)).then(|| (crate::i18n::tr("Backlight…").into_owned(), MoreAction::ShowFewer)),
    }
}

/// The preview's colour space or curve is off its default, so the Lab shows them.
fn output_changed(facts: &InspectorFacts) -> bool {
    facts.preview_space() != COLOR_SPACES[0] || facts.is_modified("io.output_cctf_encoding")
}

/// The print isn't made: the film is scanned directly, or (with the Scan
/// tab, which strikes the Print rather than hiding it) by a lab scanner.
pub fn skips_print(facts: &InspectorFacts) -> bool {
    json::boolean(facts.value("io.scan_film")) || (facts.scan_tab && state::lab_scan_active(&facts.state().params))
}

/// Whether a row shows. `group_shown` says whether a row's group header is
/// on screen and open.
pub fn visible(row: &Row, facts: &InspectorFacts, group_shown: &dyn Fn(usize) -> bool) -> bool {
    let lab_scan = state::lab_scan_active(&facts.state().params);
    let scanning = !lab_scan && json::boolean(facts.value("io.scan_film"));
    // Without the Scan tab a lab scan hides the Print; with it, it's struck.
    let hides_print = lab_scan && !facts.scan_tab;
    let border = facts.state().border;
    let negative = facts.is_negative();
    if row.scene && negative {
        return false;
    }
    if row.print && hides_print {
        return false;
    }
    let shown = match row.when {
        When::Always => true,
        When::LabScan => lab_scan,
        When::NotLabScan => !lab_scan,
        When::PrintSection => !hides_print,
        When::ScanTabScanning => facts.scan_tab && (lab_scan || scanning),
        When::ScanTabPrinting => facts.scan_tab && !lab_scan && !scanning,
        When::ScanTabRaw => facts.scan_tab && scanning,
        When::FilmTimes => facts.stock_times(false).len() > 1,
        When::PaperTimes => !lab_scan && !scanning && facts.stock_times(true).len() > 1,
        When::Raw => facts.is_raw,
        When::Lens => facts.is_raw && (facts.lens_supported || facts.lens.file.is_some()),
        When::LensCorrection => facts.is_raw && facts.has_lens(),
        When::LensFocal => facts.is_raw && facts.asks_lens_focal(),
        When::LensAperture => facts.is_raw && facts.asks_lens_aperture(),
        When::LensAmounts => facts.is_raw && (facts.picked_lens().is_some() || facts.lens_supported && (facts.lens.distortion || facts.lens.vignetting)),
        When::NotRaw => !facts.is_raw,
        When::AssumeInput => !facts.is_raw && json::string(facts.value("io.input_interpretation.mode")) == "assume",
        When::ManualInput => !facts.is_raw && json::string(facts.value("io.input_interpretation.mode")) == "manual",
        When::CustomWhiteBalance => facts.is_raw && json::string(facts.value("io.raw_white_balance.mode")) == "custom",
        When::Scanning => scanning && !facts.scan_tab,
        When::ColorFilm => !facts.film_is_bw(),
        When::ColorFilter => facts.shows_color_filter(),
        When::Negative => negative,
        When::Backlight => negative && facts.negative.as_ref().is_some_and(|n| n.backlight_shown),
        When::OwnFiltration => negative && facts.state().roll.as_ref().is_some_and(|r| !r.filtered(facts.state())),
        When::Ratio35 => facts.photo_pixels().is_some_and(|(w, h)| !border::fits(BorderStyle::Film35, w, h)),
        When::LongestSide => facts.size_mode() == state::SizeMode::LongestSide,
        When::Note => matches!(row.kind, Kind::Note(note) if !note_text(facts, note).is_empty()),
        When::Meter => facts.shows_meter(),
        When::MeterAuto => facts.shows_meter() && json::boolean(facts.value("camera.auto_exposure")),
        When::CustomFormat => facts.film_format_custom(),
        When::Shows(section, path) => (!hides_print || section != Section::Print) && (edits::shows_section(facts, section) || facts.is_modified(path)),
        // With the Scan tab, Scan film directly is the paper list's Raw.
        When::ScanToggle => !facts.scan_tab && !lab_scan && (scanning || edits::shows_section(facts, Section::Print)),
        When::OutputGroup => output_changed(facts) || edits::shows_section(facts, Section::Scan),
        When::More(more) => (!hides_print || !matches!(more, More::Section(Section::Print))) && more_line(facts, more).is_some(),
        When::Group(index) => (!hides_print || ADJUSTMENT_GROUPS[index].section != Section::Print) && edits::group_shows(facts, index),
        When::Mat => matches!(border.style, BorderStyle::Solid | BorderStyle::Keyline),
        When::Keyline => border.style == BorderStyle::Keyline,
        When::FilmStyle => border.style == BorderStyle::Film,
    };
    // The Lab shows each module's basics, those revealed, and anything
    // changed from its default.
    let basic = row.basic.is_none_or(|(index, place)| edits::control_shows(facts, index, place));
    shown && basic && row.group.is_none_or(|g| group_shown(g))
}

/// A Film module a negative skips: it has its grain, halation and couplers already.
fn negative_skips(facts: &InspectorFacts, title: &str) -> bool {
    NEGATIVE_SKIPS.contains(&title) && facts.is_negative()
}

/// A Film module a lab scanner skips: it reads density above the film base.
fn lab_scan_skips(facts: &InspectorFacts, title: &str) -> bool {
    LAB_SCAN_SKIPS.contains(&title) && state::lab_scan_active(&facts.state().params)
}

/// A Film module the photograph skips, on a negative or by the lab scanner.
fn module_skipped(facts: &InspectorFacts, title: &str) -> bool {
    negative_skips(facts, title) || lab_scan_skips(facts, title)
}

/// A module's switch: on for a bool path, and for Color Filter while a
/// glass is in front of the lens.
pub fn switch_on(facts: &InspectorFacts, path: &str) -> bool {
    if path == state::ColorFilter::PATH { facts.color_filter() != state::ColorFilter::NONE } else { json::boolean(facts.value(path)) }
}

/// Under Color Filter's discs: what the glass does and costs this film, and
/// on colour film the warning (`ColorFilterPicker`).
fn color_filter_hints(facts: &InspectorFacts, decimal: char) -> (String, String) {
    let chosen = facts.chosen_color_filter();
    let film = facts.stocks().iter().find(|s| !s.paper && s.id == facts.state().film).map_or("this film", |s| s.name.as_str());
    // Auto exposure meters through the glass, and so does matching the camera's brightness.
    let metered = json::boolean(facts.value("camera.auto_exposure")) || facts.matches_brightness();
    let stops = chosen.and_then(|f| facts.color_filters.stops(&f.key));
    let hint = state::ColorFilter::hint(chosen, stops, film, metered, decimal);
    let warning = if chosen.is_some() && !facts.film_is_bw() {
        crate::i18n::tr("Taking filters are made for black-and-white film. On colour film this one tints the whole photograph.").into_owned()
    } else {
        String::new()
    };
    (hint, warning)
}

/// What an export makes, over the Export button: "6048 × 4024 · PNG 16-bit
/// · sRGB", from the last save's choices (`ExportFoot.summary`).
pub fn export_summary(facts: &InspectorFacts) -> String {
    let prefs = &facts.prefs;
    let format = OutputFormat::from_key(prefs.output_format);
    let depth = |d: u32| if d == 16 { 16 } else { 8 };
    let (kind, bits) = match format {
        OutputFormat::Jpeg => (format!("JPEG {}", prefs.jpeg_quality.clamp(QUALITY_RANGE.0, QUALITY_RANGE.1)), 8),
        OutputFormat::Png => {
            let b = depth(prefs.png_bit_depth);
            (crate::i18n::trf("PNG {bits}-bit", &[("bits", &b.to_string())]), b)
        }
        OutputFormat::Tiff => {
            let b = depth(prefs.tiff_bit_depth);
            (crate::i18n::trf("TIFF {bits}-bit", &[("bits", &b.to_string())]), b)
        }
    };
    let chosen = COLOR_SPACES.iter().position(|s| *s == prefs.color_space).unwrap_or(0);
    let space = COLOR_SPACES[effective_space(chosen, bits)];
    let size = facts.photo_pixels().map(|(w, h)| format!("{w} × {h}"));
    size.into_iter().chain([kind, space.to_string()]).collect::<Vec<_>>().join(" · ")
}

/// A note's text; empty hides it.
pub fn note_text(facts: &InspectorFacts, note: Note) -> String {
    let state = facts.state();
    let negative = facts.negative.as_ref().filter(|_| facts.is_negative());
    match note {
        Note::Size => size_note(facts),
        Note::Brightness => facts.brightness.note().unwrap_or_default(),
        Note::Repairs if facts.is_raw && facts.lens_supported => crate::repair::unfitting_words(state, facts.lens_corrected()),
        Note::Repairs => String::new(),
        _ if negative.is_none() => String::new(),
        Note::NegativeBase => negative.map(|n| n.sentence.clone()).unwrap_or_default(),
        Note::NegativeWarning => negative.and_then(|n| n.warning).map(crate::i18n::tr_static).unwrap_or_default().into(),
        Note::NegativeGuess => match negative.and_then(|n| n.base.as_ref()) {
            Some(base) if base.guessed() && state.roll.is_some() => {
                crate::i18n::tr("Pick from the rebate if the scan shows clear film; otherwise Use for whole roll on a frame that has it.").into_owned()
            }
            Some(base) if base.guessed() => {
                crate::i18n::tr("Pick from the rebate if the scan shows clear film; otherwise this guess can tint the print.").into_owned()
            }
            _ => String::new(),
        },
        Note::FlatField => negative.and_then(|n| n.flat_field.hint()).unwrap_or_default(),
        Note::Roll if state.roll.is_some() => {
            crate::i18n::tr("A frame of a roll: the film, paper or lab scanner, backlight, base and filtration are the roll\u{2019}s; the print exposure is this frame\u{2019}s own.").into_owned()
        }
        Note::OwnFiltration => match &state.roll {
            Some(roll) if !roll.filtered(state) => roll.own_filtration(state).into(),
            _ => String::new(),
        },
        Note::Roll => String::new(),
        Note::CastRemoval => {
            let fit = facts.value("film_render.convert.cast_fit");
            if fit.is_null() {
                crate::i18n::tr("Find the base again to measure colour crossover.").into_owned()
            } else {
                let conf = json::number(&fit["confidence"]);
                if conf <= 1e-4 {
                    crate::i18n::tr("No reliable neutral tones found for crossover correction.").into_owned()
                } else {
                    let pct = format!("{:.0}", (conf * 100.0).clamp(0.0, 100.0));
                    crate::i18n::trf("Crossover measured ({pct}% confidence).", &[("pct", &pct)])
                }
            }
        }
        Note::NegativeDaylight => {
            if facts.is_raw && json::string(facts.value("io.raw_white_balance.mode")) != "daylight" {
                crate::i18n::tr("Set White balance to Daylight for a negative on a daylight backlight; As shot can tint it.").into_owned()
            } else {
                String::new()
            }
        }
    }
}

/// What the file's missing aperture or focal length can be said to be.
pub fn lens_values(facts: &InspectorFacts, focal: bool) -> Vec<f64> {
    match facts.lens.details.as_deref() {
        Some(d) if focal => d.focals.clone(),
        Some(d) => crate::lens_list::apertures(d.widest),
        None => vec![],
    }
}

fn lens_value_words(value: f64, focal: bool, decimal: char) -> String {
    let number = crate::lens_list::number(value).replace('.', &decimal.to_string());
    if focal { format!("{number} mm") } else { format!("f/{number}") }
}

/// Under Prep › Lens: that nothing is known of the lens, or whether the one
/// picked is remembered, and the words that change that ("" without).
fn lens_note(facts: &InspectorFacts) -> (String, String) {
    let Some(file) = facts.lens.file else { return Default::default() };
    let name = file.named.as_deref();
    match (facts.picked_lens(), name) {
        (None, _) if facts.lens_supported => Default::default(),
        // Until a render has looked for the file's own, nothing is said.
        (None, _) if !facts.image_shown => Default::default(),
        (None, Some(name)) => (format!("No measurements for \u{201c}{name}\u{201d}. A similar lens can stand in."), String::new()),
        (None, None) => ("The file names no lens.".into(), String::new()),
        (Some(_), Some(name)) if facts.lens.only_here => ("Only this photograph.".into(), format!("Use for \u{201c}{name}\u{201d}")),
        (Some(_), Some(name)) => (format!("New photographs with \u{201c}{name}\u{201d} start with this."), "Only this one".into()),
        (Some(_), None) => {
            let needs = match (facts.lens_amount(lens::DISTORTION), facts.lens_amount(lens::VIGNETTING)) {
                (Err("\u{2013}"), _) => "The file has no focal length. This zoom needs it. ",
                (_, Err("\u{2013}")) => "The file has no aperture. Vignetting needs it. ",
                _ => "",
            };
            (format!("{needs}This stays with the photograph: the file names no lens to remember it by."), String::new())
        }
    }
}

/// Why the Image Size can't be used, or that the preview has fewer pixels
/// than the export; empty otherwise.
fn size_note(facts: &InspectorFacts) -> String {
    if let Some(error) = facts.size_error {
        return crate::i18n::tr_str(&error.to_string()).into_owned();
    }
    if let Some(Err(error)) = facts.resolved_size() {
        return crate::i18n::tr_str(&error.to_string()).into_owned();
    }
    if facts.preview_scale < 1.0 && facts.image_shown {
        let pct = percent(facts.preview_scale);
        return crate::i18n::trf(
            "The preview shows {pct} of these pixels. Exports develop all of them; inspect grain in an exported file.",
            &[("pct", &pct)],
        );
    }
    String::new()
}

/// A number in a slider's step, with the locale's separator.
pub fn format(value: f64, step: f64, decimal: char) -> String {
    let text = state::format_value(value, step);
    if decimal != '.' { text.replace('.', &decimal.to_string()) } else { text }
}

/// A folded module's value: its first slider's, without trailing zeros, or
/// its first choice's title (`summary(_ group:)`).
fn group_summary(facts: &InspectorFacts, index: usize, decimal: char) -> Option<String> {
    ADJUSTMENT_GROUPS[index].controls.iter().find_map(|control| match *control {
        Adjustment::Slider { path, step, .. } => {
            let text = format(json::number(facts.value(path)), step, decimal);
            let text = if text.contains(decimal) { text.trim_end_matches('0').trim_end_matches(decimal).to_string() } else { text };
            Some(if text == "-0" { "0".into() } else { text })
        }
        Adjustment::Choice { path, .. } => Some(state::option_title(&json::string(facts.value(path))).to_string()),
        _ => None,
    })
}

/// A slider row's value, default, range and step, as now: the Exposure's
/// range follows the match.
/// Effective scanner default for nullable `lab_scan.*` sliders (`hypertone`,
/// `tuning.*`), kept in lockstep with `spektrafilm_core::lab_scan::look::ScannerLook::base`
/// so the slider thumb tracks the chosen scanner's own preset.
fn lab_slider_default(facts: &InspectorFacts, path: &str) -> Option<f64> {
    let scanner = state::lab_scanner_id(&facts.state().params);
    let film = facts.stocks().iter().find(|s| !s.paper && s.id == facts.state().film);
    let positive = film.is_some_and(|s| s.positive);
    let bw = facts.film_is_bw();
    match path {
        "lab_scan.hypertone" => Some(state::lab_default_hypertone(scanner, positive, bw)),
        "lab_scan.tuning.gamma" => Some(if bw {
            if positive { 1.0 } else { match scanner { "frontier" => 1.44, "noritsu" => 1.20, _ => 1.30 } }
        } else if positive {
            match scanner { "frontier" => 1.06, "noritsu" => 0.98, _ => 1.0 }
        } else {
            match scanner { "frontier" => 1.40, "noritsu" => 1.24, _ => 1.32 }
        }),
        "lab_scan.tuning.shoulder" => Some(if bw {
            match scanner { "frontier" => 1.6, "noritsu" => 2.5, _ => 2.2 }
        } else if positive {
            match scanner { "frontier" => 2.2, "noritsu" => 2.8, _ => 3.0 }
        } else {
            match scanner { "frontier" => 1.45, "noritsu" => 2.6, _ => 2.2 }
        }),
        "lab_scan.tuning.toe" => Some(if bw {
            match scanner { "frontier" => 3.0, "noritsu" => 1.5, _ => 2.2 }
        } else if positive {
            match scanner { "frontier" => 2.8, "noritsu" => 2.2, _ => 3.0 }
        } else {
            match scanner { "frontier" => 3.4, "noritsu" => 1.45, _ => 2.2 }
        }),
        "lab_scan.tuning.saturation" => Some(if bw || positive {
            1.0
        } else {
            match scanner { "frontier" => 1.0, "noritsu" => 1.10, _ => 1.0 }
        }),
        "lab_scan.tuning.sat_damping" => Some(if bw {
            0.0
        } else if positive {
            match scanner { "frontier" => 0.25, _ => 0.0 }
        } else {
            match scanner { "frontier" => 0.45, "noritsu" => 0.35, _ => 0.0 }
        }),
        "lab_scan.tuning.skin_protect" => Some(if bw {
            0.0
        } else if positive {
            match scanner { "frontier" => 0.40, _ => 0.0 }
        } else {
            match scanner { "frontier" => 0.55, "noritsu" => 0.65, _ => 0.0 }
        }),
        "lab_scan.tuning.blue_protect" => Some(if bw {
            0.0
        } else if positive {
            match scanner { "frontier" => 0.30, _ => 0.0 }
        } else {
            match scanner { "frontier" => 0.45, "noritsu" => 0.35, _ => 0.0 }
        }),
        "lab_scan.tuning.shadow_desat" => Some(if bw {
            0.0
        } else if positive {
            match scanner { "frontier" => 0.10, _ => 0.0 }
        } else {
            match scanner { "frontier" => 0.0, "noritsu" => 0.15, _ => 0.0 }
        }),
        "lab_scan.tuning.highlight_desat" => Some(if bw {
            0.0
        } else if positive {
            match scanner { "frontier" => 0.08, _ => 0.0 }
        } else {
            match scanner { "frontier" => 0.0, "noritsu" => 0.10, _ => 0.0 }
        }),
        "lab_scan.tuning.white" => Some(if bw {
            match scanner { "frontier" => 0.97, "noritsu" => 0.99, _ => 0.985 }
        } else if positive {
            match scanner { "frontier" => 0.985, _ => 0.995 }
        } else {
            match scanner { "frontier" => 0.988, "noritsu" => 0.99, _ => 0.98 }
        }),
        "lab_scan.tuning.black" => Some(if bw {
            match scanner { "frontier" => 0.0010, "noritsu" => 0.0045, _ => 0.0020 }
        } else if positive {
            match scanner { "frontier" => 0.0015, "noritsu" => 0.002, _ => 0.001 }
        } else {
            match scanner { "frontier" => 0.0030, "noritsu" => 0.0045, _ => 0.0020 }
        }),
        _ => None,
    }
}

pub fn slider_value(facts: &InspectorFacts, kind: &Kind) -> Option<(f64, f64, f64, f64, f64)> {
    match *kind {
        Kind::ExposureOffset => {
            let (low, high) = facts.exposure_offset_range();
            Some((facts.exposure_offset(), 0.0, low, high, state::PREP_EXPOSURE_STEP))
        }
        Kind::Slider(Adjustment::Slider { path, low, high, step, .. }) => {
            if let Some(base_default) = lab_slider_default(facts, path) {
                let raw = facts.value(path);
                let val = if raw.is_null() { base_default } else { json::number(raw) };
                Some((val, base_default, low, high, step))
            } else {
                Some((json::number(facts.value(path)), json::number(facts.default_value(path)), low, high, step))
            }
        }
        Kind::BorderSlider(_, field) => {
            let (low, high, step) = field.range();
            Some((field.get(&facts.state().border) * 100.0, field.get(&BorderSettings::default()) * 100.0, low, high, step))
        }
        _ => None,
    }
}

/// The section a section head titles, for its count and strike.
fn section_of(title: &str) -> Option<Section> {
    [Section::Camera, Section::Film, Section::Print, Section::Scan].into_iter().find(|&s| edits::section_title(s) == title)
}

fn row_view(facts: &InspectorFacts, ui: &InspectorUi, id: RowId, row: &Row, open: bool, group_off: &[bool], scanning: bool) -> RowView {
    let catalog = facts.has_catalog();
    let decimal = ui.decimal;
    let border = facts.state().border;
    let vignette_off = facts.state().vignette().is_identity();
    let on = catalog && !(row.print && scanning) && !(row.border && !border.enabled) && !(row.vignette && vignette_off) && !row.group.is_some_and(|g| group_off[g]);
    let mut v = RowView { id, kind: Some(row.kind), visible: true, enabled: on, title: Cow::Borrowed(row.kind.label()), ..Default::default() };
    match row.kind {
        Kind::Section(title) => {
            if title == "Lab Scanner" {
                v.changed = edits::lab_scan_count(facts) > 0;
            } else if title == "Vignette" {
                v.changed = edits::vignette_count(facts) > 0;
            } else if let Some(s) = section_of(title) {
                v.changed = edits::section_count(s, facts) > 0;
                v.skipped = (s == Section::Print && scanning) || (s == Section::Camera && facts.is_negative());
            }
        }
        Kind::Footer(text) => {
            v.hint = if text.is_empty() { String::new() } else { crate::i18n::tr_static(text).to_string() };
            if text.is_empty() {
                if let Some((w, h)) = facts.photo_pixels() {
                    let ratio = state::ratio_name(w as f64, h as f64);
                    v.hint = crate::i18n::trf(
                        "35mm needs a 3:2 or 3:4 photograph. This one is {ratio}; crop it to 3:2 or 4:3 to use it.",
                        &[("ratio", &ratio)],
                    );
                }
                v.warn = true;
            }
        }
        Kind::More(more) => {
            if let Some((text, _)) = more_line(facts, more) {
                v.title = Cow::Owned(text);
            }
            v.enabled = catalog;
        }
        Kind::Group { title, enable: switch } => {
            let index = match row.when {
                When::Group(index) => Some(index),
                _ => None,
            };
            v.changed = match (index, title) {
                (Some(index), _) => edits::group_count(index, facts) > 0,
                (None, "Output") => output_changed(facts),
                (None, "Input Colour") => edits::INPUT_PATHS.iter().any(|p| facts.is_modified(p)),
                (None, "Color Filter") => facts.is_modified(state::ColorFilter::PATH),
                (None, "Tone & Tuning") => {
                    facts.is_modified("lab_scan.highlights")
                        || facts.is_modified("lab_scan.shadows")
                        || state::lab_tuning_modified(&facts.state().params)
                }
                _ => false,
            };
            v.off = switch.is_some_and(|path| !switch_on(facts, path));
            v.skipped = (row.print && scanning) || module_skipped(facts, title);
            v.summary = match title {
                "Color Filter" => facts.chosen_color_filter().map_or_else(|| crate::i18n::tr("Off").into_owned(), |f| crate::i18n::tr_str(&f.name).into_owned()),
                "Color Management" => crate::i18n::tr_str(&state::option_title(&json::string(facts.value(state::UPSAMPLING)))).into_owned(),
                _ => index.and_then(|index| group_summary(facts, index, decimal)).unwrap_or_default(),
            };
            v.open = open;
            v.status = crate::i18n::tr_static(if v.skipped && negative_skips(facts, title) {
                "skipped on a negative"
            } else if v.skipped && lab_scan_skips(facts, title) {
                "skipped by the lab scanner"
            } else if v.skipped {
                "skipped while scanning film"
            } else if open {
                "expanded"
            } else {
                "collapsed"
            });
            v.enabled = catalog;
            if let Some(path) = switch {
                v.checked = switch_on(facts, path);
                v.switch_enabled = catalog && !v.skipped;
            }
        }
        Kind::Slider(_) | Kind::BorderSlider(..) | Kind::ExposureOffset => {
            if let Some((value, default, low, high, step)) = slider_value(facts, &row.kind) {
                if let Kind::Slider(Adjustment::Slider { title, path, .. }) = row.kind {
                    if let Some(bw) = state::bw_title(path) {
                        v.title = Cow::Borrowed(crate::i18n::tr_static(if facts.film_is_bw() { bw } else { title }));
                    }
                    if path == "film_render.convert.cast_removal" {
                        let fit = facts.value("film_render.convert.cast_fit");
                        let conf = if fit.is_null() { 0.0 } else { json::number(&fit["confidence"]) };
                        if conf <= 1e-4 {
                            v.enabled = false;
                        }
                    }
                    if matches!(
                        path,
                        "lab_scan.tuning.sat_damping"
                            | "lab_scan.tuning.skin_protect"
                            | "lab_scan.tuning.blue_protect"
                    ) {
                        let sat_raw = facts.value("lab_scan.tuning.saturation");
                        let eff_sat = if sat_raw.is_null() {
                            lab_slider_default(facts, "lab_scan.tuning.saturation").unwrap_or(1.0)
                        } else {
                            json::number(sat_raw)
                        };
                        if eff_sat <= 1.0 + 1e-6 {
                            v.enabled = false;
                        }
                    }
                }
                let amount = match row.kind {
                    Kind::Slider(Adjustment::Slider { path, .. }) if row.when == When::LensAmounts => Some(facts.lens_amount(path)),
                    _ => None,
                };
                let position = ((value - low) / step).round() as isize;
                let default_position = ((default - low) / step).round() as isize;
                v.slider = Some(SliderValue { value, default, low, high, step, position, default_position });
                v.value = format(value, step, decimal);
                v.changed = match row.kind {
                    Kind::Slider(Adjustment::Slider { path, .. }) => facts.is_modified(path),
                    Kind::ExposureOffset => facts.exposure_offset_modified(),
                    _ => (value - default).abs() > 1e-7,
                };
                let val_str = format(default, step, decimal);
                v.help = Some(Cow::Owned(crate::i18n::trf("Reset to {value}", &[("value", &val_str)])));
                if let Some(amount) = amount {
                    v.enabled &= amount.is_ok() && facts.lens_corrected();
                    if let Err(why) = amount {
                        v.value = why.into();
                    }
                }
            }
        }
        Kind::Toggle(_, path) => {
            v.checked = json::boolean(facts.value(path));
            v.changed = facts.is_modified(path);
            if path == state::LENS_CORRECTION && let Some(lens) = facts.database_lens {
                v.help = Some(Cow::Owned(format!(
                    "Corrects distortion, vignetting and colour fringing with the Lensfun database\u{2019}s measurements of the {lens}."
                )));
            }
        }
        Kind::MatchBrightness => {
            let raw = facts.is_raw;
            v.title = Cow::Borrowed(crate::i18n::tr_static(if raw { "Match camera brightness" } else { "Match original brightness" }));
            v.help = Some(Cow::Borrowed(crate::i18n::tr_static(if raw {
                "Develops the RAW about as bright as the camera’s own preview, and keeps it there when you change film, paper or a preset. Exposure adds to it."
            } else {
                "Develops the photograph about as bright as the file itself, and keeps it there when you change film, paper or a preset. Exposure adds to it."
            })));
            v.checked = facts.matches_brightness();
        }
        Kind::FilmFormat => {
            v.changed = facts.is_modified(state::FILM_FORMAT.path());
            v.selected = Some(if facts.film_format_custom() {
                state::FILM_FORMATS.len()
            } else {
                state::film_format(json::number(facts.value(state::FILM_FORMAT.path()))).unwrap_or(state::FILM_FORMATS.len())
            });
        }
        Kind::ColorFilter => {
            let (hint, warning) = color_filter_hints(facts, decimal);
            v.hint = hint;
            v.warning = warning;
            v.warn = true;
        }
        Kind::ToneGraph => {
            // Not off with the print curves: a contrast drag turns them on.
            v.enabled = catalog && !scanning;
            v.selected = tone_channel(facts.prefs.tone_graph_channel);
        }
        Kind::Actions(buttons) => {
            v.enabled = catalog && !facts.negative_busy();
            v.buttons = vec![v.enabled; buttons.len()];
        }
        Kind::Lens => {
            v.value = match (facts.picked_lens(), facts.database_lens) {
                (Some(lens), _) | (None, Some(lens)) => lens.into(),
                (None, None) if facts.lens_supported => facts.lens.file.and_then(|f| f.named.clone()).unwrap_or_else(|| "From the file".into()),
                _ => String::new(),
            };
            v.changed = facts.picked_lens().is_some();
        }
        Kind::LensAperture | Kind::LensFocal => {
            let details = facts.lens.details.as_deref();
            let focal = row.kind == Kind::LensFocal;
            let values = lens_values(facts, focal);
            let set = json::number(facts.value(if focal { lens::FOCAL } else { lens::APERTURE }));
            v.options = values.iter().map(|&n| lens_value_words(n, focal, decimal)).collect();
            v.selected = values.iter().position(|n| (n - set).abs() < 1e-3);
            v.value = if set > 0.0 { lens_value_words(set, focal, decimal) } else { "Choose\u{2026}".into() };
            v.enabled &= details.is_some() && facts.lens_corrected();
        }
        Kind::LensNote => {
            let (text, link) = lens_note(facts);
            v.hint = text;
            v.title = Cow::Owned(link);
            v.visible = !v.hint.is_empty();
        }
        Kind::FlatField => {
            let flat = facts.negative.as_ref().map(|n| n.flat_field.clone()).unwrap_or_default();
            v.value = flat.value();
            v.changed = flat.is_on();
            v.enabled = catalog && !facts.negative_busy();
            v.buttons = vec![v.enabled, v.enabled && flat.is_on()];
        }
        Kind::LabKeypad => {
            let keys = ["lab_scan.keys.c", "lab_scan.keys.m", "lab_scan.keys.y", "lab_scan.keys.d"];
            v.changed = keys.iter().any(|p| facts.is_modified(p));
            v.enabled = catalog;
        }
        Kind::LabStepper(_, path, low, high) => {
            let val = json::number(facts.value(path));
            let rounded = val.round();
            v.value = if rounded == 0.0 {
                "0".into()
            } else {
                format!("{:+.0}", rounded)
            };
            v.changed = facts.is_modified(path);
            v.enabled = catalog;
            v.buttons = vec![catalog && val > low + 1e-6, catalog && val < high - 1e-6];
            v.help = Some(Cow::Borrowed(crate::i18n::tr_static("Soft ↔ Hard (reset to 0)")));
        }
        Kind::BalancePrint(title, _) => {
            v.title = Cow::Borrowed(crate::i18n::tr_static(if facts.balancing_print { "Balancing…" } else { title }));
            v.enabled = on && facts.can_balance_print;
        }
        Kind::PreviewSpace => {
            let selected = COLOR_SPACES.iter().position(|s| *s == facts.preview_space()).unwrap_or(0);
            v.changed = selected != 0;
            v.selected = Some(selected);
            v.enabled = catalog;
        }
        Kind::SizeMode => {
            let selected = (facts.size_mode() == state::SizeMode::LongestSide) as usize;
            v.changed = selected != 0;
            v.selected = Some(selected);
            v.enabled = catalog;
        }
        Kind::LongestSide => {
            v.value = state::size_target(&facts.state().params).map_or_else(String::new, |v| v.to_string());
            // A rejected value stays for correction until it is fixed or Esc restores it.
            v.keep_typed = facts.size_error.is_some();
            v.enabled = catalog;
        }
        Kind::Photograph => {
            let size = facts.photograph_size();
            v.value = if size.is_zero() {
                "—".to_string()
            } else {
                let mp = size.width * size.height / 1e6;
                format!("{} × {} · {:.*} MP", size.width as u64, size.height as u64, if mp < 10.0 { 1 } else { 0 }, mp)
            };
        }
        Kind::Note(note) => v.hint = note_text(facts, note),
        Kind::BorderToggle(_, which) => {
            v.checked = [border.enabled, border.instagram, border.export][which as usize];
            v.enabled = catalog && (which == 0 || border.enabled);
        }
        Kind::FilterLink(_) => {
            v.selected = Some(state::FilterLink::ALL.iter().position(|&l| l == facts.filter_link()).unwrap_or(0));
        }
        Kind::Choice(_, path, options) => {
            v.changed = facts.is_modified(path);
            v.selected = options.iter().position(|o| *o == json::string(facts.value(path)));
        }
        Kind::DevTime(paper) => {
            let times = facts.stock_times(paper);
            v.options = std::iter::once(crate::i18n::tr("Profile default").into_owned()).chain(times.iter().map(|t| format!("{} min", state::format_value(*t, 0.01)))).collect();
            let path = if paper { edits::PRINT_DEVELOPMENT } else { edits::FILM_DEVELOPMENT };
            v.changed = facts.is_modified(path);
            let value = facts.value(path).as_f64();
            v.selected = Some(value.and_then(|v| times.iter().position(|t| (t - v).abs() < 1e-9)).map_or(0, |i| i + 1));
            v.enabled = catalog;
        }
        Kind::BorderStyles => {
            let photo = facts.photo_pixels();
            v.buttons = border::STYLES.iter().map(|&style| on && photo.is_none_or(|(w, h)| border::fits(style, w, h))).collect();
            v.selected = border::STYLES.iter().position(|s| *s == border.style);
        }
        Kind::Color(line) => {
            let color = if line { border.line_color } else { border.color };
            v.summary = match color {
                BorderColor::WHITE => crate::i18n::tr("White").into_owned(),
                BorderColor::BLACK => crate::i18n::tr("Black").into_owned(),
                c => c.hex().to_uppercase(),
            };
            let defaults = BorderSettings::default();
            v.changed = color != if line { defaults.line_color } else { defaults.color };
            v.color = Some(color);
        }
    }
    v
}
