//! Save Preview, Export, Batch Export and Export Contact Sheet: an options
//! card in the window,
//! then the platform's own save or folder dialog (Noah, 2026-11-25: GPUI's
//! dialogs can't hold controls, so the options come first, Lightroom-style;
//! `docs/windows-ui-features.md` §11). The choices and their words are pure
//! (`Choices`); the card is drawn in the darkroom's ink.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px};
use negs_app::batch::{self, Existing, Naming};
use negs_app::engine::ExportEngine;
use negs_app::inspector_view::output::{COLOR_SPACES, OutputFormat, PROPHOTO, QUALITY_RANGE};
use negs_app::model::{Edge, ExportSize, Model, PIXEL_RANGE, SaveSettings};
use negs_app::session::Preferences;

use crate::NegsApp;
use crate::widgets::controls::render_outlined_button;
use crate::widgets::text_input::{InlineTextState, TextInputOutcome, TextInputStyle, render_text_input};

/// What the card is for.
#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    /// The preview as shown, no re-render.
    Preview,
    /// The open photograph at full resolution.
    Export,
    /// The grid's selection, each with its own edits, into a folder. `first`
    /// is the first photograph's `{name}` and `{film}`, for the example.
    Batch { targets: Vec<negs_library::Item>, first: (String, String) },
    /// A contact sheet of these (ticket 37); `rejects` of them are rejected.
    Sheet { targets: Vec<negs_library::Item>, rejects: usize },
}

impl Job {
    pub fn title(&self) -> String {
        match self {
            Job::Preview => "Save Preview".into(),
            Job::Export => "Export Photograph".into(),
            Job::Batch { targets, .. } if targets.len() == 1 => "Export Photograph".into(),
            Job::Batch { targets, .. } => format!("Export {} Photographs", targets.len()),
            Job::Sheet { .. } => "Export Contact Sheet".into(),
        }
    }
    /// The card's button: it opens the save dialog, or the folder chooser.
    pub fn button(&self) -> &'static str {
        match self {
            Job::Preview | Job::Sheet { .. } => "Save…",
            Job::Export => "Export…",
            Job::Batch { .. } => "Choose Folder…",
        }
    }
    fn exports(&self) -> bool {
        !matches!(self, Job::Preview)
    }
}

/// The card's choices, from and back to the preferences (the same keys the
/// Mac and Windows apps keep).
#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    pub format: OutputFormat,
    pub engine: ExportEngine,
    pub edge: Edge,
    pub pixels: u32,
    /// The colour space picked; ProPhoto RGB at 8 bits saves as Adobe RGB.
    pub space: usize,
    pub png_depth: u32,
    pub tiff_depth: u32,
    pub heic_depth: u32,
    pub quality: u32,
    pub heic_quality: u32,
    pub heic_lossless: bool,
    pub naming: Naming,
    pub custom: String,
    pub existing: Existing,
    /// The contact sheet's.
    pub sheet: negs_sheet::Options,
}

impl Choices {
    pub fn from_prefs(p: &Preferences) -> Choices {
        let depth = |d: u32| if d == 16 { 16 } else { 8 };
        let heic_depth = if p.heic_bit_depth == 10 { 10 } else { 8 };
        Choices {
            format: OutputFormat::from_key(&p.output_format),
            engine: ExportEngine::from_key(&p.export_engine),
            edge: Edge::from_key(&p.export_edge),
            pixels: p.export_edge_pixels.clamp(PIXEL_RANGE.0, PIXEL_RANGE.1),
            space: COLOR_SPACES.iter().position(|s| *s == p.color_space).unwrap_or(0),
            png_depth: depth(p.png_bit_depth),
            tiff_depth: depth(p.tiff_bit_depth),
            heic_depth,
            quality: p.jpeg_quality.clamp(QUALITY_RANGE.0, QUALITY_RANGE.1),
            heic_quality: p.heic_quality.clamp(QUALITY_RANGE.0, QUALITY_RANGE.1),
            heic_lossless: p.heic_lossless,
            naming: Naming::from_key(&p.batch_naming),
            custom: if p.batch_custom_name.is_empty() { "{name}_{film}".into() } else { p.batch_custom_name.clone() },
            existing: Existing::from_key(&p.batch_existing),
            sheet: p.contact_sheet.clone(),
        }
    }

    /// Remembers the choices; the engine only when the job exported, the
    /// naming only for a batch, as the Windows dialogs do.
    pub fn store(&self, p: &mut Preferences, job: &Job, folder: Option<PathBuf>) {
        if matches!(job, Job::Sheet { .. }) {
            p.contact_sheet = self.sheet.clone();
            if folder.is_some() {
                p.last_save_folder = folder;
            }
            return;
        }
        p.output_format = self.format.key().into();
        p.color_space = COLOR_SPACES[self.space.min(COLOR_SPACES.len() - 1)].into();
        p.png_bit_depth = self.png_depth;
        p.tiff_bit_depth = self.tiff_depth;
        p.heic_bit_depth = self.heic_depth;
        p.jpeg_quality = self.quality;
        p.heic_quality = self.heic_quality;
        p.heic_lossless = self.heic_lossless;
        p.export_edge = self.edge.key().into();
        p.export_edge_pixels = self.pixels;
        if folder.is_some() {
            p.last_save_folder = folder;
        }
        if job.exports() {
            p.export_engine = self.engine.key().into();
        }
        if matches!(job, Job::Batch { .. }) {
            p.batch_naming = self.naming.key().into();
            p.batch_custom_name = self.custom.clone();
            p.batch_existing = self.existing.key().into();
        }
    }

    /// Bits per channel: JPEG's are 8; PNG, TIFF and HEIC remember their own.
    pub fn depth(&self) -> u32 {
        match self.format {
            OutputFormat::Jpeg => 8,
            OutputFormat::Heic => self.heic_depth,
            OutputFormat::Png => self.png_depth,
            OutputFormat::Tiff => self.tiff_depth,
        }
    }

    pub fn set_depth(&mut self, depth: u32) {
        match self.format {
            OutputFormat::Png => self.png_depth = if depth == 16 { 16 } else { 8 },
            OutputFormat::Tiff => self.tiff_depth = if depth == 16 { 16 } else { 8 },
            OutputFormat::Heic => self.heic_depth = if depth == 10 { 10 } else { 8 },
            OutputFormat::Jpeg => {}
        }
    }

    /// Quality for the currently selected lossy format.
    pub fn active_quality(&self) -> u32 {
        if self.format == OutputFormat::Heic { self.heic_quality } else { self.quality }
    }

    pub fn set_active_quality(&mut self, q: u32) {
        let q = q.clamp(QUALITY_RANGE.0, QUALITY_RANGE.1);
        if self.format == OutputFormat::Heic {
            self.heic_quality = q;
        } else {
            self.quality = q;
        }
    }

    /// Whether `space` can be chosen now: ProPhoto RGB needs >8 bits (10-bit HEIC or 16-bit PNG/TIFF).
    pub fn space_enabled(&self, space: usize) -> bool {
        space != PROPHOTO || self.depth() > 8
    }

    pub fn settings(&self) -> SaveSettings {
        let bit_depth = self.depth();
        let heic_lossless = self.format == OutputFormat::Heic && self.heic_lossless;
        SaveSettings {
            bit_depth,
            color_space: SaveSettings::effective_space(self.space, bit_depth),
            jpeg_quality: self.active_quality(),
            heic_lossless,
        }
    }

    pub fn size(&self) -> ExportSize {
        ExportSize { edge: self.edge, pixels: self.pixels.clamp(PIXEL_RANGE.0, PIXEL_RANGE.1) }
    }

    /// The words under the choices: what the engine does, what the save
    /// adds (`extras`, from `Model::save_extras`), then the size and colour.
    pub fn message(&self, job: &Job, extras: &str, preview_space: &str) -> String {
        if let Job::Batch { targets, .. } = job {
            return batch::message(targets.len(), self.engine, self.size(), self.settings(), preview_space);
        }
        if let Job::Sheet { targets, rejects } = job {
            let count = if self.sheet.rejects { targets.len() } else { targets.len() - rejects };
            return batch::sheet_message(count, &self.sheet);
        }
        let lead = Model::save_lead(job.exports().then_some(self.engine));
        let size = self.size().summary().map(|s| format!(" {s}.")).unwrap_or_default();
        let space = self.settings().summary(job.exports(), preview_space).map(|s| format!(" {s}.")).unwrap_or_default();
        format!("{lead}{extras}{size}{space}")
    }

    /// "For example: DSC_0412_kodak_portra_400.jpg".
    pub fn example(&self, first: &(String, String)) -> String {
        format!("For example: {}", self.batch_options(false).file_name(&first.0, &first.1))
    }

    pub fn batch_options(&self, low_memory: bool) -> batch::Options {
        let save = self.settings();
        batch::Options {
            format: self.format.key().into(),
            engine: self.engine.key().into(),
            edge: self.edge.key().into(),
            pixels: self.size().pixels,
            bit_depth: save.bit_depth,
            color_space: save.color_space,
            jpeg_quality: save.jpeg_quality,
            heic_lossless: save.heic_lossless,
            naming: self.naming,
            custom: self.custom.clone(),
            existing: self.existing,
            low_memory,
            lightroom: None,
            sheet: None,
        }
    }
}

/// What a word does when it's chosen (or a tick box when it's ticked).
type Pick = std::rc::Rc<dyn Fn(&mut Choices)>;

/// One of a row's words to choose from, or a tick box.
pub struct Word {
    /// Its tooltip's key (`help::sheet`), for those that have one.
    pub id: String,
    pub title: String,
    /// Chosen, or ticked.
    pub chosen: bool,
    pub enabled: bool,
    pick: Pick,
}

fn word(id: impl Into<String>, title: impl Into<String>, chosen: bool, enabled: bool, pick: impl Fn(&mut Choices) + 'static) -> Word {
    Word { id: id.into(), title: title.into(), chosen, enabled, pick: std::rc::Rc::new(pick) }
}

/// A row of the card: its label, then words to choose one of, or tick
/// boxes. Drawn and walked by the keyboard from the same list.
pub struct Row {
    pub id: &'static str,
    pub label: &'static str,
    pub ticks: bool,
    pub words: Vec<Word>,
}

impl Row {
    fn choice(id: &'static str, label: &'static str, words: Vec<Word>) -> Row {
        Row { id, label, ticks: false, words }
    }
}

/// The card's rows for `job` as `c` has them. The fields (pixels, quality,
/// a custom name) go beside their rows when it's drawn.
pub fn rows(job: &Job, c: &Choices) -> Vec<Row> {
    if matches!(job, Job::Sheet { .. }) {
        return sheet_rows(&c.sheet);
    }
    let mut rows = Vec::new();
    let words = |id: &str, items: Vec<(String, bool, bool, Pick)>| -> Vec<Word> {
        items.into_iter().enumerate().map(|(i, (title, chosen, enabled, pick))| Word { id: format!("{id}-{i}"), title, chosen, enabled, pick }).collect()
    };
    let pick = |f: fn(&mut Choices, usize), i: usize| -> Pick { std::rc::Rc::new(move |c: &mut Choices| f(c, i)) };
    let formats = OutputFormat::ALL.into_iter().enumerate().map(|(i, f)| (f.title().to_string(), f == c.format, true, pick(|c, i| c.format = OutputFormat::ALL[i], i))).collect();
    rows.push(Row::choice("export-format", "Format", words("export-format", formats)));
    if job.exports() {
        const ENGINES: [ExportEngine; 2] = [ExportEngine::Fast, ExportEngine::Reference];
        let engines = ENGINES.into_iter().enumerate().map(|(i, e)| (e.title().to_string(), e == c.engine, true, pick(|c, i| c.engine = ENGINES[i], i))).collect();
        rows.push(Row::choice("export-engine", "Engine", words("export-engine", engines)));
    }
    let edges = Edge::ALL.into_iter().enumerate().map(|(i, e)| (e.title().to_string(), e == c.edge, true, pick(|c, i| c.edge = Edge::ALL[i], i))).collect();
    rows.push(Row::choice("export-size", "Size", words("export-size", edges)));
    let jpeg = c.format == OutputFormat::Jpeg;
    let heic = c.format == OutputFormat::Heic;
    let depth_choices: [u32; 2] = if heic { [8, 10] } else { [8, 16] };
    let depths = depth_choices
        .into_iter()
        .enumerate()
        .map(|(i, d)| {
            let set = pick(
                |c, i| {
                    let target_d = if c.format == OutputFormat::Heic { [8, 10][i] } else { [8, 16][i] };
                    c.set_depth(target_d);
                    if !c.space_enabled(c.space) {
                        c.space = negs_app::inspector_view::output::PROPHOTO_FALLBACK;
                    }
                },
                i,
            );
            (format!("{d}-bit"), c.depth() == d, !jpeg, set)
        })
        .collect();
    rows.push(Row::choice("export-depth", "Bit depth", words("export-depth", depths)));
    let effective = c.settings().color_space;
    let spaces = (0..COLOR_SPACES.len())
        .map(|i| {
            let title = if i == PROPHOTO { "ProPhoto RGB (10/16-bit)".to_string() } else { COLOR_SPACES[i].to_string() };
            (title, i == effective, c.space_enabled(i), pick(|c, i| c.space = i, i))
        })
        .collect();
    rows.push(Row::choice("export-space", "Colour space", words("export-space", spaces)));
    if heic {
        let mode_words = words(
            "export-heic-mode",
            vec![
                ("Lossy".to_string(), !c.heic_lossless, true, pick(|c, _| c.heic_lossless = false, 0)),
                ("Lossless".to_string(), c.heic_lossless, true, pick(|c, _| c.heic_lossless = true, 1)),
            ],
        );
        rows.push(Row::choice("export-heic-mode", "Compression", mode_words));
        if !c.heic_lossless {
            rows.push(Row::choice("export-quality-row", "HEIC quality", vec![]));
        }
    } else if jpeg {
        rows.push(Row::choice("export-quality-row", "JPEG quality", vec![]));
    }
    if matches!(job, Job::Batch { .. }) {
        let namings = Naming::ALL.into_iter().enumerate().map(|(i, n)| (n.title().to_string(), n == c.naming, true, pick(|c, i| c.naming = Naming::ALL[i], i))).collect();
        rows.push(Row::choice("export-naming", "File name", words("export-naming", namings)));
        let existing = Existing::ALL.into_iter().enumerate().map(|(i, e)| (e.title().to_string(), e == c.existing, true, pick(|c, i| c.existing = Existing::ALL[i], i))).collect();
        rows.push(Row::choice("export-existing", "If a file exists", words("export-existing", existing)));
    }
    rows
}

/// The contact sheet's rows (`design/proposals/r34-contact-sheet.html`).
fn sheet_rows(o: &negs_sheet::Options) -> Vec<Row> {
    use negs_sheet::{Format, FrameSize, Ground, Paper, Upright};
    let papers = Paper::ALL.into_iter().map(|v| word("", v.title(), v == o.paper, true, move |c| c.sheet.paper = v)).collect();
    let sizes = FrameSize::ALL
        .into_iter()
        .map(|v| word(if v == FrameSize::Actual { "sheet-size-actual" } else { "sheet-size-roll" }, v.title(), v == o.size, true, move |c| c.sheet.size = v))
        .collect();
    let grounds = Ground::ALL.into_iter().map(|v| word("", v.title(), v == o.ground, true, move |c| c.sheet.ground = v)).collect();
    let uprights = Upright::ALL.into_iter().map(|v| word("", v.title(), v == o.upright, true, move |c| c.sheet.upright = v)).collect();
    let formats = Format::ALL.into_iter().map(|v| word("", v.title(), v == o.format, true, move |c| c.sheet.format = v)).collect();
    let include = vec![
        word("sheet-rejects", "Rejected photographs", o.rejects, true, |c| c.sheet.rejects = !c.sheet.rejects),
        word("sheet-flags", "Pick boxes and reject crosses", o.flags, true, |c| c.sheet.flags = !c.sheet.flags),
        word("sheet-stars", "Stars", o.stars, true, |c| c.sheet.stars = !c.sheet.stars),
        word("sheet-names", "File names along the film", o.names, true, |c| c.sheet.names = !c.sheet.names),
    ];
    vec![
        Row::choice("sheet-paper", "Paper", papers),
        Row::choice("sheet-size", "Frames", sizes),
        Row::choice("sheet-ground", "Around film", grounds),
        Row::choice("sheet-upright", "Upright", uprights),
        Row::choice("sheet-format", "Format", formats),
        Row { id: "sheet-include", label: "Include", ticks: true, words: include },
    ]
}

/// The keyboard's stops through `rows`: a row of words is one stop (its
/// chosen word), each tick box is one.
fn stops(rows: &[Row]) -> Vec<(usize, usize)> {
    let mut stops = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        if row.ticks {
            stops.extend((0..row.words.len()).filter(|&w| row.words[w].enabled).map(|w| (r, w)));
        } else if row.words.iter().any(|w| w.enabled) {
            stops.push((r, row.words.iter().position(|w| w.chosen).unwrap_or(0)));
        }
    }
    stops
}

/// Moves the card's keyboard focus one stop on (`back`: one back),
/// wrapping, from where it is (from outside: the first, or the last).
pub fn step_focus(focus: Option<(usize, usize)>, rows: &[Row], back: bool) -> Option<(usize, usize)> {
    let stops = stops(rows);
    if stops.is_empty() {
        return None;
    }
    // A row of words is one stop, whichever word is chosen.
    let here = focus.and_then(|(r, w)| stops.iter().position(|&(sr, sw)| sr == r && (sw == w || !rows[r].ticks)));
    let next = match (here, back) {
        (None, false) => 0,
        (None, true) => stops.len() - 1,
        (Some(i), false) => (i + 1) % stops.len(),
        (Some(i), true) => (i + stops.len() - 1) % stops.len(),
    };
    Some(stops[next])
}

/// ← or → on a focused row of words: the word before or after the chosen
/// one that can be chosen, without wrapping.
pub fn neighbour(row: &Row, forward: bool) -> Option<usize> {
    let chosen = row.words.iter().position(|w| w.chosen)?;
    if forward { (chosen + 1..row.words.len()).find(|&i| row.words[i].enabled) } else { (0..chosen).rev().find(|&i| row.words[i].enabled) }
}

/// The file the save dialog gave back and its format: a known extension
/// typed there wins (the engine encodes by extension); otherwise the
/// format's own is added.
pub fn destination(chosen: PathBuf, format: OutputFormat) -> (PathBuf, OutputFormat) {
    let typed = chosen.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    let known = match typed.as_deref() {
        Some("png") => Some(OutputFormat::Png),
        Some("jpg" | "jpeg") => Some(OutputFormat::Jpeg),
        Some("heic" | "heif") => Some(OutputFormat::Heic),
        Some("tif" | "tiff") => Some(OutputFormat::Tiff),
        _ => None,
    };
    match known {
        Some(format) => (chosen, format),
        None => {
            let mut name = chosen.into_os_string();
            name.push(".");
            name.push(format.extension());
            (PathBuf::from(name), format)
        }
    }
}

/// The folder the save dialog opens in: the last one saved to, else the
/// photograph's own, else Pictures.
fn save_folder(model: &Model) -> PathBuf {
    model.prefs.save_folder().map(Path::to_path_buf).or_else(|| model.source.as_deref().and_then(Path::parent).map(Path::to_path_buf)).unwrap_or_else(negs_app::platform::pictures_dir)
}

/// `default` made free in `folder`: `name.ext`, `name 2.ext`, `name 3.ext`…
pub fn free_name(folder: &Path, default: &str) -> String {
    batch::numbered(default, |name| folder.join(name).exists())
}

/// `destination`, numbering the file when an extension had to be added and
/// that path already exists (the save dialog never asked to replace it).
pub fn destination_free(chosen: PathBuf, format: OutputFormat, taken: impl Fn(&Path) -> bool) -> (PathBuf, OutputFormat) {
    let (path, format) = destination(chosen.clone(), format);
    if path == chosen || !taken(&path) {
        return (path, format);
    }
    let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return (path, format);
    };
    let folder = path.parent();
    let join = |candidate: &str| match folder {
        Some(dir) => dir.join(candidate),
        None => PathBuf::from(candidate),
    };
    let next = batch::numbered(&name, |candidate| taken(&join(candidate)));
    (join(&next), format)
}

/// When an existing file was modified, in local seconds since 1970:
/// `"today, HH:MM"`, `"yesterday, HH:MM"`, or a date (`"17 December 2026"`).
pub fn when_words(modified_local_secs: i64, now_local_secs: i64) -> Option<String> {
    let (day, rem) = (modified_local_secs.div_euclid(86_400), modified_local_secs.rem_euclid(86_400));
    let today = now_local_secs.div_euclid(86_400);
    let (hour, minute) = (rem / 3600, rem / 60 % 60);
    if day == today {
        Some(format!("today, {hour:02}:{minute:02}"))
    } else if day == today - 1 {
        Some(format!("yesterday, {hour:02}:{minute:02}"))
    } else {
        u64::try_from(modified_local_secs).ok().map(negs_sheet::date_words)
    }
}

/// The card's quiet notice when `default` is already in `folder_name` and
/// will be numbered to `next`. `modified` and `now` are local seconds since 1970.
pub fn existing_notice_words(default: &str, folder_name: &str, next: &str, modified: Option<i64>, now: i64) -> String {
    let when = modified.and_then(|t| when_words(t, now)).map(|w| format!(" ({w})")).unwrap_or_default();
    format!("{default} is already in “{folder_name}”{when}. This one will be named {next}.")
}

/// The notice for `job` when saving `default` into `folder`, or `None` for
/// batch and contact-sheet jobs or when `default` is free.
pub fn existing_notice(job: &Job, folder: &Path, default: &str, now_local_secs: i64) -> Option<String> {
    if !matches!(job, Job::Preview | Job::Export) {
        return None;
    }
    let next = free_name(folder, default);
    if next == default {
        return None;
    }
    let modified = std::fs::metadata(folder.join(default)).and_then(|m| m.modified()).ok().map(|t| negs_app::photo_date::local_ms(t).div_euclid(1000));
    let folder_name = folder.file_name().map(|f| f.to_string_lossy().into_owned()).filter(|s| !s.is_empty()).unwrap_or_else(|| folder.to_string_lossy().into_owned());
    Some(existing_notice_words(default, &folder_name, &next, modified, now_local_secs))
}

/// "10 of the 12 have no film yet and stay out.": a batch's or contact
/// sheet's photographs that aren't developed. None when all of them are.
fn left_out_words(left_out: usize, taken: usize) -> Option<String> {
    let all = left_out + taken;
    match left_out {
        0 => None,
        1 => Some(format!("1 of the {all} has no film yet and stays out.")),
        n => Some(format!("{n} of the {all} have no film yet and stay out.")),
    }
}

/// The card's quiet line for `job`: the photographs that stay out, else a
/// name that's taken.
fn card_notice(job: &Job, model: &Model, format: OutputFormat) -> Option<String> {
    match job {
        Job::Batch { targets, .. } => left_out_words(model.export_left_out(), targets.len()),
        Job::Sheet { targets, .. } => left_out_words(model.sheet_left_out(), targets.len()),
        // The one photograph of a selection that has a film.
        Job::Export if model.shelf.in_grid && model.export_left_out() > 0 => left_out_words(model.export_left_out(), 1),
        _ => single_notice(job, model, format),
    }
}

fn single_notice(job: &Job, model: &Model, format: OutputFormat) -> Option<String> {
    if !matches!(job, Job::Preview | Job::Export) {
        return None;
    }
    let now = negs_app::photo_date::local_ms(std::time::SystemTime::now()).div_euclid(1000);
    existing_notice(job, &save_folder(model), &model.default_name(format), now)
}

/// The open card.
pub struct ExportCard {
    pub job: Job,
    pub choices: Choices,
    extras: String,
    preview_space: String,
    /// When the default name is already in the save folder (single jobs).
    notice: Option<String>,
    pixels: InlineTextState,
    quality: InlineTextState,
    custom: InlineTextState,
    /// The keyboard's place among the rows (`stops`): row, word. Shown only
    /// when the keyboard put it there.
    focus: Option<(usize, usize)>,
}

impl ExportCard {
    /// Every text field, for Edit › Cut, Copy and Paste.
    pub fn fields(&mut self) -> [&mut InlineTextState; 3] {
        [&mut self.pixels, &mut self.quality, &mut self.custom]
    }

    /// Reads what's typed in the fields into the choices.
    pub fn take_fields(&mut self) {
        let digits = |t: &str| t.chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse::<u32>().ok();
        if let Some(p) = digits(self.pixels.text()) {
            self.choices.pixels = p.clamp(PIXEL_RANGE.0, PIXEL_RANGE.1);
        }
        if let Some(q) = digits(self.quality.text()) {
            self.choices.quality = q.clamp(QUALITY_RANGE.0, QUALITY_RANGE.1);
        }
        let custom = self.custom.text().trim();
        if !custom.is_empty() {
            self.choices.custom = custom.to_string();
        }
    }
}

/// Opens the card for Save Preview (`export` false) or File › Export: the
/// grid's selection exports as a batch.
pub fn open(app: &mut NegsApp, export: bool, cx: &mut Context<NegsApp>) {
    if app.export_card.is_some() {
        return;
    }
    let model = &app.model;
    let job = if !export {
        if model.source.is_none() || model.cropping() || !model.can_save() {
            return;
        }
        Job::Preview
    } else if model.exports_single() {
        if model.source.is_none() || model.cropping() || !model.can_export() {
            return;
        }
        Job::Export
    } else {
        let targets = model.export_targets();
        if !model.can_start_batch() || targets.is_empty() {
            return;
        }
        let first = model.batch_items(&targets[..1], &batch::Options::default()).into_iter().next();
        let first = first.map(|i| (batch::batch_name(&i.photo, &i.title), i.state.film)).unwrap_or_default();
        Job::Batch { targets, first }
    };
    let choices = Choices::from_prefs(&model.prefs);
    let extras = if matches!(job, Job::Batch { .. }) { String::new() } else { model.save_extras() };
    let notice = card_notice(&job, model, choices.format);
    app.export_card = Some(ExportCard {
        pixels: InlineTextState::new(cx.focus_handle(), choices.pixels.to_string()),
        quality: InlineTextState::new(cx.focus_handle(), choices.active_quality().to_string()),
        custom: InlineTextState::new(cx.focus_handle(), choices.custom.clone()),
        preview_space: model.preview_space().to_string(),
        extras,
        notice,
        job,
        choices,
        focus: None,
    });
    cx.notify();
}

/// Opens the card for File › Export Contact Sheet: the grid's selection
/// if it's more than one photograph, else what the filter shows.
pub fn open_sheet(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.export_card.is_some() || !app.model.can_export_sheet() {
        return;
    }
    let model = &app.model;
    let targets = model.sheet_targets();
    let rejects = model.shelf.library.as_ref().map_or(0, |l| targets.iter().filter(|t| l.summary(t).flag == Some(negs_library::Flag::Reject)).count());
    let choices = Choices::from_prefs(&model.prefs);
    let job = Job::Sheet { targets, rejects };
    let notice = card_notice(&job, model, choices.format);
    app.export_card = Some(ExportCard {
        pixels: InlineTextState::new(cx.focus_handle(), choices.pixels.to_string()),
        quality: InlineTextState::new(cx.focus_handle(), choices.active_quality().to_string()),
        custom: InlineTextState::new(cx.focus_handle(), choices.custom.clone()),
        preview_space: model.preview_space().to_string(),
        extras: String::new(),
        notice,
        job,
        choices,
        focus: None,
    });
    cx.notify();
}

/// Esc closes, Return goes on (fields take their own keys first). Tab ⇧Tab
/// ↑ ↓ step through the rows and tick boxes, wrapping; ← → choose in a row;
/// Space ticks.
pub fn key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) -> bool {
    let Some(card) = app.export_card.as_mut() else { return false };
    let key = event.keystroke.key.as_str();
    let shift = event.keystroke.modifiers.shift;
    match key {
        "escape" => close(app, cx),
        "enter" => confirm(app, window, cx),
        "tab" | "up" | "down" => {
            let rows = rows(&card.job, &card.choices);
            card.focus = step_focus(card.focus, &rows, key == "up" || (key == "tab" && shift));
            cx.notify();
        }
        "left" | "right" | "space" => {
            card.take_fields();
            let rows = rows(&card.job, &card.choices);
            let Some((r, w)) = card.focus.filter(|&(r, _)| r < rows.len()) else { return true };
            let row = &rows[r];
            let target = match (key, row.ticks) {
                ("space", true) => Some(w),
                ("left" | "right", false) => neighbour(row, key == "right"),
                _ => None,
            };
            if let Some(word) = target.and_then(|i| row.words.get(i)).filter(|w| w.enabled) {
                let format = card.choices.format;
                (word.pick)(&mut card.choices);
                if card.choices.format != format {
                    card.notice = card_notice(&card.job, &app.model, card.choices.format);
                }
                if !row.ticks {
                    card.focus = Some((r, target.unwrap_or(w)));
                }
            }
            cx.notify();
        }
        _ => {}
    }
    true
}

pub fn close(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    app.export_card = None;
    cx.notify();
}

/// The card's button: the save dialog with the name and extension chosen,
/// or the folder chooser for a batch; then the model saves or exports.
pub fn confirm(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    let Some(mut card) = app.export_card.take() else { return };
    card.take_fields();
    window.focus(&app.focus_handle.clone(), cx);
    let folder = save_folder(&app.model);
    let ExportCard { job, choices, .. } = card;
    cx.notify();
    if let Job::Batch { targets, .. } = job {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(SharedString::from("Export")) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = receiver.await else { return };
            let Some(folder) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |app, cx| {
                let job = Job::Batch { targets: targets.clone(), first: Default::default() };
                choices.store(&mut app.model.prefs, &job, Some(folder.clone()));
                app.model.prefs.save();
                let options = choices.batch_options(app.model.prefs.low_memory_export);
                app.model.export_batch(targets, folder, options, None);
                app.after_model_update(cx);
                cx.notify();
            });
        })
        .detach();
        return;
    }
    if let Job::Sheet { targets, .. } = job {
        let extension = choices.sheet.format.extension();
        let heading = app.model.sheet_heading();
        let name = format!("{} contact sheet.{extension}", if heading.is_empty() { "Negs" } else { heading.as_str() });
        let receiver = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(chosen))) = receiver.await else { return };
            let _ = this.update(cx, |app, cx| {
                let path = sheet_destination(chosen, choices.sheet.format);
                let job = Job::Sheet { targets: vec![], rejects: 0 };
                choices.store(&mut app.model.prefs, &job, path.parent().map(Path::to_path_buf));
                app.model.prefs.save();
                app.model.export_sheet(targets, path, choices.sheet.clone());
                app.after_model_update(cx);
                cx.notify();
            });
        })
        .detach();
        return;
    }
    let name = free_name(&folder, &app.model.default_name(choices.format));
    let receiver = cx.prompt_for_new_path(&folder, Some(&name));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(chosen))) = receiver.await else { return };
        let _ = this.update(cx, |app, cx| {
            let (path, format) = destination_free(chosen, choices.format, Path::exists);
            let mut choices = choices.clone();
            choices.format = format;
            choices.store(&mut app.model.prefs, &job, path.parent().map(Path::to_path_buf));
            app.model.prefs.save();
            if job == Job::Export {
                app.model.export(path, choices.engine, choices.size(), choices.settings());
            } else {
                app.model.save_preview(path, choices.size(), choices.settings());
            }
            app.after_model_update(cx);
            cx.notify();
        });
    })
    .detach();
}

/// The sheet's file as chosen, with the format's extension: one typed
/// that isn't the format's is kept and the format's added (`Roll.v2.pdf`).
pub fn sheet_destination(chosen: PathBuf, format: negs_sheet::Format) -> PathBuf {
    let wanted = format.extension();
    let has = chosen.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
    match has.as_deref() {
        Some(e) if e == wanted || (wanted == "jpg" && e == "jpeg") => chosen,
        _ => {
            let mut name = chosen.file_name().map(|n| n.to_os_string()).unwrap_or_default();
            name.push(format!(".{wanted}"));
            chosen.with_file_name(name)
        }
    }
}

/// The LUT's suggested name: film and paper, or "direct_scan" when the
/// film is scanned (Win32's `export_lut`).
pub fn lut_name(state: &negs_app::state::EditState) -> String {
    let scanned = negs_app::json::boolean(&state.params["io"]["scan_film"]);
    format!("{}_{}.cube", state.film, if scanned { "direct_scan" } else { state.paper.as_str() })
}

/// File › Export LUT…: a 33³ `.cube` of the film and paper as set.
pub fn export_lut(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if !app.model.can_export_lut() {
        return;
    }
    let folder = app.model.prefs.save_folder().map(Path::to_path_buf).unwrap_or_else(negs_app::platform::pictures_dir);
    let name = lut_name(&app.model.state);
    let receiver = cx.prompt_for_new_path(&folder, Some(&name));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(chosen))) = receiver.await else { return };
        let _ = this.update(cx, |app, cx| {
            let path = if chosen.extension().is_some_and(|e| e.eq_ignore_ascii_case("cube")) { chosen } else { chosen.with_extension("cube") };
            app.model.prefs.last_save_folder = path.parent().map(Path::to_path_buf);
            app.model.prefs.save();
            app.model.export_lut(path);
            app.after_model_update(cx);
            cx.notify();
        });
    })
    .detach();
}

fn field_key(app: &mut NegsApp, event: &KeyDownEvent, which: u8, window: &mut Window, cx: &mut Context<NegsApp>) {
    let Some(card) = app.export_card.as_mut() else { return };
    let field = match which {
        0 => &mut card.pixels,
        1 => &mut card.quality,
        _ => &mut card.custom,
    };
    let outcome = field.handle_key_event(event, cx);
    match outcome {
        TextInputOutcome::Commit(_) => {
            card.take_fields();
            card.pixels.sync_external(card.choices.pixels.to_string());
            card.quality.sync_external(card.choices.active_quality().to_string());
            window.focus(&app.focus_handle.clone(), cx);
        }
        TextInputOutcome::Changed => card.take_fields(),
        TextInputOutcome::Cancel => {
            card.pixels.sync_external(card.choices.pixels.to_string());
            card.quality.sync_external(card.choices.active_quality().to_string());
            card.custom.sync_external(card.choices.custom.clone());
            window.focus(&app.focus_handle.clone(), cx);
        }
        _ => {}
    }
    cx.stop_propagation();
    cx.notify();
}

/// The card over a dimmed window.
pub fn render(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    let theme = app.theme.clone();
    let card = app.export_card.as_ref()?;
    let choices = card.choices.clone();
    let job = card.job.clone();
    let notice = card.notice.clone();
    let message = choices.message(&job, &card.extras, &card.preview_space);
    let (word_font, word_size) = theme.serif_spec(14.5, 400.0, false);
    let (italic_font, italic_size) = theme.serif_spec(13.5, 400.0, true);

    // Each row: its label, then words to choose from (the chosen one in
    // paper, underlined) or tick boxes; fields beside the rows they size.
    let focus = card.focus;
    let rows = rows(&job, &choices);
    let style = TextInputStyle { width: 64.0, height: 22.0, font_size: 12.5, align_right: true, ..Default::default() };
    let mut body = div().flex().flex_col().w_full();
    for (r, row) in rows.into_iter().enumerate() {
        let card = app.export_card.as_ref()?;
        let extra = match row.id {
            "export-size" if choices.edge != Edge::Full => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(render_text_input("export-pixels", &card.pixels, style.clone(), &theme, window, cx, |this, e: &KeyDownEvent, w, cx| field_key(this, e, 0, w, cx), |this: &mut NegsApp| this.export_card.as_mut().map(|c| &mut c.pixels)))
                    .child(div().text_size(px(12.0)).text_color(theme.dim).child("px"))
                    .into_any_element(),
            ),
            "export-quality-row" => Some(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(render_text_input("export-quality", &card.quality, style.clone(), &theme, window, cx, |this, e: &KeyDownEvent, w, cx| field_key(this, e, 1, w, cx), |this: &mut NegsApp| this.export_card.as_mut().map(|c| &mut c.quality)))
                    .child(div().text_size(px(12.0)).text_color(theme.dim).child(format!("({}–{})", QUALITY_RANGE.0, QUALITY_RANGE.1)))
                    .into_any_element(),
            ),
            "export-naming" if choices.naming == Naming::Custom => Some(
                render_text_input("export-custom", &card.custom, TextInputStyle { width: 150.0, height: 22.0, font_size: 12.5, ..Default::default() }, &theme, window, cx, |this, e: &KeyDownEvent, w, cx| field_key(this, e, 2, w, cx), |this: &mut NegsApp| this.export_card.as_mut().map(|c| &mut c.custom))
                .into_any_element(),
            ),
            _ => None,
        };
        let focused = focus.filter(|&(fr, _)| fr == r).map(|(_, w)| w);
        let id = row.id;
        body = body.child(render_row(row, extra, focused, &theme, (&word_font, word_size), cx));
        if let (Job::Batch { first, .. }, "export-naming") = (&job, id) {
            body = body.child(div().pl(px(108.0)).pb(px(4.0)).font(italic_font.clone()).text_size(px(italic_size)).text_color(theme.dim).child(choices.example(first)));
        }
    }

    // The alert sheet's dress (`AlertSheet`): r 10, padding 22/26/20/26,
    // the title in serif 20 600, outlined capsules at the right; the
    // default one in 650 with a `dim` border and ↩.
    let (title_font, title_size) = theme.serif_spec(20.0, 600.0, false);
    let (go_font, go_size) = theme.serif_spec(13.5, 650.0, false);
    let (hover_bg, press_bg) = (theme.paper.opacity(0.04), theme.paper.opacity(0.09));
    let go = div()
        .id("export-go")
        .h(px(23.0))
        .min_w(px(52.0))
        .px(px(12.0))
        .pt(px(1.5))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .border_1()
        .border_color(theme.dim)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(press_bg))
        .whitespace_nowrap()
        .child(div().font(go_font).text_size(px(go_size)).text_color(theme.paper).child(job.button()))
        .child(div().font(theme.ui_font(gpui::FontWeight::NORMAL)).text_size(px(10.5)).text_color(theme.dim).child("↩"))
        .on_click(cx.listener(|this, _, w, cx| confirm(this, w, cx)));
    let card_el = div()
        .id("export-card")
        .w(px(520.0))
        .max_w_full()
        .flex()
        .flex_col()
        .bg(theme.panel)
        .border_1()
        .border_color(theme.line)
        .rounded(px(10.0))
        .shadow_lg()
        .pl(px(26.0))
        .pr(px(26.0))
        .pt(px(22.0))
        .pb(px(20.0))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(div().font(title_font).text_size(px(title_size)).text_color(theme.paper).pb(px(12.0)).child(job.title()))
        .child(body)
        .child(div().w_full().min_w_0().pt(px(12.0)).font(italic_font.clone()).text_size(px(italic_size)).text_color(theme.label).child(message))
        .when_some(notice, |d, notice| d.child(div().w_full().min_w_0().pt(px(6.0)).font(italic_font).text_size(px(italic_size)).text_color(theme.label).child(notice)))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(10.0))
                .pt(px(20.0))
                .child(render_outlined_button("export-cancel", "Cancel", true, None, &theme, cx, |this: &mut NegsApp, _w, cx| close(this, cx)))
                .child(go),
        );
    // The theme's dimming under the title band, as under an alert.
    let (dim_hex, dim_alpha) = theme.tokens.dimming();
    Some(
        div()
            .id("export-scrim")
            .absolute()
            .top(px(crate::titlebar::TITLEBAR_HEIGHT))
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(crate::theme_gpui::hex_alpha(dim_hex, dim_alpha))
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _w, cx| close(this, cx)))
            .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(card_el)
            .into_any_element(),
    )
}

/// One row: its label (with its tooltip, if it has one), then its words
/// or tick boxes. `focused`: the keyboard's word or tick box in it.
fn render_row(row: Row, extra: Option<AnyElement>, focused: Option<usize>, theme: &crate::theme_gpui::GpuiTheme, word: (&gpui::Font, f32), cx: &mut Context<NegsApp>) -> AnyElement {
    let (word_font, word_size) = word;
    let mut line = div().flex().flex_wrap().items_center().gap_x(px(14.0)).gap_y(px(4.0)).flex_1().min_w_0();
    if row.ticks {
        // Each tick box with its words, as wide as they are: the focus box hugs them.
        line = div().flex().flex_col().items_start().gap(px(5.0)).flex_1().min_w_0().pt(px(2.0));
    }
    let any_focus = focused.is_some();
    for (i, w) in row.words.into_iter().enumerate() {
        let Word { id, title, chosen, enabled, pick } = w;
        let help = negs_app::help::sheet(&id);
        // Any word of a focused row of words shows the box on the chosen one.
        let boxed = any_focus && (if row.ticks { focused == Some(i) } else { chosen });
        let choose = {
            let pick = pick.clone();
            move |this: &mut NegsApp, cx: &mut Context<NegsApp>| {
                if let Some(card) = this.export_card.as_mut() {
                    card.take_fields();
                    let format = card.choices.format;
                    pick(&mut card.choices);
                    if card.choices.format != format {
                        card.notice = card_notice(&card.job, &this.model, card.choices.format);
                    }
                    card.quality.sync_external(card.choices.active_quality().to_string());
                    card.focus = None;
                }
                cx.notify();
            }
        };
        if row.ticks {
            let toggle = choose.clone();
            let tick = crate::widgets::controls::render_tick_box(SharedString::from(format!("{}-{i}-box", row.id)), chosen, enabled, theme, cx, move |this, _next, _w, cx| toggle(this, cx));
            line = line.child(
                div()
                    .id((row.id, i))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when_some(help, |d, h| d.tooltip(crate::tooltip::tip(h, theme)))
                    .when(enabled, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, _w, cx| choose(this, cx))))
                    .when(!enabled, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
                    .when(boxed, |d| d.child(crate::focus::focus_box(theme.paper, 3.0, 2.0)))
                    .child(tick)
                    .child(div().font(word_font.clone()).text_size(px(word_size)).text_color(if chosen { theme.paper } else { theme.label }).child(title)),
            );
            continue;
        }
        line = line.child(
            div()
                .id((row.id, i))
                .flex()
                .flex_col()
                .when_some(help, |d, h| d.tooltip(crate::tooltip::tip(h, theme)))
                .when(enabled, |d| d.cursor_pointer())
                .when(!enabled, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
                .when(enabled, |d| d.on_click(cx.listener(move |this, _, _w, cx| choose(this, cx))))
                .relative()
                .pb(px(2.0))
                // Under the word, so Light Table's highlighter doesn't cover it.
                .when(chosen, |d| d.child(crate::crop_view::pencil_underline(theme, 5.0, 1.0)))
                .when(boxed, |d| d.child(crate::focus::focus_box(theme.paper, 3.0, 1.0)))
                .child(div().font(word_font.clone()).text_size(px(word_size)).text_color(if chosen { theme.paper } else { theme.dim }).hover(|s| s.text_color(theme.label)).child(title)),
        );
    }
    if let Some(extra) = extra {
        line = line.child(extra);
    }
    let help = negs_app::help::sheet(row.id);
    div()
        .flex()
        .items_start()
        .gap(px(12.0))
        .py(px(5.0))
        .child(
            div()
                .id(SharedString::from(format!("{}-label", row.id)))
                .w(px(96.0))
                .flex_shrink_0()
                .pt(px(3.0))
                .font(theme.ui_font(gpui::FontWeight::NORMAL))
                .text_size(px(12.0))
                .text_color(theme.label)
                .when_some(help, |d, h| d.tooltip(crate::tooltip::tip(h, theme)))
                .child(row.label),
        )
        .child(line)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefs() -> Preferences {
        Preferences::default()
    }

    #[test]
    fn choices_round_trip_through_the_preferences() {
        let mut p = prefs();
        let mut c = Choices::from_prefs(&p);
        c.format = OutputFormat::Tiff;
        c.set_depth(16);
        c.space = PROPHOTO;
        c.edge = Edge::Long;
        c.pixels = 3000;
        c.engine = ExportEngine::Reference;
        c.quality = 80;
        c.store(&mut p, &Job::Export, Some(PathBuf::from("/tmp")));
        assert_eq!(p.output_format, "tiff");
        assert_eq!(p.tiff_bit_depth, 16);
        assert_eq!(p.color_space, "ProPhoto RGB");
        assert_eq!((p.export_edge.as_str(), p.export_edge_pixels), ("long", 3000));
        assert_eq!(p.export_engine, "reference");
        assert_eq!(p.last_save_folder, Some(PathBuf::from("/tmp")));
        assert_eq!(Choices::from_prefs(&p), c);
    }

    #[test]
    fn save_preview_keeps_the_engine_and_the_batch_its_naming() {
        let mut p = prefs();
        let before = p.export_engine.clone();
        let mut c = Choices::from_prefs(&p);
        c.engine = if before == "fast" { ExportEngine::Reference } else { ExportEngine::Fast };
        c.naming = Naming::Custom;
        c.store(&mut p, &Job::Preview, None);
        assert_eq!(p.export_engine, before);
        assert_ne!(p.batch_naming, "custom");
        c.store(&mut p, &Job::Batch { targets: vec![], first: Default::default() }, None);
        assert_eq!(p.batch_naming, "custom");
    }

    #[test]
    fn jpeg_is_eight_bits_and_prophoto_needs_sixteen() {
        let mut c = Choices::from_prefs(&prefs());
        c.format = OutputFormat::Png;
        c.set_depth(8);
        c.space = PROPHOTO;
        assert!(!c.space_enabled(PROPHOTO));
        assert_eq!(c.settings().color_space, negs_app::inspector_view::output::PROPHOTO_FALLBACK);
        c.set_depth(16);
        assert_eq!(c.settings(), SaveSettings { bit_depth: 16, color_space: PROPHOTO, jpeg_quality: c.quality, heic_lossless: false });
        c.format = OutputFormat::Heic;
        c.set_depth(10);
        assert!(c.space_enabled(PROPHOTO));
        assert_eq!(c.settings(), SaveSettings { bit_depth: 10, color_space: PROPHOTO, jpeg_quality: c.heic_quality, heic_lossless: false });
        c.heic_lossless = true;
        assert!(c.settings().heic_lossless);
        c.set_depth(8);
        assert!(!c.space_enabled(PROPHOTO));
        c.heic_lossless = false;
        c.format = OutputFormat::Jpeg;
        assert_eq!(c.depth(), 8);
        c.format = OutputFormat::Png;
        assert_eq!(c.depth(), 16, "PNG remembers its own depth");
    }

    #[test]
    fn the_typed_extension_picks_the_format() {
        assert_eq!(destination(PathBuf::from("/a/b.JPEG"), OutputFormat::Png), (PathBuf::from("/a/b.JPEG"), OutputFormat::Jpeg));
        assert_eq!(destination(PathBuf::from("/a/b.HEIF"), OutputFormat::Png), (PathBuf::from("/a/b.HEIF"), OutputFormat::Heic));
        assert_eq!(destination(PathBuf::from("/a/b"), OutputFormat::Heic), (PathBuf::from("/a/b.heic"), OutputFormat::Heic));
        assert_eq!(destination(PathBuf::from("/a/b.tif"), OutputFormat::Png).1, OutputFormat::Tiff);
        assert_eq!(destination(PathBuf::from("/a/b"), OutputFormat::Tiff), (PathBuf::from("/a/b.tif"), OutputFormat::Tiff));
        assert_eq!(destination(PathBuf::from("/a/b.v2"), OutputFormat::Png), (PathBuf::from("/a/b.v2.png"), OutputFormat::Png));
    }

    #[test]
    fn messages_follow_the_choices() {
        let mut c = Choices::from_prefs(&prefs());
        c.space = 0;
        c.edge = Edge::Full;
        c.engine = ExportEngine::Fast;
        assert_eq!(c.message(&Job::Export, " Crops the photograph.", "sRGB"), "Looks the same as Reference, in a fraction of the time. Crops the photograph.");
        assert_eq!(c.message(&Job::Preview, "", "sRGB"), "Saves the preview as shown.");
        c.edge = Edge::Long;
        c.pixels = 2048;
        assert!(c.message(&Job::Export, "", "sRGB").ends_with(" Fits 2048 px on the long edge."));
        let batch = Job::Batch { targets: vec![], first: ("DSC_1".into(), "kodak_gold_200".into()) };
        assert!(c.message(&batch, "", "sRGB").starts_with("Each of the 0 photographs"));
        assert_eq!(batch.title(), "Export 0 Photographs");
    }

    #[test]
    fn the_example_shows_the_naming() {
        let mut c = Choices::from_prefs(&prefs());
        c.format = OutputFormat::Jpeg;
        let first = ("DSC_1".to_string(), "kodak_gold_200".to_string());
        c.naming = Naming::NameFilm;
        assert_eq!(c.example(&first), "For example: DSC_1_kodak_gold_200.jpg");
        c.naming = Naming::Name;
        assert_eq!(c.example(&first), "For example: DSC_1.jpg");
        c.naming = Naming::Custom;
        c.custom = "{film}-{name}".into();
        assert_eq!(c.example(&first), "For example: kodak_gold_200-DSC_1.jpg");
    }

    #[test]
    fn the_sheet_card_has_the_mockups_rows_and_remembers_them() {
        let mut p = prefs();
        let c = Choices::from_prefs(&p);
        let job = Job::Sheet { targets: vec![], rejects: 0 };
        let rows = rows(&job, &c);
        let labels: Vec<_> = rows.iter().map(|r| r.label).collect();
        assert_eq!(labels, ["Paper", "Frames", "Around film", "Upright", "Format", "Include"]);
        let include: Vec<_> = rows[5].words.iter().map(|w| (w.title.as_str(), w.chosen)).collect();
        assert_eq!(include, [("Rejected photographs", true), ("Pick boxes and reject crosses", true), ("Stars", true), ("File names along the film", true)]);
        // Every row and every word that needs one has a tooltip.
        for row in &rows {
            assert!(negs_app::help::sheet(row.id).is_some(), "{}", row.id);
        }
        for w in rows[1].words.iter().chain(&rows[5].words) {
            assert!(negs_app::help::sheet(&w.id).is_some(), "{}", w.id);
        }
        assert_eq!((job.title().as_str(), job.button()), ("Export Contact Sheet", "Save…"));

        let mut c = c;
        (rows[0].words[1].pick)(&mut c);
        (rows[5].words[2].pick)(&mut c);
        assert_eq!((c.sheet.paper, c.sheet.stars), (negs_sheet::Paper::Letter, false));
        let before = p.output_format.clone();
        c.store(&mut p, &job, Some(PathBuf::from("/tmp/sheets")));
        assert_eq!(p.contact_sheet, c.sheet);
        assert_eq!(p.output_format, before, "a sheet leaves Export's choices be");
        assert_eq!(p.last_save_folder, Some(PathBuf::from("/tmp/sheets")));
        assert_eq!(Choices::from_prefs(&p).sheet, c.sheet);
    }

    #[test]
    fn the_keyboard_walks_rows_and_tick_boxes_and_wraps() {
        let c = Choices::from_prefs(&prefs());
        let rows = rows(&Job::Sheet { targets: vec![], rejects: 0 }, &c);
        let mut focus = None;
        let mut seen = vec![];
        for _ in 0..10 {
            focus = step_focus(focus, &rows, false);
            seen.push(focus.unwrap());
        }
        // Five rows of words, four tick boxes, then round again.
        assert_eq!(&seen[..9], [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (5, 0), (5, 1), (5, 2), (5, 3)]);
        assert_eq!(seen[9], (0, 0));
        assert_eq!(step_focus(None, &rows, true), Some((5, 3)));
        assert_eq!(step_focus(Some((0, 0)), &rows, true), Some((5, 3)));
        assert_eq!((neighbour(&rows[0], true), neighbour(&rows[0], false)), (Some(1), None));
        // Export's rows too: a disabled bit depth (JPEG) is no stop.
        let jpeg = Choices { format: OutputFormat::Jpeg, ..c.clone() };
        let export = super::rows(&Job::Export, &jpeg);
        let depth = export.iter().position(|r| r.id == "export-depth").unwrap();
        let mut f = None;
        for _ in 0..export.len() {
            f = step_focus(f, &export, false);
            assert_ne!(f.map(|f| f.0), Some(depth), "JPEG has no bit depth to choose");
        }
    }

    #[test]
    fn the_sheets_file_gets_its_formats_extension() {
        use negs_sheet::Format;
        assert_eq!(sheet_destination(PathBuf::from("/t/Roll.pdf"), Format::Pdf), PathBuf::from("/t/Roll.pdf"));
        assert_eq!(sheet_destination(PathBuf::from("/t/Roll"), Format::Pdf), PathBuf::from("/t/Roll.pdf"));
        assert_eq!(sheet_destination(PathBuf::from("/t/Roll.v2"), Format::Jpeg), PathBuf::from("/t/Roll.v2.jpg"));
        assert_eq!(sheet_destination(PathBuf::from("/t/Roll.JPEG"), Format::Jpeg), PathBuf::from("/t/Roll.JPEG"));
    }

    #[test]
    fn free_name_keeps_a_free_one_and_numbers_a_taken_one() {
        let dir = std::env::temp_dir().join(format!("negs-export-free-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "DSC_1_x.jpg"), "DSC_1_x.jpg");
        std::fs::write(dir.join("DSC_1_x.jpg"), b"").unwrap();
        assert_eq!(free_name(&dir, "DSC_1_x.jpg"), "DSC_1_x 2.jpg");
        std::fs::write(dir.join("DSC_1_x 2.jpg"), b"").unwrap();
        assert_eq!(free_name(&dir, "DSC_1_x.jpg"), "DSC_1_x 3.jpg");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn existing_notice_words_cover_today_yesterday_older_and_unknown() {
        const DEC_17: i64 = 1_797_465_600;
        const DEC_25: i64 = DEC_17 + 8 * 86_400;
        let now = DEC_25 + 10 * 3600 + 15 * 60;
        let today = DEC_25 + 9 * 3600 + 5 * 60;
        let yesterday = DEC_25 - 86_400 + 18 * 3600 + 42 * 60;
        let older = DEC_17 + 14 * 3600 + 30 * 60;

        assert_eq!(
            existing_notice_words("DSC_1_x.jpg", "Trip", "DSC_1_x 2.jpg", Some(today), now),
            "DSC_1_x.jpg is already in “Trip” (today, 09:05). This one will be named DSC_1_x 2.jpg."
        );
        assert_eq!(
            existing_notice_words("DSC_1_x.jpg", "Trip", "DSC_1_x 2.jpg", Some(yesterday), now),
            "DSC_1_x.jpg is already in “Trip” (yesterday, 18:42). This one will be named DSC_1_x 2.jpg."
        );
        assert_eq!(
            existing_notice_words("DSC_1_x.jpg", "Trip", "DSC_1_x 2.jpg", Some(older), now),
            "DSC_1_x.jpg is already in “Trip” (17 December 2026). This one will be named DSC_1_x 2.jpg."
        );
        assert_eq!(
            existing_notice_words("DSC_1_x.jpg", "Trip", "DSC_1_x 2.jpg", None, now),
            "DSC_1_x.jpg is already in “Trip”. This one will be named DSC_1_x 2.jpg."
        );
        // Across midnight: ten minutes apart, still yesterday by local calendar day.
        assert_eq!(when_words(DEC_25 - 5 * 60, DEC_25 + 5 * 60).as_deref(), Some("yesterday, 23:55"));
    }

    #[test]
    fn photographs_without_a_film_are_counted_out() {
        assert_eq!(left_out_words(0, 12), None);
        assert_eq!(left_out_words(1, 2).unwrap(), "1 of the 3 has no film yet and stays out.");
        assert_eq!(left_out_words(10, 2).unwrap(), "10 of the 12 have no film yet and stay out.");
    }

    #[test]
    fn existing_notice_follows_format_and_stays_quiet_when_free() {
        let root = std::env::temp_dir().join(format!("negs-export-notice-{}", std::process::id()));
        let dir = root.join("Trip");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();
        let now = negs_app::photo_date::local_ms(std::time::SystemTime::now()).div_euclid(1000);
        let default = |format: OutputFormat| format!("DSC_1_x.{}", format.extension());

        assert_eq!(existing_notice(&Job::Export, &dir, &default(OutputFormat::Jpeg), now), None);
        assert_eq!(existing_notice(&Job::Preview, &dir, &default(OutputFormat::Jpeg), now), None);

        std::fs::write(dir.join("DSC_1_x.jpg"), b"").unwrap();
        let notice = existing_notice(&Job::Export, &dir, &default(OutputFormat::Jpeg), now).unwrap();
        assert!(notice.starts_with("DSC_1_x.jpg is already in “Trip” (today, "), "{notice}");
        assert!(notice.ends_with("). This one will be named DSC_1_x 2.jpg."), "{notice}");
        assert!(existing_notice(&Job::Preview, &dir, &default(OutputFormat::Jpeg), now).is_some());

        // Switching to a format whose name is free clears the notice; one with two taken gives 3.
        assert_eq!(existing_notice(&Job::Export, &dir, &default(OutputFormat::Png), now), None);
        std::fs::write(dir.join("DSC_1_x.tif"), b"").unwrap();
        std::fs::write(dir.join("DSC_1_x 2.tif"), b"").unwrap();
        let tiff = existing_notice(&Job::Export, &dir, &default(OutputFormat::Tiff), now).unwrap();
        assert!(tiff.starts_with("DSC_1_x.tif is already in “Trip” (today, "), "{tiff}");
        assert!(tiff.ends_with("). This one will be named DSC_1_x 3.tif."), "{tiff}");

        // Batch and contact-sheet jobs don't show the single-file notice.
        let batch = Job::Batch { targets: vec![], first: Default::default() };
        let sheet = Job::Sheet { targets: vec![], rejects: 0 };
        assert_eq!(existing_notice(&batch, &dir, &default(OutputFormat::Jpeg), now), None);
        assert_eq!(existing_notice(&sheet, &dir, &default(OutputFormat::Jpeg), now), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn appended_extension_numbers_existing_files_without_touching_confirmed_ones() {
        let taken = |p: &Path| ["/a/b.jpg", "/a/b 2.jpg", "/a/b.JPEG", "/a/b.v2.png"].iter().any(|t| p == Path::new(t));
        // Confirmed in the dialog as-is: keep the exact path so Replace still works.
        assert_eq!(destination_free(PathBuf::from("/a/b.jpg"), OutputFormat::Jpeg, taken), (PathBuf::from("/a/b.jpg"), OutputFormat::Jpeg));
        assert_eq!(destination_free(PathBuf::from("/a/b.JPEG"), OutputFormat::Png, taken), (PathBuf::from("/a/b.JPEG"), OutputFormat::Jpeg));
        // Extension appended after the dialog: free stays as appended, taken is numbered.
        assert_eq!(destination_free(PathBuf::from("/a/free"), OutputFormat::Jpeg, taken), (PathBuf::from("/a/free.jpg"), OutputFormat::Jpeg));
        assert_eq!(destination_free(PathBuf::from("/a/b"), OutputFormat::Jpeg, taken), (PathBuf::from("/a/b 3.jpg"), OutputFormat::Jpeg));
        assert_eq!(destination_free(PathBuf::from("/a/b.v2"), OutputFormat::Png, taken), (PathBuf::from("/a/b.v2 2.png"), OutputFormat::Png));
    }
}
