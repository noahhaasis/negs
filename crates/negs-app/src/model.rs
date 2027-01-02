//! The editor's state and behaviour, a port of `EditorModel.swift`: the edit,
//! undo, rendering one request at a time, opening, cropping, Show Original,
//! saving and exporting. It runs on the UI thread and owns no windows; it
//! marks what changed in `dirty`, and the UI redraws those parts.

use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};

use crate::border::{BorderColor, BorderSettings, BorderStyle};
use crate::crop::{CropSession, CropSettings, Size};
use crate::engine::{self, EngineClient, EnginePaths, ExportEngine, ExportHandle, ExportRequest};
use crate::histogram::{Histogram, Waveform};
use crate::inspector_view;
use crate::json;
use crate::picture::Picture;
use crate::preset_link;
use crate::preset_sheet::{PresetSheet, SheetInfo};
use crate::presets::{self, PresetFile, Status as PresetStatus};
use crate::previews::{self, Previews, Target};
use crate::session::{CatalogCache, EditorSession, Preferences};
use crate::rendered_preview::{self, Frame, RenderedPreviewCache};
use spektrafilm_io::frame_buffer::FrameBuffer;
use crate::state::{self, EditState, Stock};
use crate::tone_graph::{self, Controls, Curve, FilmHistogram};
use spektrafilm_io::image_size::PHOTO_LONG_SIDE_RANGE;
use crate::host;
// The export's choices the inspector shows; pure, so they live with it.
pub use crate::inspector_view::output::{BorderWidth, COLOR_SPACES, OutputFormat, PROPHOTO, QUALITY_RANGE, percent};
#[cfg(test)]
use crate::inspector_view::output::PROPHOTO_FALLBACK;
#[cfg(test)]
static BRIGHTNESS_SOLVE_PANIC_ONCE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// The library: sidecars, ratings, flags and per-photograph edits.
mod ahead;
mod batch;
mod camera_picture;
mod first_view;
pub mod lens;
mod library;
pub mod lightroom;
pub mod library_map;
mod plugin;
mod recycle_bin;
mod transfer;
pub use camera_picture::NO_FILM;
pub use library::Shelf;
pub use library_map::{LibraryKey, LibraryPreferences, Step};

pub mod dirty {
    pub const CANVAS: u32 = 1;
    pub const INSPECTOR: u32 = 1 << 1;
    pub const STRUCTURE: u32 = 1 << 2;
    pub const CHROME: u32 = 1 << 3;
    pub const STATUS: u32 = 1 << 4;
    pub const HISTOGRAM: u32 = 1 << 5;
    pub const STRIP: u32 = 1 << 6;
    pub const ERROR: u32 = 1 << 7;
    pub const ZOOM: u32 = 1 << 8;
    pub const CROP: u32 = 1 << 9;
    pub const LAYOUT: u32 = 1 << 10;
    pub const PRESETS: u32 = 1 << 11;
    /// A preview tile changed, or what they should show may have.
    pub const PREVIEWS: u32 = 1 << 12;
    /// The tone graph's curve or film histogram arrived.
    pub const TONE_GRAPH: u32 = 1 << 13;
    /// The tray opened, closed, or what it shows changed.
    pub const TRAY: u32 = 1 << 14;
    /// What Compare shows changed.
    pub const COMPARE: u32 = 1 << 15;
    pub const ALL: u32 = u32::MAX;
}

pub const RAW_EXTENSIONS: &[&str] = &[
    "dng", "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "ptx", "srw", "x3f", "iiq", "3fr", "ari",
    "bay", "crw", "dcr", "drf", "erf", "fff", "k25", "kdc", "mef", "mos", "mrw", "rwl",
];
pub const IMAGE_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff"];

pub fn is_raw(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| RAW_EXTENSIONS.contains(&e.to_lowercase().as_str()))
}

pub fn is_photo(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .is_some_and(|e| RAW_EXTENSIONS.contains(&e.as_str()) || IMAGE_EXTENSIONS.contains(&e.as_str()))
}

pub fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// How a save encodes the file: bits per channel, colour space and JPEG
/// quality. The colour space is the one the file is in; ProPhoto RGB at
/// 8 bits is already replaced by Adobe RGB (`effective_space`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveSettings {
    pub bit_depth: u32,
    pub color_space: usize,
    pub jpeg_quality: u32,
}

impl SaveSettings {
    /// The colour space a save with `bit_depth` uses when `chosen` was picked.
    pub fn effective_space(chosen: usize, bit_depth: u32) -> usize {
        crate::inspector_view::output::effective_space(chosen, bit_depth)
    }
    pub fn space_name(self) -> &'static str {
        COLOR_SPACES[self.color_space.min(COLOR_SPACES.len() - 1)]
    }
    pub fn is_srgb(self) -> bool {
        self.color_space == 0
    }
    /// The `save_options` of a save command.
    pub fn json(self) -> Value {
        json!({"jpeg_quality": self.jpeg_quality, "bit_depth": self.bit_depth, "color_space": self.space_name()})
    }
    pub fn arguments(self) -> Vec<String> {
        vec![
            "--jpeg-quality".into(), self.jpeg_quality.to_string(),
            "--bit-depth".into(), self.bit_depth.to_string(),
            "--color-space".into(), self.space_name().into(),
        ]
    }
    /// For the save dialog's message; None for sRGB in an sRGB preview. The
    /// preview develops in `preview_space`; afterwards it follows this save.
    pub fn summary(self, export: bool, preview_space: &str) -> Option<String> {
        let space = self.space_name();
        let follows = if space == preview_space { String::new() } else { format!("; the preview then shows {space}") };
        if export {
            return (!self.is_srgb() || !follows.is_empty()).then(|| format!("Develops in {space} and embeds its profile{follows}"));
        }
        if space == preview_space {
            return (!self.is_srgb()).then(|| format!("Keeps the preview's {space} colours and embeds its profile"));
        }
        Some(format!("Converts the {preview_space} preview to {space}, clipping colours outside the smaller space{follows}"))
    }
}

/// The size a save or export is fitted to, like `Fit` in
/// `spektrafilm-io::resize`: full size, or a number of pixels on the long or
/// short edge of the finished file, border included. Never enlarged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExportSize {
    pub edge: Edge,
    pub pixels: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Full,
    Long,
    Short,
}

impl Edge {
    pub const ALL: [Edge; 3] = [Edge::Full, Edge::Long, Edge::Short];
    pub fn title(self) -> &'static str {
        match self {
            Edge::Full => "Full Size",
            Edge::Long => "Long Edge",
            Edge::Short => "Short Edge",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Edge::Full => "full",
            Edge::Long => "long",
            Edge::Short => "short",
        }
    }
    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|e| e.key() == key).unwrap_or(Edge::Full)
    }
}

pub const PIXEL_RANGE: (u32, u32) = (16, 65_535);

impl ExportSize {
    pub const FULL: ExportSize = ExportSize { edge: Edge::Full, pixels: 2048 };

    /// The `fit` of a save command; None at full size.
    pub fn json(self) -> Option<Value> {
        match self.edge {
            Edge::Full => None,
            Edge::Long => Some(json!({"long_edge": self.pixels})),
            Edge::Short => Some(json!({"short_edge": self.pixels})),
        }
    }
    pub fn arguments(self) -> Vec<String> {
        match self.edge {
            Edge::Full => vec![],
            Edge::Long => vec!["--long-edge".into(), self.pixels.to_string()],
            Edge::Short => vec!["--short-edge".into(), self.pixels.to_string()],
        }
    }
    /// For the save dialog's message; None at full size.
    pub fn summary(self) -> Option<String> {
        (self.edge != Edge::Full).then(|| format!("Fits {} px on the {} edge", self.pixels, if self.edge == Edge::Long { "long" } else { "short" }))
    }
}

/// One undo step: the state to restore, or a library action, and the
/// action's name.
struct UndoStack {
    undo: Vec<(Step, Cow<'static, str>)>,
    redo: Vec<(Step, Cow<'static, str>)>,
}

/// What a finished render brings back to the UI thread.
pub struct Rendered {
    pub id: u64,
    pub revision: u64,
    pub generation: u64,
    pub interactive: bool,
    pub result: Value,
    pub picture: Picture,
    pub cached: Option<(String, Frame)>,
    /// The pixels again, for Compare's side of the open photograph, when
    /// `cached` hasn't got them: a frame rendered while a slider moves.
    pub live: Option<Vec<u8>>,
}

/// What kind of frame the canvas shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    /// A render of the photograph at its preview size (export size unless limited).
    Settled,
    /// A canvas-size render while a slider or handle moves.
    Drag,
    /// A canvas-size render of a discrete edit, ahead of its settled frame
    /// (ticket 28, `RenderStep::Quick`).
    Quick,
    /// The previous launch's frame from the rendered-preview cache.
    Cached,
}

impl FrameKind {
    pub fn name(self) -> &'static str {
        match self {
            FrameKind::Settled => "settled",
            FrameKind::Drag => "drag",
            FrameKind::Quick => "quick",
            FrameKind::Cached => "cached",
        }
    }
}

/// What a render develops (the Mac's `RenderStep`): the settled frame (export
/// size, or the 12 MP limit), or as many pixels as the canvas shows (its
/// screen pixels per photo pixel), while a slider moves (`Drag`) or ahead of
/// the settled frame of a discrete edit (`Quick`). Decided when the render
/// starts (`render_step`) and carried to `render_finished`: only a drag
/// frame re-renders on release, and a quick frame settles only through
/// `settle_quick_frame`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenderStep {
    Settled,
    Drag(f64),
    Quick(f64),
}

impl RenderStep {
    pub fn kind(self) -> FrameKind {
        match self {
            RenderStep::Settled => FrameKind::Settled,
            RenderStep::Drag(_) => FrameKind::Drag,
            RenderStep::Quick(_) => FrameKind::Quick,
        }
    }
    pub fn interactive_scale(self) -> Option<f64> {
        match self {
            RenderStep::Settled => None,
            RenderStep::Drag(scale) | RenderStep::Quick(scale) => Some(scale),
        }
    }
}

/// A quick frame only pays when the settled render takes a while (about
/// 50 ms per megapixel on the GPU here, so ~230 ms at the minimum) and the
/// canvas shows at most half of its pixels.
pub const QUICK_FRAME_MIN_PIXELS: f64 = 4.5e6;
pub const QUICK_FRAME_MAX_PIXEL_FRACTION: f64 = 0.5;

/// The render step (the Mac's `renderStep`). `screen_scale` is the canvas's
/// physical screen pixels per photo pixel (`screen_pixels_per_photo_pixel`),
/// `frame_pixels` the photo frame (`image_size`), `has_frame` a developed
/// frame of this photograph on screen (not the restored launch frame, not
/// the placeholder), `quick_done` this edit's quick frame done (or a slider
/// let go), `reuses_output` the helper can answer from its kept output (a
/// post-only edit, which a quick frame would make a full render).
pub fn render_step(interacting: bool, screen_scale: Option<f64>, frame_pixels: f64, has_frame: bool, quick_done: bool, reuses_output: bool) -> RenderStep {
    let scale = screen_scale.filter(|&s| s > 0.0 && s < 1.0);
    if interacting {
        return scale.map_or(RenderStep::Settled, RenderStep::Drag);
    }
    match scale {
        Some(scale)
            if has_frame
                && !quick_done
                && !reuses_output
                && frame_pixels >= QUICK_FRAME_MIN_PIXELS
                && scale * scale <= QUICK_FRAME_MAX_PIXEL_FRACTION =>
        {
            RenderStep::Quick(scale)
        }
        _ => RenderStep::Settled,
    }
}

/// The parts of a render request the helper's reuse of its kept output
/// depends on (the Mac's `reuseKey`): all of it but the preview's path and
/// the post adjustments, which the helper applies to the kept output.
pub fn reuse_key(command: &Value) -> Value {
    let mut key = command.clone();
    if let Some(object) = key.as_object_mut() {
        object.remove("preview_path");
    }
    if key["params"].is_object() {
        key["params"]["post"] = Value::Null;
        key["params"]["vignette"] = Value::Null;
    }
    key
}

/// A frame that `render_finished` accepted but doesn't show yet: its
/// brightness match is pending, so it may be at the old exposure. Shown once
/// the match leaves the render as it is (`release_held`); any edit drops it.
/// Any kind of frame but a drag frame can be held.
pub struct Held {
    pub revision: u64,
    pub generation: u64,
    pub kind: FrameKind,
    pub rendered: Rendered,
}

/// What waits for a pending brightness match (`Model::settle_outputs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Save,
    Export,
}

impl Output {
    fn verb(self) -> &'static str {
        match self {
            Output::Save => "save",
            Output::Export => "export",
        }
    }
}

/// How long a waiting Save or Export gives a match with nothing running
/// before it gives up, and how often it looks again meanwhile.
const OUTPUT_PATIENCE: Duration = Duration::from_secs(30);

/// Which render the shown image came from: the helper's request id, the
/// edit and photograph it was asked for, and its kind. Only the timing trace
/// (`crate::trace`) and the tests read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameTag {
    pub request: u64,
    pub revision: u64,
    pub generation: u64,
    pub kind: FrameKind,
}

/// A render request as the model sent it, for the lifecycle tests.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq)]
pub struct RenderRequest {
    pub kind: FrameKind,
    pub revision: u64,
    pub generation: u64,
    pub interactive_scale: Option<f64>,
}

/// A settled develop's pixels, for `edited_store::renders` and the open
/// photograph's thumbnail.
struct KeptDevelop {
    /// The `Picture::id` it was shown as: newer pictures have higher ones.
    picture: u64,
    pixels: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    photo: (f64, f64),
    space: String,
    revision: u64,
    generation: u64,
}

/// The open photograph's thumbnail, filed from its settled preview as it's
/// left (`saveOpenThumbnail`): composed and saved off the UI thread, then
/// shown in the strip and grid at once.
pub struct OpenThumbnail {
    item: negs_library::Item,
    pixels: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    wide: bool,
    crop: CropSettings,
    finish: crate::thumb_compose::Finish,
    key: String,
    loose: Option<String>,
}

impl OpenThumbnail {
    fn file(self) {
        std::thread::spawn(move || {
            let store = crate::edited_store::thumbnails();
            if store.contains(&self.key) {
                return;
            }
            let long = crate::sheet_rules::EDITED_LONG_SIDE;
            let Some(image) = crate::thumb_compose::from_preview(&self.pixels, self.width, self.height, self.wide, &self.crop, &self.finish, long) else { return };
            let (w, h) = image.dimensions();
            let Some(jpeg) = crate::edited_store::jpeg(image.as_raw(), w, h, long) else { return };
            if store.save(&jpeg, &self.key, self.loose.as_deref()).is_err() {
                return;
            }
            let Some((bgra, w, h)) = crate::edited_store::decode(&jpeg) else { return };
            crate::trace::event("thumbnail_filed", || json!({"key": self.key, "width": w, "height": h}));
            let key = self.key;
            host::thumbnail_filed(self.item, key, bgra, w, h);
            host::post(|model| model.dirty |= dirty::STRIP);
        });
    }
}

impl KeptDevelop {
    /// Writes it, 2560 px on its long side at most (off the UI thread),
    /// and points `loose` at it, so it still stands in after an update.
    fn save(self, key: &str, loose: Option<&str>) {
        let _ = self.file(key, loose);
    }

    /// `save`, giving the JPEG as filed.
    fn file(&self, key: &str, loose: Option<&str>) -> Option<Vec<u8>> {
        let jpeg = crate::edited_store::jpeg(&self.pixels, self.width, self.height, crate::sheet_rules::RENDER_LONG_SIDE)?;
        let file = crate::edited_store::render_file(jpeg, self.photo, &self.space);
        let _ = crate::edited_store::renders().save(&file, key, loose);
        Some(file)
    }

    /// It as the canvas shows it when its photograph opens.
    fn screen(&self) -> ahead::Screen {
        let picture = Picture::new(self.pixels.to_vec(), self.width, self.height).in_display_space(&self.space);
        ahead::Screen { picture, size: Size::new(self.photo.0, self.photo.1) }
    }

    /// The kept develop filed as `key`, else the last one kept for the same
    /// edits under an older engine (`previousKey`), as the canvas's stand-in.
    fn load(key: &str, loose: Option<&str>) -> Option<(Picture, Size)> {
        let (rgba, pw, ph, space, size) = Self::pixels(key, loose)?;
        Some((Picture::new(rgba, pw, ph).in_display_space(&space), size))
    }

    /// `load`'s RGBA pixels, kept on the CPU, with their display space and
    /// the photograph's size (Compare's stand-in).
    fn pixels(key: &str, loose: Option<&str>) -> Option<(Vec<u8>, u32, u32, String, Size)> {
        let store = crate::edited_store::renders();
        let key = if store.contains(key) { key.to_string() } else { store.previous(loose?)? };
        let key = key.as_str();
        let file = std::fs::read(store.path(key)).ok()?;
        let pixels = Self::read(&file)?;
        store.touch(key);
        Some(pixels)
    }

    /// The pixels of a kept develop's file.
    fn read(file: &[u8]) -> Option<(Vec<u8>, u32, u32, String, Size)> {
        let ((w, h), space) = crate::edited_store::render_trailer(file)?;
        let (mut rgba, pw, ph) = crate::edited_store::decode(file)?;
        for p in rgba.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        Some((rgba, pw, ph, space, Size::new(w, h)))
    }
}

/// The developed thumbnail filed as `key`, else the last one filed for the
/// same edits under an older engine, as the canvas's stand-in.
fn stand_in(key: &str, loose: Option<&str>) -> Option<Picture> {
    let (rgba, w, h) = stand_in_pixels(key, loose)?;
    Some(Picture::new(rgba, w, h))
}

/// `stand_in`'s RGBA pixels, kept on the CPU (Compare's stand-in).
fn stand_in_pixels(key: &str, loose: Option<&str>) -> Option<(Vec<u8>, u32, u32)> {
    let store = crate::edited_store::thumbnails();
    let key = if store.contains(key) { key.to_string() } else { store.previous(loose?)? };
    let file = std::fs::read(store.path(&key)).ok()?;
    let (mut rgba, w, h) = crate::edited_store::decode(&file)?;
    for p in rgba.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Some((rgba, w, h))
}

pub struct Model {
    pub state: EditState,
    pub defaults: Value,
    /// The catalog's `nullable_paths`: where a saved null is a value.
    nullable_paths: Vec<String>,
    catalog: Value,
    pub stocks: Vec<Stock>,
    /// The catalog's camera colour filters, in its order.
    pub color_filters: Vec<state::ColorFilter>,
    /// The filter the Color Filter switch puts back once it took it off.
    pub last_color_filter: String,
    pub source: Option<PathBuf>,
    /// The developed preview. None until the first render of `source` completes.
    pub image: Option<Picture>,
    /// The unprocessed photograph, shown while the first render develops.
    pub placeholder: Option<Picture>,
    /// The camera's picture a photograph without a film showed, and the size
    /// it's laid out at: back at once when its film is taken back.
    camera_picture: Option<(Picture, Size)>,
    /// The photograph whose camera picture was read whole (`source_generation`).
    sharpened: Option<u64>,
    /// The photograph the helper decoded last for its films' tiles.
    decoded: Option<u64>,
    /// The photograph's developed thumbnail, shown as it opens until the
    /// kept develop or the camera's preview is read (`standIn`): cropped,
    /// turned and bordered already.
    pub stand_in: Option<Picture>,
    /// `placeholder` is the photograph's develop at screen size, for the
    /// edits it opened with (`model/ahead.rs`).
    placeholder_exact: bool,
    /// Nothing changed the photograph's edits since it opened; the match
    /// solved for it doesn't count.
    as_opened: bool,
    /// When the photograph opened.
    opened: Option<Instant>,
    /// `edited_store::renders`' key for the open photograph as it opened.
    screen_key: Option<String>,
    /// The open photograph isn't developed yet: it's being passed, or its
    /// screen frame is looked at (`hold_develop`). The hold's number, and
    /// when it may end; and the last one's number.
    develop_hold: Option<(u64, Instant)>,
    hold_request: u64,
    /// Reads the camera's preview of a photograph being passed on its
    /// developed thumbnail, once it's stayed on.
    late_placeholder: Option<Box<dyn FnOnce() + Send>>,
    /// The open photograph's quick view from RAW 8 (`model/first_view.rs`):
    /// to be made before anything else of it is, being made, and shown; and
    /// how many were.
    first_view_due: bool,
    first_view: Option<first_view::FirstView>,
    first_view_shown: bool,
    first_view_count: u64,
    /// The Developing tag may show (`ahead::TAG_AFTER`).
    develop_tag: bool,
    /// The photographs next to the open one, developed ahead.
    pub ahead: ahead::Ahead,
    /// The last settled develop's pixels, kept as the photograph is left
    /// (`edited_store::renders`), so it opens on them next time.
    kept: Option<KeptDevelop>,
    /// The undeveloped photograph, shown in place of `image` while held.
    pub original: Option<Picture>,
    pub histogram: Option<Histogram>,
    /// The RGB waveform of the same pixels, across the photograph as shown.
    pub waveform: Option<Waveform>,
    /// The tone graph's curve for the current film, paper and settings, or
    /// the last ones until the next arrives.
    pub tone_curve: Option<Curve>,
    /// The photograph's film exposure, from the last render.
    pub film_histogram: Option<FilmHistogram>,
    /// The developed preview's frame, uncropped, which the canvas lays out:
    /// the working frame, or less with the 12 MP limit.
    pub image_size: Size,
    /// The decoded source and the uncapped frame an export develops, from the
    /// last render; zero before one finishes.
    pub source_size: (u32, u32),
    pub working_size: Size,
    /// The settled preview's linear fraction of the working frame, below 1
    /// when limited or larger than the display proxy. Temporary drag frames
    /// leave this unchanged so the Image Size notice doesn't move the rows.
    pub preview_scale: f64,
    /// Why the last typed Longest side wasn't used.
    pub size_error: Option<String>,
    pub placeholder_size: Size,
    pub is_raw: bool,
    pub ready: bool,
    pub rendering: bool,
    pub preview_current: bool,
    /// The shown preview is out of date, and the update is slow enough to mention.
    pub shows_activity: bool,
    /// The latest edit couldn't be developed; the last good preview stays.
    pub render_failed: bool,
    /// Why, for the canvas's "couldn't be developed" (§4.14), not an alert.
    pub develop_error: Option<String>,
    pub saving: bool,
    /// A Balance Print solve is running.
    pub balancing_print: bool,
    pub exporting: bool,
    pub export_started: Instant,
    pub error: Option<String>,
    /// A message and its explanation, shown together (import failures).
    pub notice: Option<(String, String)>,
    pub status: String,
    pub inspector_visible: bool,
    /// The inspector has a Scan tab, and the film and paper are cards
    /// above the tabs (the GPUI app; `InspectorFacts::scan_tab`).
    pub scan_tab: bool,
    pub fit_image: bool,
    pub zoom_command: u64,
    pub crop_session: Option<CropSession>,
    pub holding_original: bool,
    pub prefs: Preferences,
    pub dirty: u32,
    pub engine: Option<Arc<EngineClient>>,
    paths: Option<EnginePaths>,
    undo: UndoStack,
    export: Option<ExportHandle>,
    revision: u64,
    source_generation: u64,
    /// `source_generation` for the engine's thread and the readers', which
    /// skip what a photograph already left was waiting for.
    open_generation: Arc<std::sync::atomic::AtomicU64>,
    external_preview_cache: plugin::ExternalPreviewCache,
    render_id: u64,
    /// The last render is at export size: saving it gives the same file as a
    /// Fast export, byte for byte.
    render_at_export_size: bool,
    render_on_gpu: bool,
    /// The output colour space of the last render, which a save in the same
    /// space keeps and a Fast export can reuse.
    rendered_space: String,
    /// How the helper read the photograph's colours (`input_colour`).
    pub input_colour: Value,
    /// The last render's RAW carries lens corrections the decoder can apply
    /// (`lens_correction_supported`), which shows the Lens corrections switch.
    pub lens_supported: bool,
    /// The lens those corrections are for, when they come from the lens
    /// database rather than the camera or its decoder.
    pub database_lens: Option<String>,
    pub lens: lens::LensState,
    /// The shown frame was rendered at canvas size while a slider moved;
    /// letting go renders the photograph at export size.
    showing_interactive_frame: bool,
    showing_cached_preview: bool,
    preview_cache: RenderedPreviewCache,
    pending_render: bool,
    activity_timer: bool,
    interaction_start: Option<EditState>,
    /// What the last drag or click that changed the edit left, so a
    /// double-click's reset can undo its first click exactly.
    last_interaction: Option<EditState>,
    closing: bool,
    explicit_open_requested: bool,
    /// The catalog arrived; the session restoration is still loading.
    awaiting_restoration: bool,
    restoration: Option<Result<Option<EditorSession>>>,
    catalog_arrived: bool,
    /// The decoded original, with the `original_key` it was decoded for.
    original_cache: Option<(Value, Picture)>,
    original_loading: bool,
    /// The last decode of the original failed: Compare's side stops saying
    /// Loading original.
    original_failed: bool,
    histogram_request: u64,
    tone_graph_shown: bool,
    /// A curve is being computed; `tone_curve_stale` asks again when it arrives.
    tone_curve_pending: bool,
    tone_curve_stale: bool,
    /// When the app started and when the first developed photograph went on
    /// screen, for the startup report.
    pub first_render_shown: bool,
    pub preset_library: presets::Library,
    /// The Presets folder as last listed, in the user's order.
    pub presets: Vec<PresetFile>,
    /// What the engine made of each listed file, by its identity.
    pub preset_status: HashMap<PresetFile, PresetStatus>,
    /// The New Preset sheet, while it is open.
    pub preset_sheet: Option<PresetSheet>,
    /// A preset the sheet has just added, for the list to scroll to.
    pub preset_added: Option<PathBuf>,
    /// The preset applied last to each photograph, by its file: its tile
    /// has the pencil ring (`appliedPresets`).
    applied_presets: HashMap<PathBuf, PathBuf>,
    /// The presets whose tiles are on screen, by index, with a row read
    /// ahead: only they are developed. None until the pane says.
    visible_presets: Option<std::ops::Range<usize>>,
    /// The film, paper and preset thumbnails.
    pub previews: Previews,
    /// Your negative's requests and what they found (`model/negative.rs`).
    pub negative: negative::Memory,
    /// Compare's two photographs (`model/compare.rs`).
    pub compare: compare::Memory,
    /// Lab › Film format › Custom picked while the value is still a format's,
    /// so the slider stays. Start fresh and Reset Adjustments clear it, as
    /// they do the edits.
    pub custom_film_format: bool,
    /// A brightness solve is with the helper.
    pub matching_brightness: bool,
    /// The solve in flight; an answer for another one is dropped. Shared with
    /// the thread that makes the reference, so a superseded one stops early.
    match_request: Arc<std::sync::atomic::AtomicU64>,
    /// A failed solve that trying again can't change: for the photograph
    /// (no inputs, such as a RAW without a camera preview) or for these match
    /// inputs, with the source generation and the note.
    brightness_failure: Option<(u64, Option<Value>, String)>,
    /// The edit (revision, generation) whose solve couldn't decode the
    /// photograph: its render runs anyway and reports why.
    match_decode_failed: Option<(u64, u64)>,
    /// The reference PNG made for a photograph (generation) at its decoded
    /// size, so another solve on it (a film tried) doesn't read it again.
    match_reference: Option<(u64, (u32, u32), Arc<Vec<u8>>)>,
    /// The match cache's engine stamp for a helper and data folder.
    match_engine: Option<(PathBuf, PathBuf, String)>,
    /// Retouch › Heal (`model/retouch.rs`).
    retouch: retouch::Retouch,
    /// The batch export running or last run (`model/batch.rs`), and its
    /// worker's controls while it runs.
    pub batch: Option<crate::batch::Run>,
    batch_control: Option<std::sync::Arc<batch::Control>>,
    /// Where an unfinished batch is journalled (`batch::Journal::path`).
    pub batch_journal: PathBuf,
    /// The batch popover shows: it clears a finished batch when it closes.
    pub batch_popover_shown: bool,
    /// Open in Lightroom (`model/lightroom.rs`).
    pub lightroom: lightroom::State,
    /// Save or Export waiting for a pending brightness match and its preview,
    /// so they write what the inspector shows: what it is, when it was asked
    /// for, and the action (see `settle_outputs`).
    waiting_output: Option<(Instant, Output, Box<dyn FnOnce(&mut Model)>)>,
    /// A settled frame of the current edit, held while its brightness match
    /// is pending: the canvas goes from the previous frame straight to the
    /// matched one (see `render_finished`).
    held: Option<Held>,
    /// The edit (revision, generation) whose quick frame is done: shown, held
    /// for the brightness match, or failed. Its next render settles. Set by a
    /// quick render of the current edit and by letting go of a slider;
    /// cleared once a settled render of the current edit ran, failed or not,
    /// so a failure doesn't retry (ticket 28).
    quick_step: Option<(u64, u64)>,
    /// The shown frame is the quick frame of this edit.
    quick_frame: Option<(u64, u64)>,
    /// While browsing external profiles, leave the foreground worker free
    /// briefly after presenting a quick preview. Tagged like quick_step.
    deferred_profile: Option<(u64, u64)>,
    /// The helper's kept output when it is a settled render: the epoch of the
    /// helper that made it (`EngineClient::helper_epoch`) and the request's
    /// `reuse_key`. A request with the same key is a post-only edit, which the
    /// helper answers from it in milliseconds, so it gets no quick frame.
    /// Cleared before any render is sent: the helper replaces its output
    /// with each render and keeps none after a failure.
    helper_output: Option<(u64, Value)>,
    /// The render `image` came from; None for no image.
    pub shown_frame: Option<FrameTag>,
    /// The open photograph's folder as a library (`library.rs`).
    pub shelf: Shelf,
    /// Discovered external developer plugins, their catalogs, and workers.
    pub plugins: crate::plugin::PluginManager,
    /// Last-used external developer state per plugin on the open photograph,
    /// so toggling between Film and a plugin preserves edits on both sides.
    remembered_developers: HashMap<String, state::Developer>,
    pending_plugin: Option<(String, u64, u64)>,
    /// Every render request sent, in order (tests only).
    #[cfg(test)]
    pub render_log: Vec<RenderRequest>,
    /// Every frame presented, in order (tests only): each `present`, so a
    /// frame replaced within one task is still seen.
    #[cfg(test)]
    pub frame_log: Vec<FrameTag>,
}

/// What the adjustments column shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Adjustments,
    Presets,
    /// The retouching tools: in hand while it shows (`model/retouch.rs`).
    Retouch,
}

impl Pane {
    fn key(self) -> &'static str {
        match self {
            Pane::Adjustments => "Adjustments",
            Pane::Presets => "Presets",
            Pane::Retouch => "Retouch",
        }
    }
}

/// Files being imported, one engine check at a time.
struct PresetImport {
    sources: VecDeque<PresetSource>,
    /// Dropped between rows: the index to insert the imported presets at.
    position: Option<usize>,
    added: Vec<PathBuf>,
    failures: Vec<String>,
}

/// Where an imported preset comes from.
enum PresetSource {
    File(PathBuf),
    /// What a pasted preset link holds.
    Link { name: String, text: String },
}

impl PresetSource {
    /// What a failure calls it.
    fn label(&self) -> String {
        match self {
            Self::File(path) => file_name(path),
            Self::Link { name, .. } => name.clone(),
        }
    }

    /// Its preset name and bytes, within the size limit.
    fn read(self) -> Result<(String, Vec<u8>)> {
        match self {
            Self::File(path) => {
                let data = presets::read_file(&path)?;
                Ok((presets::name::from_file_name(&path.file_stem().unwrap_or_default().to_string_lossy()), data))
            }
            Self::Link { name, text } => {
                if text.len() as u64 > presets::MAX_FILE_SIZE {
                    bail!("The file is too large to be a preset.");
                }
                Ok((name, text.into_bytes()))
            }
        }
    }
}

impl Model {
    pub fn new(mut prefs: Preferences) -> Self {
        // Each launch starts with both editing panels available, even if they
        // were hidden in the previous session. F6/F7 still toggle them in use.
        prefs.filmstrip_visible = true;
        // Nor does a launch start with a tool in hand.
        if prefs.inspector_pane == Pane::Retouch.key() {
            prefs.inspector_pane = Pane::Adjustments.key().into();
        }
        let lightroom = lightroom::State::remembered(&prefs);
        Self {
            state: EditState::default(),
            defaults: json!({}),
            nullable_paths: vec![],
            catalog: Value::Null,
            stocks: vec![],
            color_filters: vec![],
            last_color_filter: "hoya_y2".into(),
            source: None,
            image: None,
            placeholder: None,
            camera_picture: None,
            sharpened: None,
            decoded: None,
            stand_in: None,
            placeholder_exact: false,
            as_opened: false,
            opened: None,
            screen_key: None,
            develop_hold: None,
            hold_request: 0,
            late_placeholder: None,
            first_view_due: false,
            first_view: None,
            first_view_shown: false,
            first_view_count: 0,
            develop_tag: false,
            ahead: Default::default(),
            kept: None,
            original: None,
            histogram: None,
            waveform: None,
            tone_curve: None,
            film_histogram: None,
            image_size: Size::ZERO,
            source_size: (0, 0),
            working_size: Size::ZERO,
            preview_scale: 1.0,
            size_error: None,
            placeholder_size: Size::ZERO,
            is_raw: false,
            ready: false,
            rendering: false,
            preview_current: false,
            shows_activity: false,
            render_failed: false,
            develop_error: None,
            saving: false,
            balancing_print: false,
            exporting: false,
            export_started: Instant::now(),
            error: None,
            notice: None,
            status: "Starting…".into(),
            inspector_visible: true,
            scan_tab: false,
            fit_image: true,
            zoom_command: 0,
            crop_session: None,
            holding_original: false,
            prefs,
            dirty: dirty::ALL,
            engine: None,
            paths: None,
            undo: UndoStack { undo: vec![], redo: vec![] },
            export: None,
            revision: 0,
            source_generation: 0,
            open_generation: Arc::default(),
            external_preview_cache: plugin::ExternalPreviewCache::default(),
            render_id: 0,
            render_at_export_size: false,
            render_on_gpu: false,
            rendered_space: String::new(),
            input_colour: Value::Null,
            lens_supported: false,
            database_lens: None,
            lens: Default::default(),
            showing_interactive_frame: false,
            showing_cached_preview: false,
            preview_cache: RenderedPreviewCache::default(),
            pending_render: false,
            activity_timer: false,
            interaction_start: None,
            last_interaction: None,
            closing: false,
            explicit_open_requested: false,
            awaiting_restoration: false,
            restoration: None,
            catalog_arrived: false,
            original_cache: None,
            original_loading: false,
            original_failed: false,
            histogram_request: 0,
            tone_graph_shown: false,
            tone_curve_pending: false,
            tone_curve_stale: false,
            first_render_shown: false,
            preset_library: presets::Library::default(),
            presets: vec![],
            preset_status: HashMap::new(),
            preset_sheet: None,
            preset_added: None,
            applied_presets: HashMap::new(),
            visible_presets: None,
            previews: Previews::default(),
            negative: Default::default(),
            compare: Default::default(),
            retouch: Default::default(),
            custom_film_format: false,
            matching_brightness: false,
            match_request: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            brightness_failure: None,
            match_decode_failed: None,
            match_reference: None,
            match_engine: None,
            batch: None,
            batch_control: None,
            batch_journal: crate::batch::Journal::path(),
            batch_popover_shown: false,
            lightroom,
            waiting_output: None,
            held: None,
            quick_step: None,
            quick_frame: None,
            deferred_profile: None,
            helper_output: None,
            shown_frame: None,
            shelf: Shelf::default(),
            plugins: crate::plugin::PluginManager::discover(),
            remembered_developers: HashMap::new(),
            pending_plugin: None,
            #[cfg(test)]
            render_log: vec![],
            #[cfg(test)]
            frame_log: vec![],
        }
    }

    fn mark(&mut self, flags: u32) {
        self.dirty |= flags;
    }

    /// The engine's tools, once located.
    pub fn engine_paths(&self) -> Option<&EnginePaths> {
        self.paths.as_ref()
    }

    pub fn has_catalog(&self) -> bool {
        !self.stocks.is_empty()
    }
    #[cfg(test)]
    pub fn films(&self) -> Vec<&Stock> {
        self.stocks.iter().filter(|s| !s.paper).collect()
    }
    /// The films the menu and the tray list (Settings › Fotufilm films and
    /// Show Negs-built films). The photograph's film stays listed, so the menu
    /// always shows its choice, and while the tray is open the one it opened on.
    pub fn listed_films(&self) -> Vec<&Stock> {
        let before = self.previews.tray.as_ref().map(|t| t.before.film.as_str());
        self.stocks.iter().filter(|s| !s.paper && (self.lists_film(s) || s.id == self.state.film || before == Some(s.id.as_str()))).collect()
    }
    /// Whether the settings list `stock` (a film), before the film in use is kept.
    pub fn lists_film(&self, stock: &Stock) -> bool {
        self.fotufilm_films().lists(stock) && state::lists_negs_built(stock, self.prefs.show_negs_built_films)
    }
    /// Settings › Show Negs-built films: the film menu and grid list again.
    pub fn set_show_negs_built_films(&mut self, on: bool) {
        if self.prefs.show_negs_built_films == on {
            return;
        }
        self.prefs.show_negs_built_films = on;
        self.prefs.save();
        self.mark(dirty::INSPECTOR | dirty::PREVIEWS);
    }
    pub fn fotufilm_films(&self) -> state::FotufilmFilms {
        state::FotufilmFilms::from_key(&self.prefs.fotufilm_films)
    }
    /// Settings › Fotufilm films: the film menu and grid list again.
    pub fn set_fotufilm_films(&mut self, films: state::FotufilmFilms) {
        if self.fotufilm_films() == films {
            return;
        }
        self.prefs.fotufilm_films = films.key().into();
        self.prefs.save();
        self.mark(dirty::INSPECTOR | dirty::PREVIEWS);
    }
    /// The welcome card opened (ticket 56): both film families listed, as
    /// its controls start, also for someone who had switched them off. The
    /// card is where they switch them off again.
    pub fn welcome_opened(&mut self) {
        self.set_show_negs_built_films(true);
        self.set_fotufilm_films(state::FotufilmFilms::All);
    }
    /// The welcome card closed, any way: it was seen, saved at once.
    pub fn welcome_closed(&mut self) {
        self.prefs.welcome_seen = true;
        self.prefs.save();
    }
    /// The camera colour filter in front of the lens, or `ColorFilter::NONE`.
    pub fn color_filter(&self) -> &str {
        self.color_filter_facts().key()
    }
    fn color_filter_facts(&self) -> inspector_view::ColorFilters<'_> {
        inspector_view::ColorFilters { params: self.params(), filters: &self.color_filters, catalog: &self.catalog }
    }
    /// Lab › Camera › Color Filter: puts the glass `key` in front of the lens
    /// (or takes it off), one undo step.
    pub fn set_color_filter(&mut self, key: &str) {
        if key != state::ColorFilter::NONE {
            self.last_color_filter = key.to_string();
        }
        let mut next = self.state.clone();
        json::set(&mut next.params, state::ColorFilter::PATH, Value::String(key.to_string()));
        self.apply(next, if key == state::ColorFilter::NONE { "Remove Color Filter" } else { "Change Color Filter" });
    }
    /// The module's switch: off takes the glass off, on puts the last one back.
    pub fn switch_color_filter(&mut self, on: bool) {
        let key = if on { self.last_color_filter.clone() } else { state::ColorFilter::NONE.to_string() };
        self.set_color_filter(&key);
    }
    pub fn filter_link(&self) -> state::FilterLink {
        self.inspector_prefs().filter_link()
    }
    /// Enlarger › Shifts move.
    pub fn set_filter_link(&mut self, link: state::FilterLink) {
        if self.filter_link() == link {
            return;
        }
        self.prefs.filter_shift_link = link.key().into();
        self.prefs.save();
        self.mark(dirty::INSPECTOR);
    }
    /// The enlarger's magenta or yellow shift, moving the other as Shifts
    /// move says; both change in one step.
    pub fn set_filter_shift(&mut self, path: &str, value: f64) {
        let link = self.filter_link();
        if link == state::FilterLink::Separate {
            return self.set(path, json::num(value));
        }
        let (m, y) = link.shifts(path, value, json::number(self.value(state::FilterLink::MAGENTA)), json::number(self.value(state::FilterLink::YELLOW)));
        let mut next = self.state.clone();
        json::set(&mut next.params, state::FilterLink::MAGENTA, json::num(m));
        json::set(&mut next.params, state::FilterLink::YELLOW, json::num(y));
        let before = self.state.clone();
        self.apply(next, "Change Adjustment");
        // A click on the track: its own step, which a double-click's reset undoes.
        if !self.interacting() && self.state != before {
            self.last_interaction = Some(self.state.clone());
        }
    }
    /// A double-click on a shift's track. Its first click moved the shift to
    /// the pointer, and a linked one with it: that click is undone first,
    /// exactly, so the reset is one step from before it
    /// (`resetFilterShiftAfterClick`).
    pub fn reset_filter_shift_after_click(&mut self, path: &str) {
        let last = self.last_interaction.take();
        if last.as_ref() == Some(&self.state) && matches!(self.undo.undo.last(), Some((Step::Edit(_), _))) {
            self.perform_undo();
        }
        self.reset_filter_shift(path);
    }
    /// Resets a shift; linked (Together, Opposite ways), both reset, as
    /// they move, in one step.
    pub fn reset_filter_shift(&mut self, path: &str) {
        if self.filter_link() == state::FilterLink::Separate {
            return self.reset_value(path);
        }
        let mut next = self.state.clone();
        for shift in [state::FilterLink::MAGENTA, state::FilterLink::YELLOW] {
            json::set(&mut next.params, shift, self.default_value(shift).clone());
        }
        self.apply(next, "Change Adjustment");
        self.refind_negative(Some(&[state::FilterLink::MAGENTA, state::FilterLink::YELLOW]), None);
    }
    pub fn papers(&self) -> Vec<&Stock> {
        self.stocks.iter().filter(|s| s.paper).collect()
    }
    /// The papers the menu and the tray list: Show Negs-built films hides the
    /// Negs-built print films, keeping the one in use as `listed_films` does.
    pub fn listed_papers(&self) -> Vec<&Stock> {
        let before = self.previews.tray.as_ref().map(|t| t.before.paper.as_str());
        self.stocks
            .iter()
            .filter(|s| s.paper && (state::lists_negs_built(s, self.prefs.show_negs_built_films) || s.id == self.state.paper || before == Some(s.id.as_str())))
            .collect()
    }
    pub fn film_name(&self) -> String {
        if self.state.undeveloped {
            return NO_FILM.into();
        }
        self.stocks.iter().find(|s| !s.paper && s.id == self.state.film).map_or_else(|| self.state.film.clone(), |s| s.name.clone())
    }
    pub fn paper_name(&self) -> String {
        self.stocks.iter().find(|s| s.paper && s.id == self.state.paper).map_or_else(|| self.state.paper.clone(), |s| s.name.clone())
    }
    pub fn cropping(&self) -> bool {
        self.crop_session.is_some()
    }
    pub fn can_save(&self) -> bool {
        self.preview_current && self.image.is_some() && !self.rendering && !self.saving && !self.cropping() && !self.browsing()
    }
    pub fn can_export(&self) -> bool {
        self.source.is_some() && !self.state.undeveloped && self.ready && !self.exporting && !self.saving && !self.cropping() && !self.moving() && !self.browsing()
    }
    pub fn can_export_lut(&self) -> bool {
        !self.uses_external_developer() && self.has_catalog() && self.engine.is_some() && !self.state.undeveloped && !self.saving && !self.exporting && !self.cropping() && !self.moving() && !self.browsing()
    }
    pub fn can_balance_print(&self) -> bool {
        !self.uses_external_developer() && self.has_catalog() && self.engine.is_some() && !self.state.undeveloped && !self.balancing_print && !self.cropping() && !self.browsing() && !(self.is_negative() && self.negative_busy()) && !json::boolean(self.value("io.scan_film"))
    }
    pub fn can_show_original(&self) -> bool {
        self.image.is_some() && !self.cropping() && !self.browsing()
    }
    pub fn interacting(&self) -> bool {
        self.interaction_start.is_some()
    }
    pub fn rotation(&self) -> i32 {
        self.state.rotation()
    }
    /// The shown photograph's size after cropping, before rotation; zero
    /// before one opens. Borders fit this size.
    pub fn photo_size(&self) -> Size {
        self.state.crop.size_of(if self.image.is_some() { self.image_size } else { self.placeholder_size })
    }
    pub fn size_mode(&self) -> state::SizeMode {
        self.params().size_mode()
    }
    /// The exported photograph, cropped, before rotation, borders and export
    /// reductions; zero until known.
    pub fn photograph_size(&self) -> Size {
        inspector_view::facts::photograph_size(self.source_size, &self.state)
    }
    /// The crop being drawn, resolved like an export: with a target, a
    /// smaller crop needs a larger frame. None before the source's size is known.
    pub fn crop_draft_size(&self) -> Option<Result<spektrafilm_io::image_size::ResolvedSize, spektrafilm_io::image_size::SizeError>> {
        let session = self.crop_session.as_ref()?;
        (self.source_size.0 > 0).then(|| state::resolve_size(self.source_size, &session.start.params, &session.settings()))
    }
    /// The developed photograph as shown, uncropped, after rotation.
    fn shown_image_size(&self) -> Size {
        if self.rotation() % 2 != 0 { self.image_size.swapped() } else { self.image_size }
    }
    pub fn undo_title(&self) -> Option<&str> {
        self.undo.undo.last().map(|u| u.1.as_ref())
    }
    pub fn redo_title(&self) -> Option<&str> {
        self.undo.redo.last().map(|u| u.1.as_ref())
    }

    // MARK: Starting

    /// Starts the helper and asks for its catalog at once, so both load while
    /// the window is built. The last launch's catalog, if the helper is
    /// unchanged, fills in the stocks so the inspector's first frame is complete.
    pub fn launch(&mut self) {
        let paths = match EnginePaths::locate() {
            Ok(paths) => paths,
            Err(error) => return self.report(&error),
        };
        let engine = match EngineClient::start(paths.clone()) {
            Ok(engine) => Arc::new(engine),
            Err(error) => return self.report(&error),
        };
        engine.request(json!({"command": "catalog"}), engine::timeout_for("catalog"), |result| {
            host::post(move |model: &mut Model| model.catalog_arrived(result));
        });
        if let Some(cached) = CatalogCache::load(&paths.helper, &paths.data) {
            self.apply_catalog(cached);
        }
        crate::picture::load_border_textures(&paths.data);
        self.engine = Some(engine);
        spektrafilm_io::lens::database::use_data_folder(&paths.data);
        self.paths = Some(paths);
    }

    /// The session file loads concurrently with the catalog; apply it
    /// before the first render so no render with defaults is wasted.
    pub fn expect_restoration(&mut self) {
        self.awaiting_restoration = true;
    }

    pub fn restoration_loaded(&mut self, result: Result<Option<EditorSession>>) {
        self.awaiting_restoration = false;
        self.restoration = Some(result);
        if self.catalog_arrived {
            self.finish_start();
        }
    }

    fn catalog_arrived(&mut self, result: Result<(u64, Value)>) {
        match result {
            Ok((_, catalog)) => {
                if catalog["protocol"].as_f64() != Some(1.0) {
                    return self.report(&anyhow!("The image engine version doesn't match this app. Install Negs again."));
                }
                // An unchanged catalog keeps edits made while the helper started.
                if catalog != self.catalog {
                    if let Some(paths) = &self.paths {
                        CatalogCache::save(&catalog, &paths.helper, &paths.data);
                    }
                    self.apply_catalog(catalog);
                }
                self.catalog_arrived = true;
                if !self.awaiting_restoration {
                    self.finish_start();
                }
            }
            Err(error) => self.report(&error),
        }
    }

    fn finish_start(&mut self) {
        if let Some(restoration) = self.restoration.take() {
            if !self.explicit_open_requested {
                match restoration.and_then(|s| match s {
                    Some(session) => self.restore(session),
                    None => Ok(()),
                }) {
                    Ok(()) => {}
                    Err(error) => self.status = error.to_string(),
                }
            }
        }
        self.ready = true;
        // A remembered Presets panel was never opened, which lists the folder.
        if self.inspector_visible && self.pane() == Pane::Presets {
            self.refresh_presets();
        } else {
            self.check_presets();
        }
        if self.status == "Starting…" {
            self.status.clear();
        }
        self.mark(dirty::STATUS | dirty::CHROME | dirty::INSPECTOR);
        if self.source.is_some() {
            self.changed_with_cache(false);
        }
    }

    fn apply_catalog(&mut self, catalog: Value) {
        // Edits made meanwhile reach the library before the state below resets them.
        self.library_sync();
        self.stocks = catalog["profiles"].as_array().map(|a| a.iter().map(Stock::new).collect()).unwrap_or_default();
        self.color_filters = catalog["color_filters"].as_array().map(|a| a.iter().map(state::ColorFilter::new).collect()).unwrap_or_default();
        self.defaults = catalog["defaults"].clone();
        // The engine leaves lens corrections off for params from before them,
        // so their crops keep their place; the app corrects every new edit.
        json::set(&mut self.defaults, state::LENS_CORRECTION, Value::Bool(true));
        json::set(&mut self.defaults, state::LENS_DATABASE, Value::Bool(true));
        self.nullable_paths = catalog["nullable_paths"]
            .as_array()
            .map(|paths| paths.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        self.catalog = catalog;
        // Keep anything already applied to the photograph, such as its rotation.
        let rotation = self.state.value("io.rotate_cw").clone();
        let flip = self.state.value(state::FLIP).clone();
        let mut next = self.state.clone();
        next.params = self.defaults.clone();
        if !rotation.is_null() {
            json::set(&mut next.params, "io.rotate_cw", rotation);
        }
        if !flip.is_null() {
            json::set(&mut next.params, state::FLIP, flip);
        }
        if !self.stocks.iter().any(|s| !s.paper && s.id == next.film) {
            if let Some(first) = self.stocks.iter().find(|s| !s.paper) {
                next.film = first.id.clone();
            }
        }
        if !self.stocks.iter().any(|s| s.paper && s.id == next.paper) {
            if let Some(first) = self.stocks.iter().find(|s| s.paper) {
                next.paper = first.id.clone();
            }
        }
        self.pair_film(&mut next);
        self.state = next;
        self.mark(dirty::STRUCTURE | dirty::INSPECTOR | dirty::CHROME | dirty::STATUS);
        self.schedule_tone_curve();
        // The open photograph shows its saved edits under the new catalog.
        self.library_catalog_changed();
    }

    // MARK: Parameters

    /// The edit with its defaults and catalog (`inspector_view::Params`,
    /// which holds the readers below).
    pub fn params(&self) -> inspector_view::Params<'_> {
        inspector_view::Params { state: &self.state, defaults: &self.defaults, stocks: &self.stocks }
    }
    pub fn value(&self, path: &str) -> &Value {
        self.params().value(path)
    }
    /// A grain preset lane defaults to the film's preset, not the engine's
    /// null.
    pub fn default_value(&self, path: &str) -> &Value {
        self.params().default_value(path)
    }
    fn film_stock(&self) -> Option<&Stock> {
        self.params().film_stock()
    }
    pub fn set(&mut self, path: &str, value: Value) {
        let mut next = self.state.clone();
        self.set_in(&mut next, path, value);
        self.apply(next, "Change Adjustment");
    }

    /// `set` on a state of one's own, to change several values in one step.
    fn set_in(&self, next: &mut EditState, path: &str, value: Value) {
        if let Some((field, index)) = state::grain_lane(path) {
            // The whole array materializes from the preset; back at the
            // preset in every lane it returns to null, so a later film
            // change applies that film's preset.
            let array = format!("film_render.grain.{field}");
            let preset: Vec<f64> = self
                .film_stock()
                .and_then(|s| s.grain[field].as_array())
                .map(|a| a.iter().map(json::number).collect())
                .unwrap_or_default();
            let mut lanes: Vec<f64> = match self.state.value(&array).as_array() {
                Some(a) if !a.is_empty() => a.iter().map(json::number).collect(),
                _ => preset.clone(),
            };
            if index < lanes.len() {
                lanes[index] = json::number(&value);
            }
            let at_preset = lanes.len() == preset.len()
                && lanes.iter().zip(&preset).all(|(a, b)| (a - b).abs() <= 1e-6 * b.abs().max(1.0));
            let new = if at_preset { Value::Null } else { Value::Array(lanes.into_iter().map(json::num).collect()) };
            json::set(&mut next.params, &array, new);
        } else if path == state::LENS_CORRECTION {
            state::set_lens_correction(next, json::boolean(&value), self.database_lens.is_some());
        } else {
            json::set(&mut next.params, path, value);
        }
    }

    /// Puts the edits a tab's list names back to their defaults, as one
    /// undo step (`resetEdits` in `TabEdits.swift`).
    pub fn reset_edits(&mut self, targets: &[crate::edits::Target], action: impl Into<Cow<'static, str>>) {
        use crate::edits::Target;
        if self.cropping() || targets.is_empty() {
            return;
        }
        let mut next = self.state.clone();
        let mut space = false;
        for target in targets {
            match *target {
                Target::Param(path) => {
                    let value = self.default_value(path).clone();
                    if state::grain_lane(path).is_some() {
                        // Lanes start from the state being built, so a
                        // second lane keeps the first one's reset.
                        let current = std::mem::replace(&mut self.state, next.clone());
                        self.set_in(&mut next, path, value);
                        self.state = current;
                    } else {
                        self.set_in(&mut next, path, value);
                    }
                }
                Target::MatchBrightness => {
                    next.brightness_match = self.new_match();
                    if next.brightness_match.is_some() {
                        json::set(&mut next.params, state::PREP_EXPOSURE, json::num(0.0));
                    }
                }
                Target::Exposure => {
                    let matched = self.matched_ev();
                    json::set(&mut next.params, state::PREP_EXPOSURE, json::num(matched));
                }
                Target::ScanFilm => {
                    let positive = self.stocks.iter().find(|s| !s.paper && s.id == next.film).is_some_and(|s| s.positive);
                    json::set(&mut next.params, "io.scan_film", Value::Bool(positive));
                }
                Target::PreviewSpace => space = true,
                Target::Border => next.border.enabled = false,
                Target::Lens => self.restart_lens(&mut next),
                Target::FilmFormat => {
                    self.custom_film_format = false;
                    let path = state::FILM_FORMAT.path();
                    let value = self.default_value(path).clone();
                    self.set_in(&mut next, path, value);
                }
            }
        }
        let roll = self.kept_roll();
        self.apply(next, action);
        if space {
            self.choose_preview_space(COLOR_SPACES[0]);
        }
        // A negative's base and balance are this frame's measurements: found again.
        let paths: Vec<&str> = targets.iter().filter_map(|t| if let Target::Param(p) = t { Some(*p) } else { None }).collect();
        self.refind_negative(Some(&paths), roll);
        self.mark(dirty::INSPECTOR | dirty::STRUCTURE);
    }
    pub fn reset_value(&mut self, path: &str) {
        let value = self.default_value(path).clone();
        let roll = self.kept_roll();
        self.set(path, value);
        self.refind_negative(Some(&[path]), roll);
    }

    /// True if the currently selected film is a positive/slide stock.
    pub fn film_is_positive(&self) -> bool {
        self.stocks.iter().find(|s| !s.paper && s.id == self.state.film).is_some_and(|s| s.positive)
    }

    /// True when the active photograph renders through the direct lab scanner.
    pub fn lab_scan_active(&self) -> bool {
        state::lab_scan_active(&self.state.params)
    }

    /// Display label for the active lab scanner (e.g. `"Frontier"` or `"Frontier, tuned"`).
    pub fn lab_scanner_label(&self) -> String {
        let name = state::lab_scanner_name(state::lab_scanner_id(&self.state.params));
        if state::lab_tuning_modified(&self.state.params) {
            format!("{name}, tuned")
        } else {
            name.into()
        }
    }

    /// Choose a lab scanner (`"frontier"`, `"noritsu"`, `"neutral"`) as one undo step.
    pub fn choose_lab_scanner(&mut self, scanner: &str) {
        self.end_tray(true);
        let next = state::choosing_lab_scanner(&self.state, scanner);
        if next != self.state {
            let before = self.state.clone();
            self.replace_state(next);
            self.register_undo(before, "Change Scanner");
            self.library_edited();
        }
    }

    /// Switch to the raw uninverted film scan (`io.scan_film = true`, lab scan off).
    pub fn choose_raw_negative(&mut self) {
        self.end_tray(true);
        let next = state::choosing_raw_negative(&self.state);
        if next != self.state {
            let before = self.state.clone();
            self.replace_state(next);
            self.register_undo(before, "Scan Film Directly");
            self.library_edited();
        }
    }

    /// Step one lab operator key (`lab_scan.keys.{c,m,y,d}`) by `delta` clicks,
    /// clamped to `[-24, 24]`.
    pub fn step_lab_key(&mut self, path: &str, delta: f64) {
        let cur = json::number(self.value(path));
        let next = ((cur + delta).clamp(-24.0, 24.0) * 100.0).round() / 100.0;
        self.set(path, json::num(next));
    }

    /// Reset C, M, and Y lab keys to 0 (`COLOR KEY CANCEL`) as one undo step.
    pub fn reset_lab_color_keys(&mut self) {
        let mut next = self.state.clone();
        for p in ["lab_scan.keys.c", "lab_scan.keys.m", "lab_scan.keys.y"] {
            json::set(&mut next.params, p, json::num(0.0));
        }
        if next != self.state {
            let before = self.state.clone();
            self.replace_state(next);
            self.register_undo(before, "Color Key Cancel");
            self.library_edited();
        }
    }

    /// Reset the lab density key (`N`) to 0.
    pub fn reset_lab_density(&mut self) {
        self.set("lab_scan.keys.d", json::num(0.0));
    }

    /// Reset all lab keys (C, M, Y, D) to 0 as one undo step.
    pub fn reset_lab_all_keys(&mut self) {
        let mut next = self.state.clone();
        for p in ["lab_scan.keys.c", "lab_scan.keys.m", "lab_scan.keys.y", "lab_scan.keys.d"] {
            json::set(&mut next.params, p, json::num(0.0));
        }
        if next != self.state {
            let before = self.state.clone();
            self.replace_state(next);
            self.register_undo(before, "Reset Lab Keys");
            self.library_edited();
        }
    }

    pub fn begin_interaction(&mut self) {
        if self.interaction_start.is_none() {
            self.interaction_start = Some(self.state.clone());
        }
        self.hide_activity();
    }

    pub fn end_interaction(&mut self, action: &'static str) {
        let Some(start) = self.interaction_start.take() else { return };
        self.last_interaction = (start != self.state).then(|| self.state.clone());
        if start != self.state {
            self.register_undo(start, action);
        }
        self.follow_lens();
        // The drag frames were canvas-size already: letting go settles,
        // without a quick frame.
        self.quick_step = Some((self.revision, self.source_generation));
        if self.showing_interactive_frame && self.ready && self.source.is_some() && !self.closing {
            self.schedule_render();
        }
        if !self.preview_current {
            self.schedule_activity();
        }
        // A press without a change kept a held frame's solve or a pending
        // match's from starting, and a quick frame from settling.
        self.release_held();
        self.reconcile_brightness_match();
        self.settle_quick_frame();
        self.render_after_match();
        self.settle_outputs();
        self.mark(dirty::CHROME);
    }

    pub fn choose_film(&mut self, stock: &str) {
        let next = self.choosing_stock(&self.state, stock, false, false);
        self.apply(next, "Change Film");
    }

    pub fn choose_paper(&mut self, stock: &str) {
        let next = self.choosing_stock(&self.state, stock, true, false);
        self.apply(next, "Change Paper");
    }

    /// When the catalog loads, the film brings its own paper whatever the setting.
    fn pair_film(&self, state: &mut EditState) {
        state::pair_film(state, &self.stocks, true);
    }

    /// Original develops the source's own pixels; Longest side resizes the
    /// source so the cropped photograph has that many pixels on its longest side.
    pub fn choose_image_size(&mut self, mode: state::SizeMode) {
        self.size_error = None;
        match mode {
            state::SizeMode::Original => {
                let mut next = self.state.clone();
                json::set(&mut next.params, state::SIZE_TARGET, Value::Null);
                self.apply(next, "Change Image Size");
            }
            // The remembered value is the app's, but whether it fits depends
            // on this photograph and its crop. One that doesn't (a smaller
            // crop needs a larger frame) gives way to the crop's own longest
            // side, which always fits, so the choice is never refused (#20).
            state::SizeMode::LongestSide if self.size_mode() != state::SizeMode::LongestSide => {
                let remembered = self.prefs.image_size_long_side.filter(|p| PHOTO_LONG_SIDE_RANGE.contains(p));
                if !remembered.is_some_and(|pixels| self.apply_longest_side(pixels, true).is_ok()) {
                    let native = self.native_long_side();
                    let _ = self.apply_longest_side(native, remembered.is_none());
                }
            }
            _ => {}
        }
        self.mark(dirty::INSPECTOR);
    }

    /// The crop's longest side in the source's own pixels, within the field's range.
    fn native_long_side(&self) -> u32 {
        let source = if self.source_size.0 > 0 { Size::new(self.source_size.0 as f64, self.source_size.1 as f64) } else { self.placeholder_size };
        let size = self.state.crop.size_of(source);
        let side = size.width.max(size.height) as u32;
        if side == 0 { 4000 } else { side.clamp(*PHOTO_LONG_SIDE_RANGE.start(), *PHOTO_LONG_SIDE_RANGE.end()) }
    }

    /// Sets a Longest side target, or explains why it can't be used and
    /// changes nothing.
    pub fn set_longest_side(&mut self, pixels: u32) -> std::result::Result<(), String> {
        self.apply_longest_side(pixels, true)
    }

    /// `remember` keeps `pixels` as the value offered next time; a fallback
    /// the person didn't type leaves their remembered value alone.
    fn apply_longest_side(&mut self, pixels: u32, remember: bool) -> std::result::Result<(), String> {
        let mut next = self.state.clone();
        json::set(&mut next.params, state::SIZE_TARGET, json::num(pixels as f64));
        let checked = if !PHOTO_LONG_SIDE_RANGE.contains(&pixels) {
            Err(format!("Enter a whole number from {} to {} px.", PHOTO_LONG_SIDE_RANGE.start(), PHOTO_LONG_SIDE_RANGE.end()))
        } else if self.source_size.0 > 0 {
            state::resolve_size(self.source_size, &next.params, &next.crop).map(|_| ()).map_err(|e| e.to_string())
        } else {
            Ok(())
        };
        self.size_error = checked.clone().err();
        self.mark(dirty::INSPECTOR);
        checked?;
        if remember {
            self.prefs.image_size_long_side = Some(pixels);
            self.prefs.save();
        }
        self.apply(next, "Change Image Size");
        Ok(())
    }

    /// Settings › Limit preview to 12 MP. A preference, outside Undo and
    /// Reset; the state carries a copy so the render and its cache follow it.
    pub fn set_limit_preview(&mut self, enabled: bool) {
        if self.prefs.limit_preview == Some(enabled) {
            return;
        }
        self.prefs.limit_preview = Some(enabled);
        self.prefs.save();
        self.replace_state(self.state.clone());
    }

    /// Settings › Use less memory for export: only exports read it.
    pub fn set_low_memory_export(&mut self, enabled: bool) {
        if self.prefs.low_memory_export != enabled {
            self.prefs.low_memory_export = enabled;
            self.prefs.save();
        }
    }

    /// Settings › Match new photographs to camera brightness.
    pub fn set_match_new_photos(&mut self, on: bool) {
        if self.prefs.match_new_photos != on {
            self.prefs.match_new_photos = on;
            self.prefs.save();
        }
    }

    /// The state with the app's preferences that travel in it.
    /// A restored edit's parameters under this engine's defaults, as a
    /// photograph opens with them.
    fn restored_session_params(&self, params: &Value) -> Value {
        let mut restored = state::restored_params(&self.defaults, params, &self.nullable_paths);
        // Sessions from before Image Size may carry the old working-resolution factor.
        let factor = json::get(&self.defaults, state::SIZE_FACTOR).clone();
        if !factor.is_null() {
            json::set(&mut restored, state::SIZE_FACTOR, factor);
        }
        // The inspector no longer edits Post tone or colour; an older
        // session's Post edits would otherwise stay applied with no
        // control to undo them.
        let post = json::get(&self.defaults, "post").clone();
        if !post.is_null() {
            json::set(&mut restored, "post", post);
        }
        restored
    }

    fn with_preferences(&self, mut state: EditState) -> EditState {
        state.limit_preview = self.prefs.limits_preview();
        state
    }

    /// A new match for a new photograph or Reset, when Settings asks for one.
    fn new_match(&self) -> Option<state::BrightnessMatch> {
        self.prefs.match_new_photos.then(state::BrightnessMatch::default)
    }

    /// Lab › Film format: a stills format writes its long edge; Custom keeps
    /// the value and shows the slider.
    pub fn choose_film_format(&mut self, format: Option<usize>) {
        match format.and_then(|i| state::FILM_FORMATS.get(i)) {
            Some((_, mm)) => {
                self.custom_film_format = false;
                self.set(state::FILM_FORMAT.path(), json::num(*mm));
            }
            None => self.custom_film_format = true,
        }
        self.mark(dirty::INSPECTOR | dirty::STRUCTURE);
    }

    /// Whether the Lab shows the long-edge slider.
    #[cfg(test)]
    pub fn film_format_custom(&self) -> bool {
        self.params().film_format_custom(self.custom_film_format)
    }

    /// Stars a film or paper, or unstars it; favourites lead the grid.
    pub fn toggle_favorite(&mut self, id: &str, paper: bool) {
        self.prefs.toggle_favorite(id, paper);
        self.prefs.save();
        self.mark(dirty::STRUCTURE | dirty::INSPECTOR | dirty::PREVIEWS);
    }

    /// The starred stocks of one kind that the catalog has, in the order starred.
    pub fn favorite_stocks(&self, paper: bool) -> Vec<&Stock> {
        self.prefs.favorites(paper).iter().filter_map(|id| self.stocks.iter().find(|s| s.paper == paper && &s.id == id)).collect()
    }

    pub fn set_border(&mut self, change: impl FnOnce(&mut BorderSettings), action: &'static str) {
        let mut next = self.state.clone();
        change(&mut next.border);
        self.apply(next, action);
    }

    /// A border width in percent of the long edge, stepped like the
    /// adjustment sliders. Back at the default it stores the default exactly,
    /// so exports match ones made before widths could change.
    pub fn set_border_percent(&mut self, field: BorderWidth, percent: f64) {
        let (low, high, step) = field.range();
        let fraction = crate::state::snap(percent, low, high, step) / 100.0;
        let initial = field.get(&BorderSettings::default());
        let value = if (fraction - initial).abs() < 1e-9 { initial } else { fraction };
        self.set_border(|b| field.set(b, value), "Change Border");
    }

    pub fn set_border_color(&mut self, line: bool, color: BorderColor) {
        self.set_border(|b| if line { b.line_color = color } else { b.color = color }, "Change Border Color");
    }

    /// Keeps the border, crop, and Image Size's Longest side, like the film,
    /// paper, and rotation.
    pub fn reset(&mut self) {
        if self.cropping() {
            return;
        }
        let mut next = self.state.clone();
        next.params = self.defaults.clone();
        next.brightness_match = self.new_match();
        json::set(&mut next.params, "io.rotate_cw", self.state.value("io.rotate_cw").clone());
        json::set(&mut next.params, state::FLIP, self.state.value(state::FLIP).clone());
        json::set(&mut next.params, state::SIZE_TARGET, self.state.value(state::SIZE_TARGET).clone());
        let positive = self.stocks.iter().find(|s| !s.paper && s.id == next.film).is_some_and(|s| s.positive);
        json::set(&mut next.params, "io.scan_film", Value::Bool(positive));
        // Like the film, reading a negative stays; its base and balance are found again.
        let negative = self.is_negative();
        if negative {
            next = self.negative_state(&next);
        }
        self.reset_lens(&mut next);
        self.custom_film_format = false;
        self.mark(dirty::STRUCTURE);
        let roll = self.kept_roll();
        self.apply(next, "Reset Adjustments");
        if negative {
            self.refind_negative(None, roll);
        }
    }

    fn apply(&mut self, next: EditState, action: impl Into<Cow<'static, str>>) {
        // Over an empty folder there's no photograph to change.
        if next == self.state || self.browsing() {
            return;
        }
        // Without a film, only a film can be chosen.
        if self.state.undeveloped && next.undeveloped {
            return;
        }
        // Any other edit keeps the stock being tried and closes the tray, so
        // the visit stays one undo step before it.
        self.end_tray(true);
        if !self.interacting() {
            let previous = self.state.clone();
            self.register_undo(previous, action);
        }
        self.replace_state(next);
        self.follow_lens();
    }

    /// A border, crop, or rotation change only redraws the canvas; anything
    /// else re-renders.
    fn replace_state(&mut self, next: EditState) {
        let next = self.with_preferences(next);
        let render = next.rendered() != self.state.rendered();
        let structure = self.structure_key(&next) != self.structure_key(&self.state)
            || next.developer.as_ref().map(|d| &d.plugin) != self.state.developer.as_ref().map(|d| &d.plugin);
        self.pending_plugin = None;
        let crop_changed = next.crop != self.state.crop;
        let rotation_changed = next.orientation() != self.state.orientation();
        let vignette_changed = !json::same(next.value("vignette"), self.state.value("vignette"));
        let old = std::mem::replace(&mut self.state, next);
        self.follow_repairs(&old);
        if rotation_changed {
            let (shown, rotation, flip) = (self.shown_image_size(), self.rotation(), self.state.flip());
            if let Some(session) = &mut self.crop_session {
                session.update(shown, rotation, flip);
            }
        }
        if crop_changed || rotation_changed || vignette_changed {
            self.update_histogram();
            if self.comparison().is_some() {
                self.mark(dirty::COMPARE);
            }
        }
        self.mark(dirty::INSPECTOR | dirty::CANVAS | dirty::CHROME | if structure { dirty::STRUCTURE } else { 0 });
        if self.state.undeveloped && !old.undeveloped {
            self.drop_develop();
        }
        if render {
            self.changed();
        }
        if old.undeveloped && !self.state.undeveloped {
            self.first_film();
        }
        self.reconcile_brightness_match();
        self.release_held();
        self.settle_outputs();
        // Saved to the photograph's sidecar a second after the last change.
        self.library_edited();
        if crate::negative::is_negative(&self.state) || crate::negative::is_negative(&old) {
            let undoing = std::mem::take(&mut self.negative.undoing);
            self.follow_negative(&old, undoing);
        }
    }

    /// What decides which inspector rows exist.
    fn structure_key(&self, state: &EditState) -> (String, String, bool, bool, String, BorderStyle, bool) {
        (
            state.film.clone(),
            state.paper.clone(),
            json::boolean(state.value("io.scan_film")),
            json::boolean(state.value("camera.auto_exposure")),
            json::string(state.value("io.raw_white_balance.mode")).to_string(),
            state.border.style,
            state.border.enabled,
        )
    }

    fn register_undo(&mut self, previous: EditState, action: impl Into<Cow<'static, str>>) {
        self.undo.undo.push((Step::Edit(previous), action.into()));
        self.undo.redo.clear();
        self.mark(dirty::CHROME);
    }

    pub fn perform_undo(&mut self) {
        if self.cropping() || self.shelf.moving_files {
            return;
        }
        if self.undo_pending_stroke() {
            return;
        }
        // Over an empty folder only a move is undone: the rest would change
        // photographs out of sight.
        if self.browsing() && !matches!(self.undo.undo.last(), Some((Step::Moved(_), _))) {
            return;
        }
        self.end_lens_list(true);
        let Some((step, action)) = self.undo.undo.pop() else { return };
        let previous = match step {
            Step::Edit(previous) => previous,
            Step::Library { before, after } => return self.library_undo(before, after, action, true),
            Step::Moved(arrived) => return self.transfer_undo(arrived, action, true),
        };
        let previous = self.with_preferences(previous);
        if previous != self.state {
            self.undo.redo.push((Step::Edit(self.state.clone()), action));
            self.negative.undoing = true;
            self.replace_state(previous);
            self.follow_lens();
        }
        self.mark(dirty::CHROME | dirty::ZOOM);
        self.zoom_after_undo();
    }

    pub fn perform_redo(&mut self) {
        if self.cropping() || self.shelf.moving_files || (self.browsing() && !matches!(self.undo.redo.last(), Some((Step::Moved(_), _)))) {
            return;
        }
        self.end_lens_list(true);
        let Some((step, action)) = self.undo.redo.pop() else { return };
        let next = match step {
            Step::Edit(next) => next,
            Step::Library { before, after } => return self.library_undo(before, after, action, false),
            Step::Moved(arrived) => return self.transfer_undo(arrived, action, false),
        };
        let next = self.with_preferences(next);
        if next != self.state {
            self.undo.undo.push((Step::Edit(self.state.clone()), action));
            self.negative.undoing = true;
            self.replace_state(next);
            self.follow_lens();
        }
        self.mark(dirty::CHROME);
        self.zoom_after_undo();
    }

    /// A different crop is a new picture: the canvas refits it.
    fn zoom_after_undo(&mut self) {
        self.mark(dirty::CANVAS);
    }

    pub fn rotate(&mut self) {
        self.turn(true);
    }

    /// Flip: mirrors the photograph left to right as shown, as a negative
    /// photographed from its base side needs. Like a quarter turn it
    /// happens while cropping; Done keeps it, Cancel takes it back.
    pub fn flip(&mut self) {
        if !self.cropping() {
            self.begin_crop();
        }
        if !self.cropping() {
            return;
        }
        let flipped = self.state.orientation().flipped_as_shown();
        let mut next = self.state.clone();
        json::set(&mut next.params, "io.rotate_cw", json::num(flipped.turns as f64));
        json::set(&mut next.params, state::FLIP, Value::Bool(flipped.flip));
        self.replace_state(next);
    }

    /// A quarter turn, as cropping's arrows and View › Rotate turn: while
    /// cropping, with the crop.
    pub fn turn(&mut self, clockwise: bool) {
        let turned = json::num(((self.rotation() + if clockwise { 1 } else { 3 }) % 4) as f64);
        if self.cropping() {
            // Turns with the crop: one undo step on Done, undone by Cancel.
            let mut next = self.state.clone();
            json::set(&mut next.params, "io.rotate_cw", turned);
            self.replace_state(next);
        } else {
            self.set("io.rotate_cw", turned);
            self.zoom(true);
        }
    }

    pub fn zoom(&mut self, fit: bool) {
        self.fit_image = fit;
        self.zoom_command += 1;
        self.mark(dirty::ZOOM | dirty::CANVAS);
    }

    pub fn session(&self) -> Option<EditorSession> {
        let source = self.source.clone()?;
        if !self.ready {
            return None;
        }
        let mut saved = self.state.clone();
        // Include a crop being drawn, without forcing the user to press Done.
        if let Some(session) = &self.crop_session {
            session.put(&mut saved);
        }
        // With a library, the photograph's sidecar keeps its edits.
        let library = self.library_item().is_some_and(|i| i.photo == source);
        Some(EditorSession { schema: EditorSession::SCHEMA, source, state: saved, inspector_visible: self.inspector_visible, fit_image: self.fit_image, library })
    }

    fn restore(&mut self, session: EditorSession) -> Result<()> {
        session.validate()?;
        let known = |id: &str, paper: bool| self.stocks.iter().any(|s| s.paper == paper && s.id == id);
        if !known(&session.state.film, false) || !known(&session.state.paper, true) {
            return Err(anyhow!("The previous session uses an unavailable film or paper. Open a photograph to continue."));
        }
        let source = session.source.clone();
        self.open_restoring(&source, Some(session));
        Ok(())
    }

    // MARK: Presets

    pub fn pane(&self) -> Pane {
        let pane = [Pane::Presets, Pane::Retouch].into_iter().find(|p| self.prefs.inspector_pane == p.key()).unwrap_or(Pane::Adjustments);
        // Film presets and retouching do not operate on a plugin's pixels.
        if self.uses_external_developer() || (pane == Pane::Retouch && self.state.undeveloped) { Pane::Adjustments } else { pane }
    }

    /// The toolbar's Adjustments and Presets buttons: show that panel, or
    /// hide the column if it already shows it.
    pub fn toggle_pane(&mut self, pane: Pane) {
        if self.inspector_visible && self.pane() == pane {
            self.inspector_visible = false;
            self.mark(dirty::LAYOUT | dirty::CHROME);
        } else {
            self.show_pane(pane);
        }
    }

    /// The title bar's panel button: hide the column, or show it with the
    /// panel it last showed.
    pub fn toggle_inspector(&mut self) {
        if self.inspector_visible {
            self.inspector_visible = false;
            self.mark(dirty::LAYOUT | dirty::CHROME);
        } else {
            self.show_pane(self.pane());
        }
    }

    /// Shows a panel, remembered across launches. Opening Presets lists the
    /// folder again, so files copied in by hand appear.
    pub fn show_pane(&mut self, pane: Pane) {
        if (pane != Pane::Adjustments && self.uses_external_developer()) || (pane == Pane::Retouch && self.state.undeveloped) {
            return;
        }
        let opening = !self.inspector_visible || self.pane() != pane;
        self.inspector_visible = true;
        if self.pane() != pane {
            if self.pane() == Pane::Retouch {
                self.put_down_retouch();
            }
            self.prefs.inspector_pane = pane.key().into();
            self.prefs.save();
        }
        if opening && pane == Pane::Presets {
            self.refresh_presets();
        }
        self.mark(dirty::LAYOUT | dirty::CHROME | dirty::PRESETS);
    }

    pub fn can_change_presets(&self) -> bool {
        !self.uses_external_developer() && self.has_catalog() && !self.cropping() && self.engine.is_some()
    }

    /// Lists the folder again and asks the engine about files it hasn't seen.
    pub fn refresh_presets(&mut self) {
        match self.preset_library.list() {
            Ok(presets) => self.presets = presets,
            Err(error) => {
                self.presets.clear();
                self.report(&error);
            }
        }
        let presets = &self.presets;
        self.preset_status.retain(|file, _| presets.contains(file));
        self.previews.retain_presets(&self.presets.iter().map(|p| p.path.clone()).collect::<Vec<_>>());
        self.mark(dirty::PRESETS | dirty::PREVIEWS);
        self.check_presets();
    }

    /// Checks unchecked presets once the photograph is on screen, so a
    /// remembered Presets panel never delays the first render.
    fn check_presets(&mut self) {
        let Some(engine) = self.engine.clone() else { return };
        if !self.ready || (self.source.is_some() && self.image.is_none()) {
            return;
        }
        let unchecked: Vec<PresetFile> = self.presets.iter().filter(|p| !self.preset_status.contains_key(p)).cloned().collect();
        if unchecked.is_empty() {
            return;
        }
        for preset in unchecked {
            let text = match self.preset_library.read(&preset).and_then(|data| presets::text(&data)) {
                Ok(text) => text,
                Err(error) => {
                    self.preset_status.insert(preset, PresetStatus::Invalid(format!("{error:#}")));
                    continue;
                }
            };
            self.preset_status.insert(preset.clone(), PresetStatus::Checking);
            let command = json!({"command": "preset_import", "text": text});
            engine.request(command, engine::timeout_for("preset_import"), move |result| {
                host::post(move |model: &mut Model| model.preset_checked(preset, text, result));
            });
        }
        self.mark(dirty::PRESETS);
    }

    fn preset_checked(&mut self, preset: PresetFile, text: String, result: Result<(u64, Value)>) {
        if !self.presets.contains(&preset) {
            return;
        }
        let status = match result {
            Ok((_, result)) => PresetStatus::Valid {
                film: json::string(&result["film"]).into(),
                paper: json::string(&result["paper"]).into(),
                scan: json::boolean(&result["params"]["io"]["scan_film"]),
                prep: json::boolean(&result["prep"]),
                includes: Some(result["includes"].clone()).filter(|v| v.is_object()),
                border: Some(result["border"].clone()).filter(Value::is_object).and_then(|v| serde_json::from_value(v).ok()),
                white_balance: {
                    let takes_it = result["takes"].as_array().is_some_and(|a| a.iter().any(|p| json::string(p).starts_with("io.raw_white_balance.")));
                    if takes_it { result["params"]["io"]["raw_white_balance"].clone() } else { Value::Null }
                },
                takes: result["takes"].as_array().into_iter().flatten().filter_map(|p| p.as_str().map(str::to_owned)).collect(),
                text,
            },
            Err(error) => PresetStatus::Invalid(format!("{error:#}")),
        };
        self.preset_status.insert(preset, status);
        self.mark(dirty::PRESETS);
    }

    /// The film, paper and Lab settings of a preset, its Prep sliders and
    /// CAT16 when the file has them, as one undo step; of a preset saved from
    /// a choice of settings, only those, with its border. The photograph's own
    /// settings stay: Image Size, rotation, crop, output encoding, the preview
    /// limit, the Prep exposure and the Post tab.
    pub fn apply_preset(&mut self, preset: &PresetFile) {
        if !self.can_change_presets() {
            return;
        }
        match self.preset_library.read(preset).and_then(|data| presets::text(&data)) {
            Ok(text) => self.request_preset(preset.path.clone(), text, 0),
            Err(error) => {
                self.report(&error);
                self.refresh_presets();
            }
        }
    }

    /// The engine keeps the photograph's settings from the params it's
    /// given; ask again if they changed while it answered.
    fn request_preset(&mut self, preset: PathBuf, text: String, attempt: u32) {
        let Some(engine) = self.engine.clone() else { return };
        let snapshot = self.state.clone();
        let command = json!({"command": "preset_import", "text": text, "params": snapshot.params,
            "film": snapshot.film, "paper": snapshot.paper});
        engine.request(command, engine::timeout_for("preset_import"), move |result| {
            host::post(move |model: &mut Model| model.preset_imported(preset, text, snapshot, attempt, result));
        });
    }

    fn preset_imported(&mut self, preset: PathBuf, text: String, snapshot: EditState, attempt: u32, result: Result<(u64, Value)>) {
        let name = preset.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let result = match result {
            Ok((_, result)) => result,
            Err(error) => {
                self.report(&error);
                return self.refresh_presets();
            }
        };
        if !self.can_change_presets() {
            return;
        }
        if self.state != snapshot {
            if attempt < 2 {
                self.request_preset(preset, text, attempt + 1);
            }
            return;
        }
        let (film, paper) = (json::string(&result["film"]).to_owned(), json::string(&result["paper"]).to_owned());
        let known = |id: &str, paper: bool| self.stocks.iter().any(|s| s.paper == paper && s.id == id);
        if !known(&film, false) || !known(&paper, true) {
            return self.report(&anyhow!("This version of Negs doesn’t have the preset’s film or paper."));
        }
        // Not `choose_film`: its stock-preset resets would discard the preset's values.
        let mut next = self.state.clone();
        next.film = film;
        next.paper = paper;
        next.undeveloped = false;
        next.params = result["params"].clone();
        if let Ok(border) = serde_json::from_value(result["border"].clone()) {
            next.border = border;
        }
        // On a negative a preset brings the look and the paper, never how it's read.
        let next = crate::negative::keeping_negative(&next, &self.state);
        self.apply(next, format!("Apply Preset “{name}”"));
        if let Some(source) = self.source.clone() {
            self.applied_presets.insert(source, preset);
        }
        self.status = format!("Applied preset “{name}”");
        self.mark(dirty::STATUS | dirty::PRESETS);
    }

    /// Opens the sheet that saves the settings as they are now as a preset,
    /// with a name suggested after the film.
    pub fn new_preset(&mut self) {
        if !self.can_change_presets() || self.state.undeveloped || self.preset_sheet.is_some() {
            return;
        }
        self.show_pane(Pane::Presets);
        let taken = self.presets.iter().map(|p| presets::name::key(&p.name())).collect();
        let suggested = presets::name::unique(&presets::name::from_file_name(&self.film_name()), &taken);
        let params = &self.state.params;
        let shown_on = if state::lab_scan_active(params) {
            Some(state::lab_scanner_name(state::lab_scanner_id(params)).to_string())
        } else {
            (!json::boolean(self.value("io.scan_film"))).then(|| self.paper_name())
        };
        let info = SheetInfo {
            catalog: &self.catalog,
            film_name: self.film_name(),
            shown_on,
            remembered: self.prefs.preset_groups.as_deref(),
        };
        self.preset_sheet = Some(PresetSheet::new(suggested, &self.inspector_facts(), info));
        self.mark(dirty::PRESETS | dirty::LAYOUT);
    }

    pub fn cancel_preset_sheet(&mut self) {
        self.preset_sheet = None;
        self.mark(dirty::PRESETS | dirty::LAYOUT);
    }

    /// The sheet's Save: what it ticks, under `name`, at the end of the list.
    /// The sheet stays for a name it can't take.
    pub fn save_preset(&mut self, name: &str) {
        let Some(sheet) = &self.preset_sheet else { return };
        if !sheet.can_save() {
            return;
        }
        let name = name.trim().to_string();
        let problem = presets::name::problem(&name).or_else(|| {
            let taken = self.presets.iter().any(|p| presets::name::key(&p.name()) == presets::name::key(&name));
            taken.then(|| format!("A preset named “{name}” already exists."))
        });
        if let Some(problem) = problem {
            if let Some(sheet) = &mut self.preset_sheet {
                sheet.error = Some(problem);
            }
            return self.mark(dirty::PRESETS);
        }
        let Some(engine) = self.engine.clone() else { return };
        let Some(sheet) = self.preset_sheet.take() else { return };
        self.prefs.preset_groups = Some(sheet.remembered());
        self.prefs.save();
        engine.request(sheet.command(), engine::timeout_for("preset_export"), move |result| {
            host::post(move |model: &mut Model| model.preset_exported(name, result));
        });
        self.mark(dirty::PRESETS | dirty::LAYOUT);
    }

    fn preset_exported(&mut self, name: String, result: Result<(u64, Value)>) {
        let added = result.and_then(|(_, result)| {
            let text = result["text"].as_str().ok_or_else(|| anyhow!("The image engine didn’t return the preset."))?;
            self.preset_library.add(text.as_bytes(), &name)
        });
        match added {
            Ok(file) => {
                self.status = format!("Saved “{}”", file.name());
                self.refresh_presets();
                self.preset_added = Some(file.path);
                self.mark(dirty::STATUS | dirty::PRESETS);
            }
            Err(error) => self.report(&error),
        }
    }

    /// Copies each file that the engine reads into the Presets folder, under
    /// its own name, and lists the ones that it refuses. They go to the end,
    /// or before the preset at `position` (a drop between rows).
    pub fn import_presets(&mut self, paths: Vec<PathBuf>, position: Option<usize>) {
        if !self.can_change_presets() || paths.is_empty() {
            return;
        }
        self.show_pane(Pane::Presets);
        self.import_next(PresetImport { sources: paths.into_iter().map(PresetSource::File).collect(), position, added: vec![], failures: vec![] });
    }

    /// Paste preset link: the preset in the link in `clipboard`, imported as a
    /// file is, or a notice saying why not.
    pub fn paste_preset_link(&mut self, clipboard: Option<&str>) {
        if !self.can_change_presets() {
            return;
        }
        self.show_pane(Pane::Presets);
        let (lead, why) = match clipboard.and_then(preset_link::find).map(preset_link::decode) {
            Some(Ok((name, text))) => {
                let source = PresetSource::Link { name, text };
                return self.import_next(PresetImport { sources: [source].into(), position: None, added: vec![], failures: vec![] });
            }
            Some(Err(error)) => ("No presets were imported.", format!("{error:#}")),
            None => ("There’s no preset link on the clipboard.", "Copy a preset link, then paste again.".to_string()),
        };
        self.notice = Some((lead.into(), why));
        self.mark(dirty::ERROR);
    }

    /// Copy link: the link that holds `preset`, to put on the clipboard. None,
    /// with the reason reported, if it has none.
    pub fn preset_link(&mut self, preset: &PresetFile) -> Option<String> {
        let link = self.preset_library.read(preset).and_then(|data| preset_link::encode(&preset.name(), &presets::text(&data)?));
        match link {
            Ok(link) => {
                self.status = format!("Copied link to “{}”", preset.name());
                self.mark(dirty::STATUS);
                Some(link)
            }
            Err(error) => {
                self.report(&error);
                self.refresh_presets();
                None
            }
        }
    }

    fn import_next(&mut self, mut job: PresetImport) {
        while let Some(source) = job.sources.pop_front() {
            let label = source.label();
            let read = source.read().and_then(|(name, data)| Ok((presets::text(&data)?, name, data)));
            match (read, self.engine.clone()) {
                (Ok(_), None) => job.failures.push(format!("{label}: {}", engine::STOPPED)),
                (Ok((text, name, data)), Some(engine)) => {
                    engine.request(json!({"command": "preset_import", "text": text}), engine::timeout_for("preset_import"), move |result| {
                        host::post(move |model: &mut Model| model.import_checked(job, label, name, data, result));
                    });
                    return;
                }
                (Err(error), _) => job.failures.push(format!("{label}: {error:#}")),
            }
        }
        self.finish_import(job);
    }

    fn import_checked(&mut self, mut job: PresetImport, label: String, name: String, data: Vec<u8>, result: Result<(u64, Value)>) {
        match result.and_then(|_| self.preset_library.add(&data, &name)) {
            Ok(file) => job.added.push(file.path),
            Err(error) => job.failures.push(format!("{label}: {error:#}")),
        }
        self.import_next(job);
    }

    fn finish_import(&mut self, job: PresetImport) {
        let imported = job.added.len();
        if let (Some(position), true) = (job.position, imported > 0) {
            if let Ok(listed) = self.preset_library.list() {
                let added = |p: &PresetFile| job.added.contains(&p.path);
                let moved: Vec<PresetFile> = listed.iter().filter(|p| added(p)).cloned().collect();
                let mut order: Vec<PresetFile> = listed.iter().filter(|p| !added(p)).cloned().collect();
                let before = listed.iter().take(position).filter(|p| !added(p)).count().min(order.len());
                order.splice(before..before, moved);
                if let Err(error) = self.preset_library.set_order(&order) {
                    self.report(&error);
                }
            }
        }
        self.refresh_presets();
        if imported > 0 {
            self.status = if imported == 1 { "Imported 1 preset".into() } else { format!("Imported {imported} presets") };
            self.mark(dirty::STATUS);
        }
        if !job.failures.is_empty() {
            let lead = if imported == 0 { "No presets were imported." } else { "Some files weren’t imported." };
            self.notice = Some((lead.into(), job.failures.join("\n\n")));
            self.mark(dirty::ERROR);
        }
    }

    /// The presets in a new order, as dragged; remembered at once.
    pub fn move_presets(&mut self, order: Vec<PresetFile>) {
        if order == self.presets {
            return;
        }
        self.presets = order;
        if let Err(error) = self.preset_library.set_order(&self.presets) {
            self.report(&error);
        }
        self.refresh_presets();
    }

    /// The preset applied last to the photograph on screen, if it's listed.
    pub fn applied_preset(&self) -> Option<&PathBuf> {
        self.source.as_ref().and_then(|s| self.applied_presets.get(s))
    }

    fn forget_applied(&mut self, preset: &Path) {
        self.applied_presets.retain(|_, p| p != preset);
    }

    /// The presets whose tiles are on screen (and a row ahead); thumbnails
    /// are made for those only.
    pub fn set_visible_presets(&mut self, range: std::ops::Range<usize>) {
        if self.visible_presets.as_ref() != Some(&range) {
            self.visible_presets = Some(range);
            self.mark(dirty::PREVIEWS);
        }
    }

    pub fn rename_preset(&mut self, preset: &PresetFile, name: &str) {
        self.mark(dirty::PRESETS);
        if name == preset.name() {
            return;
        }
        match self.preset_library.rename(preset, name) {
            Ok(renamed) => {
                self.previews.move_preset(&preset.path, &renamed.path);
                for applied in self.applied_presets.values_mut().filter(|p| **p == preset.path) {
                    *applied = renamed.path.clone();
                }
            }
            Err(error) => self.report(&error),
        }
        self.refresh_presets();
    }

    pub fn delete_preset(&mut self, preset: &PresetFile) {
        self.forget_applied(&preset.path);
        if let Err(error) = self.preset_library.delete(preset) {
            self.report(&error);
        }
        self.refresh_presets();
    }

    /// Writes a copy wherever the user picked, byte for byte.
    pub fn export_preset(&mut self, preset: &PresetFile, destination: &Path) {
        let copied = self.preset_library.read(preset).and_then(|data| crate::session::write_atomic(destination, &data));
        if let Err(error) = copied {
            self.report(&error);
            self.refresh_presets();
        }
    }

    // MARK: Cropping

    /// Shows the whole developed photograph, without the border, to crop it.
    pub fn begin_crop(&mut self) {
        if self.cropping() || self.browsing() || self.image.is_none() || self.image_size.is_zero() {
            return;
        }
        self.hold_original(false);
        // The straighten dial takes the label's place: a stock being tried is kept.
        self.end_tray(true);
        self.crop_session = Some(CropSession::new(self.state.clone(), self.shown_image_size(), self.rotation(), self.state.flip()));
        self.mark(dirty::CROP | dirty::CANVAS | dirty::CHROME | dirty::LAYOUT | dirty::STRIP);
    }

    /// Done applies the crop, and any rotation while cropping, as one undo
    /// step. Cancel restores the rotation and keeps the previous crop.
    pub fn end_crop(&mut self, apply: bool) {
        // A crop too small for the Longest side stays a draft, with its error shown.
        if apply && matches!(self.crop_draft_size(), Some(Err(spektrafilm_io::image_size::SizeError::TooLarge { .. }))) {
            self.mark(dirty::CROP);
            return;
        }
        let Some(session) = self.crop_session.take() else { return };
        let rotation = session.start.value("io.rotate_cw").clone();
        let flip = session.start.value(state::FLIP).clone();
        if apply {
            let mut previous = self.state.clone();
            previous.crop = session.start.crop;
            previous.crop_name = session.start.crop_name.clone();
            json::set(&mut previous.params, "io.rotate_cw", rotation);
            json::set(&mut previous.params, state::FLIP, flip);
            let mut next = self.state.clone();
            session.put(&mut next);
            if next != previous {
                self.register_undo(previous, "Crop");
            }
            self.replace_state(next);
        } else if !json::same(self.state.value("io.rotate_cw"), &rotation) || !json::same(self.state.value(state::FLIP), &flip) {
            let mut next = self.state.clone();
            json::set(&mut next.params, "io.rotate_cw", rotation);
            json::set(&mut next.params, state::FLIP, flip);
            self.replace_state(next);
        }
        // Cropping kept a held frame's solve or a pending match's from
        // starting.
        self.release_held();
        self.reconcile_brightness_match();
        self.render_after_match();
        self.settle_outputs();
        self.mark(dirty::CROP | dirty::CANVAS | dirty::CHROME | dirty::LAYOUT | dirty::STRIP);
        self.zoom(true);
    }

    pub fn crop_changed(&mut self) {
        self.mark(dirty::CANVAS | dirty::CROP);
    }

    // MARK: Opening

    pub fn open(&mut self, path: &Path) {
        self.explicit_open_requested = true;
        self.open_restoring(path, None);
    }

    fn open_restoring(&mut self, path: &Path, session: Option<EditorSession>) {
        // A stock being tried is kept, as by a click outside the tray.
        self.end_tray(true);
        if std::fs::File::open(path).is_err() {
            self.prefs.recent_files.retain(|p| !crate::session::same_path(p, path));
            self.prefs.save();
            self.error = Some(format!("“{}” can’t be opened. It may have been moved or deleted.", file_name(path)));
            self.mark(dirty::ERROR | dirty::CHROME);
            return;
        }
        // Its thumbnail is filed from the develop on screen, which is kept
        // for it too.
        let thumbnail = self.open_thumbnail(true);
        let kept = self.kept.take().filter(|k| k.revision == self.revision && k.generation == self.source_generation && self.preview_current);
        let left = self.library_item();
        // A session restored at launch, rather than the library's edits.
        let at_launch = session.is_some();
        // Its folder's library opens it, saving the one before: the edits
        // come from its sidecar, as a restored session's do.
        let (path, session) = self.library_opening(path, session);
        self.leave_stale_compare();
        if let (Some(kept), Some((key, loose))) = (kept, left.and_then(|item| self.kept_key(&item))) {
            // In memory as it is until it's been made smaller: going straight
            // back shows it at once.
            if let Some(picture) = self.image.clone().filter(|p| p.id == kept.picture) {
                self.ahead.keep(key.clone(), ahead::Screen { picture, size: Size::new(kept.photo.0, kept.photo.1) });
            }
            std::thread::spawn(move || {
                let Some((rgba, w, h, space, size)) = kept.file(&key, loose.as_deref()).and_then(|file| KeptDevelop::read(&file)) else { return };
                let picture = Picture::new(rgba, w, h).in_display_space(&space);
                host::post(move |model: &mut Model| model.ahead.keep(key, ahead::Screen { picture, size }));
            });
        }
        if let Some(thumbnail) = thumbnail {
            thumbnail.file();
        }
        // It opens on its own last develop, if one was kept for these edits.
        let kept_key = self.library_item().and_then(|item| self.kept_key(&item));
        // The developed thumbnail stands in until then, if it's been made:
        // read now (a few ms), so the window's next frame shows it rather
        // than an empty canvas. A restored session tries its saved frame
        // first, then reads it off the UI thread.
        let stand_in_key = self.library_item().and_then(|item| self.filed_key(crate::edited_store::thumbnails(), &item));
        // For exactly its edits, in memory or on disk, it shows at once and
        // without a tag; it's developed whole once it's been looked at.
        let screen = kept_key.as_ref().filter(|_| !at_launch).and_then(|(key, _)| self.ahead.screen(key));
        let screen_on_disk = screen.is_none() && !at_launch && kept_key.as_ref().is_some_and(|(key, _)| crate::edited_store::renders().contains(key));
        // Developed before by an older engine, it opens on that.
        let kept_before = || kept_key.as_ref().and_then(|(_, loose)| loose.as_ref()).is_some_and(|loose| crate::edited_store::renders().previous(loose).is_some());
        let without_film = session.as_ref().map_or(self.new_photos_without_film(), |s| s.state.undeveloped);
        let first_view = !at_launch && !without_film && screen.is_none() && !screen_on_disk && self.has_first_view(&path) && !kept_before();
        self.first_view_shown = false;
        let flipping = !at_launch && self.opened.replace(Instant::now()).is_some_and(|last| last.elapsed() < ahead::FLIP);
        self.ahead.paused = false;
        self.late_placeholder = None;
        self.placeholder_exact = false;
        self.stand_in = None;
        self.remembered_developers.clear();
        self.pending_plugin = None;
        let path = path.as_path();
        self.source = Some(path.to_path_buf());
        self.image = None;
        self.shown_frame = None;
        self.placeholder = None;
        self.camera_picture = None;
        self.source_size = (0, 0);
        self.working_size = Size::ZERO;
        self.preview_scale = 1.0;
        self.size_error = None;
        self.preview_current = false;
        self.showing_cached_preview = false;
        self.render_failed = false;
        self.develop_error = None;
        if screen.is_none() {
            self.update_histogram();
        }
        if self.film_histogram.take().is_some() {
            self.mark(dirty::TONE_GRAPH);
        }
        self.interaction_start = None;
        self.crop_session = None;
        self.original = None;
        self.original_cache = None;
        self.original_loading = false;
        self.original_failed = false;
        self.holding_original = false;
        self.cancel_brightness_match();
        self.drop_held("open");
        self.brightness_failure = None;
        self.next_generation();
        self.forget_negative();
        self.forget_retouch();
        let generation = self.source_generation;
        crate::trace::event("open", || json!({"generation": generation, "name": file_name(path)}));
        let restoring = session.is_some();
        let fit = session.as_ref().map_or(true, |s| s.fit_image);
        let stand_in_key = match stand_in_key {
            Some(_) if screen.is_some() => None,
            Some((key, loose)) if !at_launch => {
                self.stand_in = stand_in(&key, loose.as_deref());
                crate::trace::event("stand_in", || json!({"shown": self.stand_in.is_some()}));
                None
            }
            key => key,
        };
        if self.prefs.fresh_edits {
            self.custom_film_format = false;
        }
        if let Some(session) = session {
            let mut restored = session.state;
            restored.params = self.restored_session_params(&restored.params);
            // Sessions from before it was a preference carried it per photograph.
            if self.prefs.limit_preview.is_none() && restored.limit_preview {
                self.prefs.limit_preview = Some(true);
                self.prefs.save();
            }
            self.state = self.with_preferences(restored);
        } else {
            // The exposure set above the previous photograph's match carries
            // with Keep the previous edits; the match is solved anew.
            let previous_offset = json::number(self.state.value(state::PREP_EXPOSURE)) - self.state.brightness_match.as_ref().and_then(|m| m.ev).unwrap_or(0.0);
            if self.prefs.fresh_edits {
                // Film/paper and output preferences belong to the workflow;
                // the previous photograph's Prep, Lab and Post edits do not.
                let retained: Vec<(&str, Value)> = [state::SIZE_TARGET, "io.output_color_space", "io.output_cctf_encoding"]
                    .into_iter()
                    .map(|path| (path, self.state.value(path).clone()))
                    .collect();
                self.state.params = self.defaults.clone();
                for (path, value) in retained {
                    if !value.is_null() {
                        json::set(&mut self.state.params, path, value);
                    }
                }
                let positive = self.stocks.iter().find(|s| !s.paper && s.id == self.state.film).is_some_and(|s| s.positive);
                json::set(&mut self.state.params, "io.scan_film", Value::Bool(positive));
                self.state.border = BorderSettings::default();
            }
            json::set(&mut self.state.params, "io.rotate_cw", json::num(0.0));
            json::set(&mut self.state.params, state::FLIP, Value::Bool(false));
            // How one file's colours are read never carries over to the next.
            let interpretation = json::get(&self.defaults, "io.input_interpretation").clone();
            if !interpretation.is_null() {
                json::set(&mut self.state.params, "io.input_interpretation", interpretation);
            }
            // Lens corrections are per photograph: on for a new one, for the
            // lens picked for others made with the same.
            let mut params = std::mem::take(&mut self.state.params);
            self.start_lens(path, &mut params);
            self.state.params = params;
            self.state.crop = CropSettings::default();
            self.state.crop_name = None;
            self.state.repairs.clear();
            self.state.dodge_burn.clear();
            self.state.brightness_match = self.new_match();
            self.state.undeveloped = self.new_photos_without_film();
            self.state.developer = None;
            if !self.prefs.fresh_edits {
                let (low, high) = state::PREP_EXPOSURE_RANGE;
                json::set(&mut self.state.params, state::PREP_EXPOSURE, json::num(previous_offset.clamp(low, high)));
            }
            self.state = self.with_preferences(self.state.clone());
        }
        self.is_raw = is_raw(path);
        if let Some(plugin_id) = self.active_plugin().map(|p| p.id().to_owned()) {
            self.ensure_plugin_catalog(&plugin_id);
        }
        self.open_lens();
        // Changes to several photographs (Paste Edits, Duplicate) stay undoable.
        library_map::drop_editor_steps(&mut self.undo.undo);
        library_map::drop_editor_steps(&mut self.undo.redo);
        self.zoom(fit);
        self.prefs.note_recent(path);
        self.prefs.save();
        host::note_recent_document(path);
        self.status = if self.ready { String::new() } else { "Starting…".into() };
        self.mark(dirty::ALL & !dirty::ERROR);
        // Check the exact developed frame before decoding the raw placeholder.
        let path = path.to_path_buf();
        let state = self.render_state();
        self.input_colour = Value::Null;
        self.lens_supported = false;
        self.database_lens = None;
        // Passed quickly on its developed thumbnail, it isn't swapped for the
        // camera's preview, which looks different, until it stays.
        let current = self.open_generation.clone();
        let left = move || current.load(std::sync::atomic::Ordering::Relaxed) != generation;
        let screen_key = kept_key.as_ref().map(|(key, _)| key.clone());
        let late = flipping && self.stand_in.is_some();
        if late && !screen_on_disk {
            #[cfg(test)]
            let background = host::testing::background();
            let (path, left) = (path.clone(), left.clone());
            self.late_placeholder = Some(Box::new(move || {
                #[cfg(test)]
                let _background = background;
                if !left() && let Some((picture, size)) = crate::thumbnail::placeholder(&path) {
                    host::post(move |model: &mut Model| model.show_placeholder(picture, size, generation));
                }
            }));
        }
        let shown = screen.is_some();
        #[cfg(test)]
        let background = host::testing::background();
        let fallback = move || {
            if shown || left() {
                return;
            }
            #[cfg(test)]
            let _background = background;
            if let Some(picture) = stand_in_key.and_then(|(key, loose)| stand_in(&key, loose.as_deref())) {
                host::post(move |model: &mut Model| model.show_stand_in(picture, generation));
            }
            let exact = kept_key.as_ref().filter(|(key, _)| crate::edited_store::renders().contains(key));
            if let Some((key, _)) = exact
                && let Some((picture, size)) = KeptDevelop::load(key, None)
            {
                let (key, screen) = (key.clone(), ahead::Screen { picture, size });
                return host::post(move |model: &mut Model| {
                    model.ahead.keep(key, screen.clone());
                    if generation == model.source_generation && model.image.is_none() {
                        model.show_exact_screen(screen);
                    }
                });
            }
            let kept = kept_key.and_then(|(key, loose)| KeptDevelop::load(&key, loose.as_deref()));
            let developed = kept.is_some();
            if let Some((picture, size)) = kept.or_else(|| (!late).then(|| crate::thumbnail::placeholder(&path)).flatten()) {
                crate::trace::event("placeholder", || json!({"generation": generation, "developed": developed}));
                host::post(move |model: &mut Model| model.show_placeholder(picture, size, generation));
            }
        };
        // Only the photograph a launch restores can be in it; reading it for
        // another would wait behind the last one's save.
        if self.state.undeveloped {
            self.load_camera_picture(camera_picture::PIXELS);
        } else if at_launch && !self.uses_external_developer() && let Some(paths) = self.paths.clone() {
            let expected = state.rendered();
            self.preview_cache.load(self.source.clone().unwrap(), state, paths, move |frame| {
                if let Some(frame) = frame {
                    let size = Size::new(frame.photo_width, frame.photo_height);
                    let source_size = (frame.source_width as u32, frame.source_height as u32);
                    let working = Size::new(frame.working_width, frame.working_height);
                    let scale = (frame.width as f64 / frame.working_width).min(1.0);
                    let (raw, lens_supported, database_lens) = (frame.raw, frame.lens_correction_supported, frame.lens_correction_lens);
                    let parts = frame.lens_correction_parts;
                    let picture = Picture::new(Arc::unwrap_or_clone(frame.pixels), frame.width, frame.height).in_display_space(&frame.display_space);
                    host::post(move |model: &mut Model| {
                        if generation != model.source_generation || model.image.is_some() || model.closing { return; }
                        if model.render_state().rendered() != expected { std::thread::spawn(fallback); return; }
                        model.image = Some(picture); model.image_size = size; model.is_raw = raw; model.lens_supported = lens_supported; model.database_lens = database_lens;
                        (model.lens.distortion, model.lens.vignetting) = parts;
                        model.source_size = source_size; model.working_size = working; model.preview_scale = scale;
                        model.showing_cached_preview = true; model.placeholder = None; model.stand_in = None; model.hide_activity();
                        model.shown_frame = Some(FrameTag { request: 0, revision: model.revision, generation, kind: FrameKind::Cached });
                        #[cfg(test)]
                        model.frame_log.extend(model.shown_frame);
                        model.update_histogram();
                        model.mark(dirty::CANVAS | dirty::STATUS | dirty::INSPECTOR);
                    });
                } else { fallback(); }
            });
        } else {
            std::thread::spawn(fallback);
        }
        self.changed_with_cache(!restoring);
        self.as_opened = true;
        self.first_view_due = first_view;
        self.screen_key = screen_key;
        self.develop_tag = false;
        host::after(ahead::TAG_AFTER, move |model: &mut Model| {
            if generation == model.source_generation {
                model.develop_tag = true;
                model.mark(dirty::CANVAS);
            }
        });
        if let Some(screen) = screen {
            self.show_exact_screen(screen);
        }
        self.hold_opened(shown || screen_on_disk, flipping);
    }

    /// Another photograph, or none, is open: what was asked for the last one
    /// is no longer wanted.
    fn next_generation(&mut self) {
        self.drop_first_view();
        self.source_generation += 1;
        self.deferred_profile = None;
        self.previews.trial = None;
        self.external_preview_cache.clear();
        self.open_generation.store(self.source_generation, std::sync::atomic::Ordering::Relaxed);
    }

    /// Files the open photograph's thumbnail from its preview, as the grid
    /// shows (`showGrid`): its edits are saved first. Returns the key being
    /// filed, if any.
    pub fn file_open_thumbnail(&mut self) -> Option<String> {
        let thumbnail = self.open_thumbnail(true)?;
        let key = thumbnail.key.clone();
        thumbnail.file();
        Some(key)
    }

    /// Files the open photograph's thumbnail from its settled preview if its
    /// edits are already saved (or it has none), without writing a sidecar.
    /// Returns the key being filed, if any.
    pub fn file_settled_open_thumbnail(&mut self) -> Option<String> {
        let thumbnail = self.open_thumbnail(false)?;
        let key = thumbnail.key.clone();
        thumbnail.file();
        Some(key)
    }

    /// The open photograph's thumbnail to file, under the Mac's conditions
    /// (`saveOpenThumbnail`): its develop settled for the edits shown (no
    /// interactive frame, no crop under way, no brightness match waiting),
    /// and those edits saved, so the thumbnail is filed under their look;
    /// without stored edits, only when it shows what a new photograph opens
    /// with. When `save` is true, saves unsaved edits first; otherwise only
    /// syncs in-memory state and skips if unsaved edits are still pending.
    fn open_thumbnail(&mut self, save: bool) -> Option<OpenThumbnail> {
        let item = self.library_item()?;
        let settled = self.preview_current && !self.showing_interactive_frame && self.crop_session.is_none() && !self.brightness_match_pending() && self.previews.tray.is_none() && self.lens.list.is_none();
        let kept = self.kept.as_ref().filter(|k| settled && k.revision == self.revision && k.generation == self.source_generation)?;
        let (pixels, width, height, wide) = (kept.pixels.clone(), kept.width, kept.height, crate::picture::is_wide(&kept.space));
        if self.library_blocked() {
            return None;
        }
        if save {
            self.library_save();
        } else {
            self.library_sync();
        }
        let library = self.shelf.library.as_ref()?;
        if library.open_item() != Some(&item) || library.unsaved() {
            return None;
        }
        let file = library.file(&item)?;
        let look = match library.look(&item) {
            Some(look) => look,
            None if !library.open_edited()
                && library.state().is_some_and(|s| Some(negs_library::thumbnail::unedited_look(s).as_str()) == library.unedited_look_of(&item.photo)) =>
            {
                library.unedited_look_of(&item.photo)?
            }
            None => return None,
        };
        // An external image without saved edits must never overwrite the
        // cache for the default Film look (e.g. sidecars turned off).
        if self.uses_external_developer() && library.stored_developer(&item).is_none() {
            return None;
        }
        let look = self.cache_look(&item, look)?;
        let key = crate::edited_store::thumbnails().key(file, &item, &look)?;
        let loose = crate::edited_store::Store::loose_key(file, &item, &look);
        let finish = crate::thumb_compose::Finish::of(
            &self.state,
            self.engine_paths().map(|p| p.data.clone()),
            spektrafilm_io::film120::seed_from_path(&item.photo),
        );
        Some(OpenThumbnail { item, pixels, width, height, wide, crop: self.state.crop, finish, key, loose })
    }

    /// The name `item`'s kept develop is filed under, with its edits as saved.
    pub fn kept_key(&self, item: &negs_library::Item) -> Option<(String, Option<String>)> {
        self.filed_key(crate::edited_store::renders(), item)
    }

    /// The name `item`'s kept develop or developed thumbnail (`store`) is
    /// filed under, with its edits as saved, and its loose key.
    fn filed_key(&self, store: &crate::edited_store::Store, item: &negs_library::Item) -> Option<(String, Option<String>)> {
        let library = self.shelf.library.as_ref()?;
        let file = library.file(item)?;
        // Without edits and without a film there's no develop to file.
        let look = library.look(item).or(library.unedited_look_of(&item.photo))?;
        let look = self.cache_look(item, look)?;
        let key = store.key(file, item, &look)?;
        Some((key, crate::edited_store::Store::loose_key(file, item, &look)))
    }

    fn show_stand_in(&mut self, picture: Picture, generation: u64) {
        if generation != self.source_generation || self.image.is_some() || self.placeholder.is_some() {
            return;
        }
        self.stand_in = Some(picture);
        self.mark(dirty::CANVAS);
    }

    fn show_placeholder(&mut self, picture: Picture, size: Size, generation: u64) {
        // The camera's preview can come in after its first view.
        if generation != self.source_generation || self.image.is_some() || self.first_view_shown {
            return;
        }
        self.stand_in = None;
        self.placeholder_size = size;
        if self.state.undeveloped {
            self.camera_picture = Some((picture.clone(), size));
        }
        self.placeholder = Some(picture);
        self.mark(dirty::CANVAS | dirty::INSPECTOR | dirty::STATUS);
        if self.state.undeveloped {
            self.update_histogram();
            self.pump_ahead();
        }
    }

    // MARK: Original

    /// Decodes the original ahead of a press, such as when the pointer
    /// reaches the button.
    pub fn prepare_original(&mut self) {
        self.drop_stale_original();
        // Compare draws the original from its pixels, which leave memory
        // once it's left (`leave_compare`): a held original needs only its texture.
        if self.comparison().is_some_and(|c| c.against_original())
            && !self.original_loading
            && self.original_cache.as_ref().is_some_and(|(_, picture)| !picture.has_pixels())
        {
            self.original_cache = None;
        }
        if self.can_show_original() && self.original_cache.is_none() {
            self.load_original();
        }
    }

    /// Shows the original in place of the developed photograph while held.
    /// The canvas keeps its crop, rotation, and border.
    pub fn hold_original(&mut self, held: bool) {
        if !held || !self.can_show_original() {
            if self.holding_original || self.original.is_some() {
                self.holding_original = false;
                self.original = None;
                self.mark(dirty::CANVAS | dirty::STATUS);
            }
            return;
        }
        if self.holding_original {
            return;
        }
        self.holding_original = true;
        self.mark(dirty::CANVAS | dirty::STATUS);
        self.drop_stale_original();
        if let Some((_, cached)) = &self.original_cache {
            self.original = Some(cached.clone());
            return;
        }
        self.load_original();
    }

    /// What the original's decode depends on: the RAW development (white
    /// balance, lens corrections), how other files' colours are read, the
    /// preview limit and the output space.
    fn original_key(&self) -> Value {
        let params = self.render_state().params;
        let io = &params["io"];
        json!([io["raw_white_balance"], io["lens_correction"], io["input_interpretation"], io["input_color_space"],
            io["input_cctf_decoding"], io["output_color_space"], io["output_cctf_encoding"], self.state.limit_preview, self.shows_camera_jpeg()])
    }

    fn drop_stale_original(&mut self) {
        if self.original_cache.as_ref().is_some_and(|(key, _)| *key != self.original_key()) && !self.original_loading {
            self.original_cache = None;
        }
    }

    /// Decodes at the developed preview's resolution, so it is as sharp at
    /// actual size.
    fn load_original(&mut self) {
        if self.original_loading {
            return;
        }
        let (Some(source), Some(image)) = (self.source.clone(), &self.image) else { return };
        // Never above the source's own resolution: Image Size can enlarge the preview.
        let source_long = self.source_size.0.max(self.source_size.1);
        let max_pixels = if source_long > 0 { image.width.max(image.height).min(source_long) } else { image.width.max(image.height) };
        let generation = self.source_generation;
        let key = self.original_key();
        self.original_loading = true;
        self.original_failed = false;
        let name = file_name(&source);
        let finish = move |model: &mut Model, picture: Result<Picture>| {
            if generation != model.source_generation {
                return;
            }
            model.original_loading = false;
            match picture {
                Ok(picture) => {
                    model.original_cache = Some((key, picture.clone()));
                    model.mark(dirty::COMPARE);
                    if model.holding_original {
                        model.original = Some(picture);
                        model.mark(dirty::CANVAS | dirty::STATUS);
                    }
                }
                Err(_) => {
                    model.original_failed = true;
                    model.mark(dirty::COMPARE);
                    if model.holding_original {
                        model.holding_original = false;
                        model.status = format!("The original of {name} couldn’t be shown");
                        model.mark(dirty::CANVAS | dirty::STATUS);
                    }
                }
            }
        };
        if let Some(jpeg) = self.camera_jpeg().filter(|_| self.shows_camera_jpeg()) {
            // The camera's JPEG, laid over the RAW's frame (`loadCameraPicture`).
            let frame = (image.width, image.height);
            std::thread::spawn(move || {
                let picture = crate::thumbnail::original(&jpeg, max_pixels).and_then(|(rgba, width, height)| {
                    let placed = compare::over_frame(&rgba, width, height, frame);
                    placed.map(|(rgba, w, h)| Picture::kept(rgba, w, h)).ok_or_else(|| anyhow!("The camera JPEG couldn’t be read"))
                });
                host::post(move |model| finish(model, picture));
            });
        } else if self.is_raw {
            // RAW: the helper decodes it with no film, framed like the engine.
            let Some(engine) = self.engine.clone() else { return };
            let buffer = FrameBuffer::new(engine.directory(), "original.rgba");
            let command = json!({
                "command": "original", "input": source.clone(), "source_generation": generation,
                "params": self.render_state().params, "limit_preview": self.state.limit_preview,
                "preview_path": buffer.path(),
            });
            engine.request(command, engine::timeout_for("original"), move |result| {
                let picture = result.and_then(|(_, r)| {
                    Picture::from_kept(buffer.take()?, json::number(&r["width"]) as u32, json::number(&r["height"]) as u32)
                        .map(|p| p.in_display_space(json::string(&r["display_color_space"])))
                });
                host::post(move |model| finish(model, picture));
            });
        } else {
            let path = source.clone();
            std::thread::spawn(move || {
                let picture = crate::thumbnail::original(&path, max_pixels).map(|(rgba, width, height)| Picture::kept(rgba, width, height));
                host::post(move |model| finish(model, picture));
            });
        }
    }

    // MARK: Previews

    /// Settings › Film, paper and preset previews. Off shows the menus and
    /// the plain preset list, and frees the thumbnails here and in the engine.
    pub fn set_previews(&mut self, on: bool) {
        if self.prefs.previews == on {
            return;
        }
        // The tray goes, keeping the stock being tried.
        if !on {
            self.end_tray(true);
        }
        self.prefs.previews = on;
        self.prefs.save();
        if !on && self.previews.clear() {
            if let Some(engine) = &self.engine {
                engine.request(json!({"command": "release_thumbnails"}), engine::timeout_for("release_thumbnails"), |_| {});
            }
        }
        self.mark(dirty::STRUCTURE | dirty::PRESETS | dirty::PREVIEWS);
    }

    /// The paper lock on "printed on". The film tiles show what a
    /// click would develop, so they follow it: their keys include the paper.
    pub fn set_keep_paper(&mut self, on: bool) {
        if self.prefs.keep_paper != on {
            self.prefs.keep_paper = on;
            self.prefs.save();
            self.mark(dirty::PREVIEWS);
        }
    }

    /// Whether any thumbnails are on screen.
    pub fn previews_on_screen(&self) -> bool {
        self.tray_shown().is_some() || self.preset_thumbnails_shown()
    }

    /// Whether the Presets list, with its thumbnails, is on screen.
    fn preset_thumbnails_shown(&self) -> bool {
        self.prefs.previews && self.inspector_visible && self.pane() == Pane::Presets && !self.cropping()
    }

    /// The main preview has nothing to do: thumbnails may use the engine.
    fn previews_may_render(&self) -> bool {
        if self.state.undeveloped {
            return self.ready && !self.closing && !self.rendering && self.matched_for_films();
        }
        self.ready
            && !self.closing
            && !self.rendering
            && !self.pending_render
            && !self.interacting()
            && self.image.is_some()
            && (self.preview_current || self.render_failed || self.deferred_profile == Some((self.revision, self.source_generation)))
    }

    /// The thumbnails on screen, in the order they're made, with their keys
    /// and requests: the open grids top to bottom, then the presets once the
    /// engine has checked them all.
    fn wanted_previews(&self) -> Vec<(Target, previews::Key, Value)> {
        let Some(source) = &self.source else { return vec![] };
        let generation = self.source_generation;
        let state = self.render_state();
        let mut wanted = vec![];
        // The open tray's tiles in its order, the favourites first (each
        // once); while searching, only the matches.
        if let Some(paper) = self.tray_shown() {
            let mut listed: Vec<String> = vec![];
            for entry in self.tray_sections().into_iter().flat_map(|s| s.stocks) {
                if listed.contains(&entry.id) {
                    continue;
                }
                if self.state.developer.is_some() && !paper {
                    if let Some(command) = self.external_tile_command(&entry.id, source, generation) {
                        wanted.push((Target::Stock { id: entry.id.clone(), paper: false }, previews::Key::new(generation, &command), command));
                        listed.push(entry.id);
                    }
                    continue;
                }
                if paper && crate::tray_rules::is_scanner_tile(&entry.id) {
                    let command = previews::scanner_command(&state, &entry.id, source, generation);
                    wanted.push((Target::Stock { id: entry.id.clone(), paper: true }, previews::Key::new(generation, &command), command));
                    listed.push(entry.id);
                    continue;
                }
                let Some(stock) = self.stocks.iter().find(|s| s.paper == paper && s.id == entry.id) else { continue };
                let command = self.tile_command(&state, stock, source, generation);
                wanted.push((Target::Stock { id: stock.id.clone(), paper }, previews::Key::new(generation, &command), command));
                listed.push(entry.id);
            }
        }
        let checking = self.presets.iter().any(|p| matches!(self.preset_status.get(p), None | Some(PresetStatus::Checking)));
        if self.preset_thumbnails_shown() && !checking {
            let visible = self.visible_presets.clone().unwrap_or(0..0);
            let valid: Vec<(&PresetFile, &str, &Value, &PresetStatus)> = self
                .presets
                .iter()
                .enumerate()
                .filter(|(i, _)| visible.contains(i))
                .map(|(_, p)| p)
                .filter_map(|p| match self.preset_status.get(p) {
                    Some(status @ PresetStatus::Valid { text, white_balance, .. }) => Some((p, text.as_str(), white_balance, status)),
                    _ => None,
                })
                .collect();
            let photo = state.value("io.raw_white_balance");
            let kept_white_balance = |p: &(&PresetFile, &str, &Value, &PresetStatus)| (!p.2.is_null()).then(|| p.2.clone());
            for (preset, text, _, status) in previews::render_order(valid, self.is_raw, kept_white_balance, photo) {
                let command = previews::preset_command(text, &state, source, generation);
                let replaced = self.preset_replaces(status, &state);
                wanted.push((Target::Preset(preset.path.clone()), previews::preset_key(&command, &replaced, generation), command));
            }
        }
        wanted
    }

    /// What of `state` a preset's thumbnail can't depend on: the params
    /// applying it overwrites, and the film and paper it brings.
    fn preset_replaces(&self, status: &PresetStatus, state: &EditState) -> previews::Replaced {
        let PresetStatus::Valid { film, paper, includes, takes, .. } = status else { return Default::default() };
        let includes = includes.as_ref();
        let brings = |key: &str| includes.is_none_or(|i| i[key] == Value::Bool(true));
        let under = |path: &str, prefix: &str| path.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
        let mut params = takes.clone();
        if crate::negative::is_negative(state) {
            // It keeps its film and how it's read, and its Prep. The paper
            // decides whether it's balanced anew, and the lab scanner how.
            let kept = self.catalog["preset_kept_negative"].as_array();
            let kept: Vec<&str> = kept.into_iter().flatten().filter_map(Value::as_str).chain(["prep", "lab_scan.active", crate::negative::LAB_AUTO]).collect();
            params.retain(|path| !kept.iter().any(|kept| under(path, kept)));
            return previews::Replaced { params, film: false, paper: false };
        }
        let (film_brought, paper_brought) = (brings("film"), brings("paper"));
        // Another film or paper brings its own presets where the choice
        // doesn't say (`presets::apply_on`); a whole preset takes them all.
        if let Some(includes) = includes {
            let unticked: Vec<&str> = includes
                .as_object()
                .into_iter()
                .flat_map(|groups| groups.values())
                .filter_map(|group| group["except"].as_array())
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let mut reset: Vec<String> = vec![];
            if film_brought && *film != state.film {
                reset.push(crate::edits::FILM_DEVELOPMENT.into());
                reset.extend(state::DIR_HALATION_STOCK_PATHS.iter().map(|p| p.to_string()));
                reset.extend(state::GRAIN_STOCK_FIELDS.iter().map(|f| format!("film_render.grain.{f}")));
            }
            if paper_brought && *paper != state.paper {
                reset.push(crate::edits::PRINT_DEVELOPMENT.into());
            }
            params.extend(reset.into_iter().filter(|path| !unticked.iter().any(|u| under(path, u) || under(u, path))));
        }
        previews::Replaced { params, film: film_brought, paper: paper_brought }
    }

    /// Updates thumbnails and schedules the next Film or preset tile.
    pub fn pump_previews(&mut self) -> bool {
        self.pump_previews_with_visible_profiles(None)
    }

    /// The tray supplies its current viewport before dispatching external work.
    pub fn pump_tray_previews(&mut self, visible_profiles: &[&str]) -> bool {
        self.pump_previews_with_visible_profiles(Some(visible_profiles))
    }

    /// Stops thumbnail clients and invalidates their tiles after a catalog reload.
    pub fn invalidate_external_thumbnails(&mut self) {
        self.plugins.clear_thumbnail_clients();
        self.previews.clear_external();
        if self.uses_external_developer() && self.previews.trial.take().is_some() {
            self.mark(dirty::CANVAS);
        }
        self.mark(dirty::PREVIEWS);
    }

    fn external_thumbnail_context(&self) -> Option<(String, i32, bool)> {
        self.active_developer().map(|dev| (dev.plugin.clone(), self.rotation(), self.state.flip()))
    }

    fn pump_previews_with_visible_profiles(&mut self, visible_profiles: Option<&[&str]>) -> bool {
        if !self.prefs.previews {
            return false;
        }
        if self.state.undeveloped {
            self.reconcile_brightness_match();
        }
        let context = self.external_thumbnail_context();
        let mut changed = self.previews.external_context != context;
        if changed {
            self.previews.clear_external();
            self.previews.external_context = context.clone();
        }
        let mut next = None;
        let mut external = vec![];
        for (target, key, command) in self.wanted_previews() {
            let profile = context.is_some() && matches!(target, Target::Stock { paper: false, .. });
            let thumb = if profile { self.previews.external_thumb_mut(&target) } else { self.previews.thumb_mut(&target) };
            let (needs, look) = thumb.mark(&key);
            changed |= look;
            if needs && profile {
                external.push((target, key, command));
            } else if needs && next.is_none() {
                next = Some((target, key, command));
            }
        }
        if !self.previews_may_render() {
            return changed;
        }
        if let (Some(visible), Some(context)) = (visible_profiles, context) {
            // Stable partition: keep tray order within the visible and offscreen groups.
            external.sort_by_key(|(target, ..)| {
                !matches!(target, Target::Stock { id, .. } if visible.contains(&id.as_str()))
            });
            for (target, key, command) in external {
                if let Some(slot) = self.previews.external_slot(&target) {
                    changed |= self.request_external_thumbnail(slot, &context, target, key, command);
                }
            }
        }
        if self.previews.busy {
            return changed;
        }
        let Some((target, key, mut command)) = next else { return changed };
        let Some(engine) = self.engine.clone() else { return changed };
        self.previews.busy = true;
        self.previews.requests += 1;
        let buffer = FrameBuffer::new(engine.directory(), &format!("thumbnail-{}.rgba", self.previews.requests));
        command["preview_path"] = json!(buffer.path());
        let (color, color_epoch, rotation, flip) = (self.previews.color.clone(), self.previews.color_epoch, self.rotation(), self.state.flip());
        // A stock's tile can stand in for its develop when tried (`try_stock`).
        let stand_in = matches!(target, Target::Stock { .. });
        engine.request(command, engine::timeout_for("thumbnail"), move |result| {
            let bitmap = result.and_then(|(_, r)| {
                let rgba = buffer.take()?;
                let wide = crate::picture::is_wide(json::string(&r["display_color_space"]));
                let (width, height) = (json::number(&r["width"]) as u32, json::number(&r["height"]) as u32);
                let bitmap = previews::Bitmap::from_rgba(&rgba, width, height, wide, color.as_deref(), rotation, flip)?;
                Ok(if stand_in { bitmap.keeping(rgba, width, height, wide) } else { bitmap })
            });
            host::post(move |model: &mut Model| model.thumbnail_finished(target, key, color_epoch, bitmap));
        });
        changed
    }

    fn request_external_thumbnail(
        &mut self,
        slot: usize,
        context: &(String, i32, bool),
        target: Target,
        key: previews::Key,
        command: Value,
    ) -> bool {
        let (plugin, rotation, flip) = context.clone();
        let client = match self.plugins.thumb_client(slot, &plugin) {
            Ok(client) => client,
            Err(error) => {
                eprintln!("thumbnail {target:?}: {error:#}");
                self.previews.external_thumb_mut(&target).show(None, key);
                return true;
            }
        };
        self.previews.external_in_flight[slot] = Some(target.clone());
        self.previews.requests += 1;
        let color = self.previews.color.clone();
        let epoch = self.previews.external_epoch;
        client.request_frame(command, engine::timeout_for("thumbnail"), move |result| {
            let bitmap = result.and_then(|(_, response, raw)| {
                let wide = crate::picture::is_wide(json::string(&response["display_color_space"]));
                let (width, height) = (json::number(&response["width"]) as u32, json::number(&response["height"]) as u32);
                let channels = response["channels"].as_u64().unwrap_or(3) as usize;
                let rgba = crate::plugin::decode_rgba8(raw, width, height, channels)?;
                let bitmap = previews::Bitmap::from_rgba(&rgba, width, height, wide, color.as_deref(), rotation, flip)?;
                Ok(bitmap.keeping(rgba, width, height, wide))
            });
            host::post(move |model: &mut Model| {
                model.previews.external_in_flight[slot] = None;
                if model.closing || !model.prefs.previews {
                    return;
                }
                let context = (plugin, rotation, flip);
                if epoch == model.previews.external_epoch
                    && model.external_thumbnail_context().as_ref() == Some(&context)
                    && model.external_thumbnail_key(&target).as_ref() == Some(&key)
                {
                    let image = match bitmap {
                        Ok(bitmap) => Some(Arc::new(bitmap)),
                        Err(error) => {
                            eprintln!("thumbnail {target:?}: {error:#}");
                            None
                        }
                    };
                    model.previews.external_thumb_mut(&target).show(image, key);
                }
                model.mark(dirty::PREVIEWS);
            });
        });
        false
    }

    fn external_thumbnail_key(&self, target: &Target) -> Option<previews::Key> {
        let Target::Stock { id, paper: false } = target else { return None };
        let generation = self.source_generation;
        let command = self.external_tile_command(id, self.source.as_deref()?, generation)?;
        Some(previews::Key::new(generation, &command))
    }

    fn thumbnail_finished(&mut self, target: Target, key: previews::Key, color_epoch: u64, bitmap: Result<previews::Bitmap>) {
        self.previews.busy = false;
        if self.closing || !self.prefs.previews {
            return;
        }
        // The photograph or display profile changed meanwhile: drop it, the next pump asks again.
        if key.generation == self.source_generation && color_epoch == self.previews.color_epoch {
            let bitmap = match bitmap {
                Ok(bitmap) => {
                    self.decoded = Some(key.generation);
                    Some(Arc::new(bitmap))
                }
                // Leave the placeholder; a later edit retries. Don't spin on a failure.
                Err(error) => {
                    eprintln!("thumbnail {target:?}: {error:#}");
                    None
                }
            };
            self.previews.thumb_mut(&target).show(bitmap, key);
        }
        self.mark(dirty::PREVIEWS);
    }

    /// The canvas moved to a monitor with another profile: thumbnails are
    /// made again through it.
    pub fn set_preview_color(&mut self, color: Option<Arc<crate::icc::Transform>>) {
        if !crate::icc::same_optional(self.previews.color.as_deref(), color.as_deref()) {
            self.previews.color = color;
            self.previews.color_epoch += 1;
            self.previews.clear();
            self.mark(dirty::PREVIEWS);
        }
    }

    // MARK: Rendering

    /// The colour space the preview develops in: the one Save and Export
    /// last used, so editing shows the export's gamut.
    pub fn preview_space(&self) -> &str {
        inspector_view::facts::preview_space(&self.prefs.color_space)
    }

    /// The edit as the helper renders it: in the preview space. Sessions
    /// keep the edit itself; the space is the app's.
    pub fn render_state(&self) -> EditState {
        let mut state = self.state.clone();
        json::set(&mut state.params, "io.output_color_space", Value::String(self.preview_space().into()));
        if self.without_retouching() {
            state.repairs.clear();
            state.dodge_burn.clear();
        }
        state
    }

    /// Develops the preview in `space` from now on, and remembers it for
    /// the next save.
    pub fn choose_preview_space(&mut self, space: &str) {
        if space == self.preview_space() || !COLOR_SPACES.contains(&space) {
            return;
        }
        self.prefs.color_space = space.into();
        self.prefs.save();
        self.changed();
    }

    /// After a save or export picked another colour space, the preview
    /// develops in it. Requests run in order, so the save goes first.
    pub fn follow_preview_space(&mut self) {
        if self.source.is_some() && !self.rendered_space.is_empty() && self.rendered_space != self.preview_space() {
            self.changed();
        }
    }

    fn changed(&mut self) {
        self.changed_with_cache(true);
    }

    fn changed_with_cache(&mut self, invalidate: bool) {
        self.deferred_profile = None;
        self.previews.trial = None;
        // Every edit, undo, redo and new photograph comes here: a held frame
        // is of an older state, and the render scheduled below replaces it.
        self.drop_held("edit");
        self.drop_first_view();
        self.as_opened = false;
        self.develop_hold = None;
        self.schedule_tone_curve();
        if invalidate {
            self.preview_cache.invalidate();
            self.showing_cached_preview = false;
        }
        self.revision += 1;
        crate::trace::event("edit", || json!({"revision": self.revision, "generation": self.source_generation, "interacting": self.interacting()}));
        self.preview_current = false;
        if self.render_failed {
            self.render_failed = false;
            self.develop_error = None;
            self.mark(dirty::CANVAS);
        }
        self.mark(dirty::CHROME | dirty::STATUS);
        if !self.ready || self.source.is_none() || self.closing || self.state.undeveloped {
            return;
        }
        self.schedule_render();
        self.schedule_activity();
    }

    /// Renders run one at a time; edits made meanwhile coalesce into the next.
    fn schedule_render(&mut self) {
        if self.pending_render {
            return;
        }
        self.pending_render = true;
        host::post(|model: &mut Model| {
            model.pending_render = false;
            model.render();
        });
    }

    fn render(&mut self) {
        match self.state.development() {
            state::Development::Original => return,
            state::Development::External(_) => {
                if !self.rendering && !self.closing && self.develop_hold.is_none() {
                    self.render_external();
                }
                return;
            }
            state::Development::Film => {}
        }
        // Before the revision is read: it may move the exposure.
        self.rest_brightness_match();
        if self.develop_hold.is_none() {
            self.start_first_view();
        }
        if self.rendering || self.closing || self.develop_hold.is_some() || self.making_first_view() {
            return;
        }
        let (Some(source), Some(engine)) = (self.source.clone(), self.engine.clone()) else { return };
        let (revision, generation) = (self.revision, self.source_generation);
        // A quick frame's settled render waits for a solve that started
        // after it was scheduled (matching turned on while the quick frame
        // shows, which is no edit at exposure 0): the old exposure never
        // renders at export size. The solve's end settles it
        // (`settle_quick_frame`). The Mac does the same.
        if self.quick_step == Some((revision, generation))
            && !self.preview_current
            && !self.interacting()
            && (self.matching_brightness || self.held.is_some())
        {
            return;
        }
        // A pending brightness match is solved first, on a decode alone, so
        // the old exposure is never rendered (ticket 39). The solve's end
        // renders the matched edit (`render_after_match`). A solve that runs
        // already is waited for even while a slider is pressed or Crop is
        // open, which only keep a new one from starting: a render scheduled
        // by the edit before them would show the old exposure.
        if self.brightness_match_pending() && self.match_decode_failed != Some((revision, generation)) {
            if !self.interacting() && !self.cropping() {
                self.reconcile_brightness_match();
            }
            if self.matching_brightness {
                return;
            }
        }
        let buffer = FrameBuffer::new(engine.directory(), "preview.rgba");
        let state = self.render_state();
        let mut command = json!({
            "command": "render", "input": source, "source_generation": generation,
            "film": state.film, "paper": state.paper, "params": state.params,
            "limit_preview": self.state.limit_preview, "preview_path": buffer.path(),
        });
        state.add_retouching(&mut command);
        // The target describes the cropped photograph; the helper sizes the frame from the crop.
        if self.size_mode() == state::SizeMode::LongestSide && self.state.crop.cropped() {
            let r = self.state.crop.rect;
            command["crop"] = json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height, "angle": self.state.crop.angle});
        }
        // While a slider moves, render only as many pixels as the canvas
        // shows; the frame on release is the export-size one. A discrete
        // edit shows such a frame first, unless the helper can answer
        // quickly anyway: a small photograph, or post adjustments alone.
        let key = reuse_key(&command);
        let epoch = engine.helper_epoch();
        let reuses_output = self.helper_output.as_ref().is_some_and(|(kept, output)| *kept == epoch && json::same(output, &key));
        let frame = (revision, generation);
        let step = render_step(
            self.interacting(),
            host::canvas_scale(),
            self.image_size.width * self.image_size.height,
            self.has_developed_frame(),
            self.quick_step == Some(frame),
            reuses_output,
        );
        // A photograph's first develop is one at screen size, unless that
        // shows already: the helper says if it was small enough to develop
        // whole at once.
        let screen = step == RenderStep::Settled
            && self.image.is_none()
            && !self.shows_exact_screen()
            && !self.interacting()
            && self.quick_step != Some(frame);
        if step == RenderStep::Settled
            && !self.interacting()
            && self.as_opened
            && self.quick_frame == Some(frame)
            && let Some(rest) = self.opened.and_then(|at| ahead::DWELL.checked_sub(at.elapsed()))
        {
            return self.hold_develop(rest);
        }
        let (kind, interactive_scale) = (if screen { FrameKind::Quick } else { step.kind() }, step.interactive_scale());
        if screen {
            command["screen_side"] = json!(crate::sheet_rules::RENDER_LONG_SIDE);
        }
        if let Some(scale) = interactive_scale {
            command["interactive_scale"] = json!(scale);
        }
        self.rendering = true;
        self.mark(dirty::CHROME);
        // The helper replaces its kept output with this render (and keeps
        // none if it fails): forget it now, on this thread, before the
        // request can reach the helper.
        self.helper_output = None;
        #[cfg(test)]
        self.render_log.push(RenderRequest { kind, revision, generation, interactive_scale });
        crate::trace::event("render_request", || json!({"kind": kind.name(), "revision": revision, "generation": generation, "interactive_scale": interactive_scale, "reuses_output": reuses_output}));
        let started = Instant::now();
        let paths = self.paths.clone();
        let comparing = self.comparison().is_some();
        let current = self.open_generation.clone();
        let wanted = move || current.load(std::sync::atomic::Ordering::Relaxed) == generation;
        std::thread::spawn(move || {
            // The rendered-preview cache's name stats the helper and its
            // data files: worked out while the helper renders (ticket 39).
            let cache_key = interactive_scale.is_none().then(|| std::thread::spawn(move || paths.and_then(|paths| rendered_preview::key(&source, &state, &paths))));
            let client = engine.clone();
            engine.request_while(command, engine::timeout_for("render"), wanted, move |result| {
                let whole = screen && result.as_ref().is_ok_and(|(_, r)| !json::boolean(&r["screen_frame"]));
                let kind = if whole { FrameKind::Settled } else { kind };
                let cache_key = cache_key.filter(|_| kind != FrameKind::Quick).and_then(|key| key.join().ok().flatten());
                // The worker sends nothing between this request and its
                // reply, so this is the epoch of the helper that kept it.
                let kept = (kind == FrameKind::Settled && result.is_ok()).then(|| (client.helper_epoch(), key));
                crate::trace::event("render_reply", || match &result {
                    Ok((id, r)) => json!({"kind": kind.name(), "revision": revision, "generation": generation, "request": id,
                        "elapsed_ms": r["elapsed_ms"], "cached_pipeline": r["cached_pipeline"], "pipeline_ms": r["pipeline_ms"],
                        "backend": r["backend"], "width": r["width"], "height": r["height"], "round_trip_ms": engine::elapsed_ms(started)}),
                    Err(error) => json!({"kind": kind.name(), "revision": revision, "generation": generation, "error": format!("{error:#}")}),
                });
                // Read the buffer off the UI thread, before the next render can
                // overwrite it.
                let rendered = result.and_then(|(id, result)| {
                    let (w, h) = (json::number(&result["width"]) as u32, json::number(&result["height"]) as u32);
                    ensure!(w > 0 && h > 0 && w <= crate::picture::MAX_PREVIEW && h <= crate::picture::MAX_PREVIEW, "Invalid preview dimensions");
                    let pixels = buffer.take()?;
                    ensure!(pixels.len() == w as usize * h as usize * 4, "Invalid preview buffer");
                    let cached = cache_key.map(|key| (key, Frame {
                        width: w, height: h, photo_width: json::number(&result["photo_width"]), photo_height: json::number(&result["photo_height"]),
                        source_width: json::number(&result["source_width"]), source_height: json::number(&result["source_height"]),
                        working_width: json::number(&result["working_width"]), working_height: json::number(&result["working_height"]),
                        raw: json::boolean(&result["raw"]), display_space: json::string(&result["display_color_space"]).to_string(),
                        lens_correction_supported: json::boolean(&result["lens_correction_supported"]),
                        lens_correction_lens: result["lens_correction_lens"].as_str().map(str::to_string),
                        lens_correction_parts: (json::boolean(&result["lens_correction_distortion"]), json::boolean(&result["lens_correction_vignetting"])),
                        pixels: Arc::new(pixels.clone()),
                    }));
                    let live = (comparing && cached.is_none()).then(|| pixels.clone());
                    let picture = Picture::new(pixels, w, h).in_display_space(json::string(&result["display_color_space"]));
                    // A long GPU render may have outlived a driver reset.
                    if engine::elapsed_ms(started) > 1500.0
                        && ExportEngine::ran_on_gpu(json::string(&result["backend"]))
                        && host::display_reset_since(std::time::SystemTime::now() - started.elapsed())
                    {
                        return Err(anyhow!("The graphics driver reset while developing the photograph, so this preview was discarded. Edit again to retry."));
                    }
                    Ok(Rendered { id, revision, generation, interactive: interactive_scale.is_some() || kind == FrameKind::Quick, result, picture, cached, live })
                });
                host::post(move |model: &mut Model| {
                    // Renders run one at a time: nothing replaced it since.
                    if kept.is_some() {
                        model.helper_output = kept;
                    }
                    #[cfg(test)]
                    if whole && let Some(request) = model.render_log.last_mut() {
                        request.kind = FrameKind::Settled;
                    }
                    model.render_finished(rendered, revision, generation, kind);
                });
            });
        });
    }

    /// A render is back. Acceptance: a frame of the current photograph and
    /// edit (or any frame while a slider moves) is taken, and the match reads
    /// its `source_size` and `is_raw` at once. A settled frame whose
    /// brightness match is pending would show the old exposure for as long as
    /// the solve and the next render take: it is held instead, with the
    /// previous frame and the activity badge left up, and the solve starts
    /// from it (the helper holds its decode). `release_held` shows it if the
    /// match leaves the render as it is; an edit drops it. Anything else is
    /// presented now.
    ///
    /// A Film quick frame (ticket 28) is accepted whenever its photograph is still
    /// open, so a quick frame of an earlier edit shows while edits keep coming
    /// (Ctrl+Z held, fast clicks); the current edit renders next. It is held
    /// like a settled frame, and the match can start from it. It settles only
    /// through `settle_quick_frame`. A failed quick frame is silent: the
    /// settled render that follows reports the error once.
    fn render_finished(&mut self, rendered: Result<Rendered>, revision: u64, generation: u64, kind: FrameKind) {
        self.rendering = false;
        self.mark(dirty::CHROME);
        // The quick frame is done: the next render settles. Once that ran,
        // failed or not, nothing waits to settle (no retries).
        if (revision, generation) == (self.revision, self.source_generation) {
            match kind {
                FrameKind::Quick => self.quick_step = Some((revision, generation)),
                FrameKind::Settled => self.quick_step = None,
                _ => {}
            }
        }
        let showable = match kind {
            // A stale quick frame mustn't replace the profile the user just
            // picked (its tile may already be standing in on the canvas).
            FrameKind::Quick if !self.uses_external_developer() => !self.closing && generation == self.source_generation,
            _ => self.should_show(revision, generation),
        };
        let accepted = rendered.is_ok() && showable;
        match rendered {
            Ok(rendered) if accepted => {
                let result = &rendered.result;
                self.source_size = (json::number(&result["source_width"]) as u32, json::number(&result["source_height"]) as u32);
                self.is_raw = json::boolean(&result["raw"]);
                let hold = kind != FrameKind::Drag
                    && self.revision == revision
                    && !self.interacting()
                    && !self.cropping()
                    && self.brightness_match_pending();
                crate::trace::event("render_finished", || json!({
                    "revision": revision, "generation": generation, "kind": kind.name(), "ok": true,
                    "shown": !hold, "held": hold, "current_revision": self.revision,
                }));
                if hold {
                    // Replaces a frame held for the same edit (a slider
                    // pressed and let go without a change renders it again).
                    self.held = Some(Held { revision, generation, kind, rendered });
                    self.mark(dirty::STATUS);
                } else {
                    self.drop_held("superseded");
                    self.present(rendered, kind);
                }
            }
            rendered => {
                crate::trace::event("render_finished", || json!({
                    "revision": revision, "generation": generation, "kind": kind.name(), "ok": rendered.is_ok(),
                    "shown": false, "held": false, "current_revision": self.revision,
                }));
                if let Err(error) = rendered
                    && kind != FrameKind::Quick
                    && revision == self.revision
                    && generation == self.source_generation
                    && !self.closing
                {
                    // Said on the canvas, with Try Again (§4.14), not in an alert.
                    self.render_failed = true;
                    self.develop_error = Some(format!("{error:#}"));
                    self.hide_activity();
                    self.status.clear();
                    self.mark(dirty::CANVAS | dirty::STATUS | dirty::CHROME | dirty::STRIP);
                    self.pump_compared();
                }
            }
        }
        if (self.revision != revision || (kind == FrameKind::Drag && !self.interacting())) && !self.closing {
            self.schedule_render();
        }
        // Starts the solve from a frame just held (a quick one too: the
        // helper then holds the decode); shows a held frame whose match is no
        // longer pending.
        self.release_held();
        self.settle_quick_frame();
        self.settle_outputs();
        // The helper may be free of the last photograph's.
        self.pump_ahead();
    }

    /// After a quick frame of the current edit, renders it at its settled
    /// size once nothing holds it: no render running or due, no brightness
    /// solve running and no frame held for one (a match that changes the
    /// exposure is a new edit, with its own quick frame), no slider held.
    /// Called wherever one of these can clear: a render's or a solve's end,
    /// a held frame shown, and the end of an interaction. Does nothing until
    /// all hold. Only an external profile tray defers refinement.
    fn settle_quick_frame(&mut self) {
        if self.quick_step != Some((self.revision, self.source_generation))
            || self.deferred_profile == self.quick_step
            || self.preview_current
            || self.render_failed
            || self.interacting()
            || self.rendering
            || self.pending_render
            || self.matching_brightness
            || self.held.is_some()
            || !self.ready
            || self.source.is_none()
            || self.closing
        {
            return;
        }
        self.schedule_render();
    }

    /// A frame this helper developed of the open photograph is on screen: not
    /// the placeholder (`placeholder`), not the restored launch frame from the
    /// preview cache. A quick frame replaces only such a frame.
    fn has_developed_frame(&self) -> bool {
        self.image.is_some() && !self.showing_cached_preview
    }

    /// The shown frame is the current edit's quick frame (tests).
    #[cfg(test)]
    fn shows_quick_frame(&self) -> bool {
        self.quick_frame == Some((self.revision, self.source_generation))
    }

    /// Shows an accepted frame: everything `render_finished` did before the
    /// held frame, in the same order.
    fn present(&mut self, rendered: Rendered, kind: FrameKind) {
        if self.show_without(&rendered) {
            return;
        }
        let (revision, generation) = (rendered.revision, rendered.generation);
        self.shown_frame = Some(FrameTag { request: rendered.id, revision, generation, kind });
        #[cfg(test)]
        self.frame_log.extend(self.shown_frame);
        self.quick_frame = (kind == FrameKind::Quick).then_some((revision, generation));
        if revision == self.revision {
            self.previews.trial = None;
        }
        if kind == FrameKind::Quick
            && revision == self.revision
            && self.uses_external_developer()
            && self.tray_shown() == Some(false)
            && self.waiting_output.is_none()
        {
            self.defer_profile_refinement();
        }
        let result = &rendered.result;
        self.image_size = Size::new(json::number(&result["photo_width"]), json::number(&result["photo_height"]));
        self.working_size = Size::new(json::number(&result["working_width"]), json::number(&result["working_height"]));
        if !rendered.interactive {
            self.preview_scale = if self.working_size.width > 0.0 { (json::number(&result["width"]) / self.working_size.width).min(1.0) } else { 1.0 };
        }
        self.showing_interactive_frame = rendered.interactive;
        let picture = (rendered.picture.id, rendered.picture.width, rendered.picture.height, rendered.picture.wide);
        self.image = Some(rendered.picture);
        self.placeholder = None;
        self.stand_in = None;
        self.update_histogram();
        let film = FilmHistogram::parse(&result["film_histogram"]);
        if film != self.film_histogram {
            self.film_histogram = film;
            self.mark(dirty::TONE_GRAPH);
        }
        let (shown, rotation, flip) = (self.shown_image_size(), self.rotation(), self.state.flip());
        if let Some(session) = &mut self.crop_session {
            session.update(shown, rotation, flip);
        }
        self.lens_supported = json::boolean(&result["lens_correction_supported"]);
        self.database_lens = result["lens_correction_lens"].as_str().map(str::to_string);
        self.lens.distortion = json::boolean(&result["lens_correction_distortion"]);
        self.lens.vignetting = json::boolean(&result["lens_correction_vignetting"]);
        self.note_flat_field(&result["flat_field"]);
        self.rendered_space = json::string(&result["output_color_space"]).to_string();
        if self.input_colour != result["input_colour"] {
            self.input_colour = result["input_colour"].clone();
        }
        if self.revision == revision && !rendered.interactive {
            self.render_id = rendered.id;
            self.preview_current = true;
            self.hide_activity();
            self.survey_negative_if_needed();
            self.render_at_export_size = json::boolean(&result["export_resolution"]);
            self.render_on_gpu = ExportEngine::ran_on_gpu(json::string(&result["backend"]));
            self.showing_cached_preview = false;
            if let Some((key, frame)) = rendered.cached {
                self.compare.live = None;
                self.kept = Some(KeptDevelop {
                    picture: picture.0,
                    pixels: frame.pixels.clone(),
                    width: frame.width,
                    height: frame.height,
                    photo: (frame.photo_width, frame.photo_height),
                    space: frame.display_space.clone(),
                    revision,
                    generation,
                });
                self.preview_cache.save(key, frame);
            } else if self.uses_external_developer() && let Some(pixels) = rendered.live {
                self.compare.live = None;
                self.kept = Some(KeptDevelop {
                    picture: picture.0,
                    pixels: Arc::new(pixels),
                    width: picture.1,
                    height: picture.2,
                    photo: (self.image_size.width, self.image_size.height),
                    space: json::string(&result["display_color_space"]).to_owned(),
                    revision,
                    generation,
                });
            } else {
                self.compare_live_frame(picture, rendered.live, rendered.interactive);
            }
            self.reconcile_brightness_match();
            // Compare's other photograph develops once this one has settled.
            self.pump_compared();
        } else {
            let pixels = rendered.live.or(rendered.cached.map(|(_, frame)| Arc::unwrap_or_clone(frame.pixels)));
            self.compare_live_frame(picture, pixels, rendered.interactive);
        }
        let seconds = json::number(&result["elapsed_ms"]) / 1000.0;
        let time = format!("developed in {seconds:.*} s", if seconds < 10.0 { 2 } else { 1 });
        let backend = if ExportEngine::ran_on_gpu(json::string(&result["backend"])) { "" } else { " on the CPU" };
        self.status = if rendered.interactive {
            format!(
                "Preview · {} × {} · {time}{backend}",
                json::number(&result["output_width"]) as u64,
                json::number(&result["output_height"]) as u64
            )
        } else {
            // The photograph as exported, and whether the shown texture
            // has fewer pixels: inspect grain in an export when it does.
            let photograph = self.state.crop.size_of(self.working_size);
            let shown = if self.preview_scale < 1.0 { format!(" · shown at {}", percent(self.preview_scale)) } else { String::new() };
            format!("{} × {}{shown} · {time}{backend}", photograph.width as u64, photograph.height as u64)
        };
        self.mark(dirty::CANVAS | dirty::STATUS | dirty::INSPECTOR | dirty::CROP);
        // A photograph's first frame is ready to come back to.
        if kind == FrameKind::Quick
            && self.as_opened
            && let (Some(key), Some(picture)) = (self.screen_key.clone(), self.image.clone())
        {
            self.ahead.keep(key, ahead::Screen { picture, size: self.image_size });
        }
        self.pump_ahead();
        // Between a quick frame and its settled render the helper has nothing
        // else to do (ticket 28): the presets are checked after the latter.
        if kind != FrameKind::Quick {
            self.check_presets();
        }
    }

    /// Resolves a held frame wherever its match can stop being pending
    /// without an edit: the solve answered (unchanged, or failed), matching
    /// was turned off, or what kept the solve from starting (a slider held,
    /// cropping, a render running) let go. Starts the solve if it can, then
    /// shows the frame once nothing about the match is pending or running.
    /// A changed exposure is an edit, which dropped the frame already.
    fn release_held(&mut self) {
        let Some(held) = &self.held else { return };
        if held.revision != self.revision || held.generation != self.source_generation || self.closing {
            return self.drop_held("stale");
        }
        self.reconcile_brightness_match();
        if self.matching_brightness || self.brightness_match_pending() {
            return;
        }
        let Some(held) = self.held.take() else { return };
        crate::trace::event("held_shown", || json!({"revision": held.revision, "generation": held.generation, "kind": held.kind.name()}));
        self.present(held.rendered, held.kind);
        // Thumbnails wait for the current preview (`App::refresh` pumps and
        // redraws them), and so do Save and Export. A quick frame settles now.
        self.mark(dirty::PREVIEWS);
        self.settle_quick_frame();
        self.settle_outputs();
    }

    /// Forgets a held frame without showing it.
    fn drop_held(&mut self, why: &'static str) {
        if let Some(held) = self.held.take() {
            crate::trace::event("held_dropped", || json!({"revision": held.revision, "generation": held.generation, "why": why}));
        }
    }

    /// The frame waiting for its brightness match, tagged as `shown_frame`
    /// would tag it (tests).
    #[cfg(test)]
    pub fn held_frame(&self) -> Option<FrameTag> {
        self.held.as_ref().map(|h| FrameTag { request: h.rendered.id, revision: h.revision, generation: h.generation, kind: h.kind })
    }

    /// While a slider moves, show each finished frame. Otherwise only the
    /// latest edit, so a discrete change never flashes an older state.
    fn should_show(&self, revision: u64, generation: u64) -> bool {
        !self.closing && generation == self.source_generation && (self.revision == revision || self.interacting())
    }

    /// Counts the preview's tones and waveform off the UI thread. A newer
    /// preview, crop or turn supersedes a count still running.
    fn update_histogram(&mut self) {
        self.histogram_request += 1;
        let Some(image) = self.image.clone().or_else(|| self.placeholder.clone().filter(|_| self.placeholder_exact || self.state.undeveloped)) else {
            self.histogram = None;
            self.waveform = None;
            self.mark(dirty::HISTOGRAM);
            return;
        };
        let (request, crop, rotation, vignette) = (self.histogram_request, self.state.crop, self.state.orientation(), self.state.vignette());
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            let scopes = image.scopes(&crop, rotation, &vignette);
            host::post(move |model: &mut Model| {
                if request == model.histogram_request
                    && (model.histogram.as_ref() != Some(&scopes.histogram) || model.waveform.as_ref() != Some(&scopes.waveform))
                {
                    model.histogram = Some(scopes.histogram);
                    model.waveform = Some(scopes.waveform);
                    model.mark(dirty::HISTOGRAM);
                }
            });
        });
    }

    // MARK: Tone graph

    /// The inspector shows the tone graph, or stopped showing it.
    pub fn show_tone_graph(&mut self, shown: bool) {
        if self.tone_graph_shown != shown {
            self.tone_graph_shown = shown;
            self.schedule_tone_curve();
        }
    }

    /// What the tone graph's next curve is for.
    fn tone_request(&self) -> Value {
        let state = self.render_state();
        tone_graph::request(&state.film, &state.paper, &state.params)
    }

    pub fn tone_controls(&self) -> Controls {
        Controls::read(|path| self.value(path))
    }

    /// The shown curve is for the current settings, apart from the controls
    /// its prediction follows; otherwise it stands in, dimmed, until the next.
    pub fn tone_curve_current(&self) -> bool {
        self.tone_curve.as_ref().is_some_and(|curve| curve.matches(&self.tone_request()))
    }

    /// Asks the helper for the current settings' curve, one request at a
    /// time; edits made meanwhile ask again once it answers.
    fn schedule_tone_curve(&mut self) {
        if !self.tone_graph_shown || self.state.undeveloped || !self.has_catalog() || self.closing || !json::boolean(&self.catalog["capabilities"]["tone_curve"]) {
            return;
        }
        let Some(engine) = self.engine.clone() else { return };
        if self.tone_curve_pending {
            self.tone_curve_stale = true;
            return;
        }
        let request = self.tone_request();
        if self.tone_curve.as_ref().is_some_and(|curve| json::same(&curve.request, &request)) {
            return;
        }
        let controls = self.tone_controls();
        self.tone_curve_pending = true;
        self.tone_curve_stale = false;
        let mut command = request.clone();
        command["command"] = json!("tone_curve");
        command["count"] = json!(tone_graph::POINTS);
        engine.request(command, engine::timeout_for("tone_curve"), move |result| {
            host::post(move |model: &mut Model| model.tone_curve_arrived(request, controls, result));
        });
    }

    fn tone_curve_arrived(&mut self, request: Value, controls: Controls, result: Result<(u64, Value)>) {
        self.tone_curve_pending = false;
        // A curve that can't be computed leaves the last one; the render reports errors.
        if let Ok((_, result)) = result
            && let Some(curve) = Curve::parse(&result, request, controls)
            && self.tone_curve.as_ref() != Some(&curve)
        {
            self.tone_curve = Some(curve);
            self.mark(dirty::TONE_GRAPH);
        }
        if self.tone_curve_stale {
            self.schedule_tone_curve();
        }
    }

    /// Only mention an update once it has visibly taken a while.
    fn schedule_activity(&mut self) {
        if self.activity_timer || self.shows_activity {
            return;
        }
        self.activity_timer = true;
        host::after(Duration::from_millis(400), |model: &mut Model| {
            // A tried stock's tile is up: the tag only once the develop runs long.
            if model.activity_timer && model.shown_trial().is_some() {
                host::after(Duration::from_millis(1100), |model: &mut Model| model.show_activity());
            } else {
                model.show_activity();
            }
        });
    }

    fn show_activity(&mut self) {
        if !self.activity_timer {
            return;
        }
        self.activity_timer = false;
        if !self.preview_current && !self.showing_cached_preview && !self.interacting() && !self.render_failed && self.source.is_some() {
            self.shows_activity = true;
            self.mark(dirty::CANVAS);
        }
    }

    fn hide_activity(&mut self) {
        self.activity_timer = false;
        if self.shows_activity {
            self.shows_activity = false;
            self.mark(dirty::CANVAS);
        }
    }

    /// "Loading original", or "Loading camera JPEG" (`DevelopTagTitle`).
    pub fn loading_original_title(&self) -> &'static str {
        if self.shows_camera_jpeg() { "Loading camera JPEG" } else { "Loading original" }
    }

    /// The tag at the top of the canvas (`DevelopTagTitle`): Developing,
    /// Loading original while a held original is still being decoded, or
    /// Updating. A held original once in shows no tag, as on the Mac: the
    /// tag's running line says something is on its way, and the caption
    /// under the print already says Original.
    pub fn badge(&self) -> Option<&'static str> {
        if self.source.is_none() || self.render_failed || self.state.undeveloped {
            return None;
        }
        if self.image.is_none() {
            // Not while its own develop shows, nor on one only passed.
            return (self.develop_tag && !self.shows_exact_screen()).then_some("Developing");
        }
        if self.holding_original && self.original.is_none() {
            return Some(self.loading_original_title());
        }
        // An opening photograph's first frame has its look already.
        let opening = self.as_opened && self.quick_frame == Some((self.revision, self.source_generation));
        (self.shows_activity && !opening).then_some("Updating")
    }

    // MARK: Saving

    /// The default file name: `<photo name>_<film id>.<ext>`.
    pub fn default_name(&self, format: OutputFormat) -> String {
        let stem = self.source.as_ref().and_then(|s| s.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        format!("{stem}_{}.{}", self.development_filename(&self.state), format.extension())
    }

    /// The message under the save dialog's options: what the engine does,
    /// then what the save adds.
    pub fn save_lead(engine: Option<ExportEngine>) -> &'static str {
        match engine {
            Some(ExportEngine::Reference) => "The most precise result. Can take about half a minute for large photos.",
            Some(ExportEngine::Fast) => "Looks the same as Reference, in a fraction of the time.",
            None => "Saves the preview as shown.",
        }
    }

    pub fn save_extras(&self) -> String {
        let mut extras = String::new();
        let photograph = self.photograph_size();
        if !photograph.is_zero() {
            extras += &format!(" The photograph is {} × {} px.", photograph.width as u64, photograph.height as u64);
        }
        if self.state.crop.cropped() {
            extras += " Crops the photograph.";
        }
        let photo = self.photo_size();
        if let Some(border) = self.state.border.exported(photo.width as u32, photo.height as u32) {
            extras += &format!(
                " Adds the {} border{}.",
                crate::border::title(border.style).to_lowercase(),
                if border.instagram { ", extended to 3:4 for Instagram" } else { "" }
            );
        }
        extras
    }

    /// Saves the current preview with the crop, rotation, border, and size.
    fn save_command(&self, output: &Path, size: ExportSize, save: SaveSettings) -> Value {
        let mut command = json!({"command": "save", "render_id": self.render_id, "output": output, "rotate_cw": self.rotation(),
            "flip": self.state.flip(), "save_options": save.json(), "vignette": self.state.vignette()});
        if self.state.crop.cropped() {
            let r = self.state.crop.rect;
            command["crop"] = json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height, "angle": self.state.crop.angle});
        }
        let photo = self.photo_size();
        if let Some(border) = self.state.border.exported(photo.width as u32, photo.height as u32) {
            let film_seed = self.source.as_deref().map(spektrafilm_io::film120::seed_from_path).unwrap_or(0);
            command["border"] = json!(crate::border::raw_value(border.style));
            command["border_options"] = border.options_for(film_seed);
            command["instagram"] = json!(border.instagram);
        }
        if let Some(fit) = size.json() {
            command["fit"] = fit;
        }
        command
    }

    /// Refuses to overwrite the photograph itself.
    fn check_destination(&mut self, destination: &Path) -> bool {
        if self.source.as_ref().is_some_and(|s| crate::platform::same_file(destination, s)) {
            self.error = Some("Choose a different filename to preserve the original photograph.".into());
            self.mark(dirty::ERROR);
            return false;
        }
        true
    }

    // MARK: Camera brightness

    /// Prep › Match camera brightness and the Exposure above it
    /// (`inspector_view::Brightness`, which holds the readers below).
    pub fn brightness(&self) -> inspector_view::Brightness<'_> {
        inspector_view::Brightness {
            params: self.params(),
            is_raw: self.is_raw,
            failure: self.brightness_failure.as_ref(),
            generation: self.source_generation,
            matching: self.matching_brightness,
        }
    }

    /// Prep › Match camera brightness for this photograph.
    pub fn matches_brightness(&self) -> bool {
        self.brightness().matches()
    }

    /// Why matching can't run for this photograph, or None.
    #[cfg(test)]
    pub fn brightness_match_unavailable(&self) -> Option<String> {
        self.brightness().unavailable()
    }

    /// On, possible, and not failed for the current settings: the meter then
    /// only sets where the highlight limit starts.
    pub fn brightness_match_active(&self) -> bool {
        self.brightness().active()
    }

    /// On and not yet solved for the current settings. Save and Export wait.
    pub fn brightness_match_pending(&self) -> bool {
        if self.uses_external_developer() {
            return false;
        }
        self.brightness().pending()
    }

    /// The note under the Exposure slider.
    pub fn brightness_match_note(&self) -> Option<String> {
        self.brightness().note()
    }

    /// Turns matching on (from the match, Exposure back to 0) or off (the
    /// brightness stays; Exposure then shows all of it). One undo step.
    pub fn set_matches_brightness(&mut self, on: bool) {
        if on == self.matches_brightness() {
            return;
        }
        let mut next = self.state.clone();
        if on {
            next.brightness_match = Some(state::BrightnessMatch::default());
            json::set(&mut next.params, state::PREP_EXPOSURE, json::num(0.0));
        } else {
            next.brightness_match = None;
        }
        self.apply(next, if on { "Match Camera Brightness" } else { "Stop Matching Camera Brightness" });
    }

    fn matched_ev(&self) -> f64 {
        self.brightness().matched_ev()
    }

    /// The Exposure slider's range: the engine's total stays within ±3 EV.
    pub fn exposure_offset_range(&self) -> (f64, f64) {
        self.brightness().exposure_offset_range()
    }

    /// The Exposure slider: the user's exposure above the match.
    #[cfg(test)]
    pub fn exposure_offset(&self) -> f64 {
        self.brightness().exposure_offset()
    }

    pub fn set_exposure_offset(&mut self, value: f64) {
        let (low, high) = self.exposure_offset_range();
        let offset = ((value / state::PREP_EXPOSURE_STEP).round() * state::PREP_EXPOSURE_STEP).clamp(low, high);
        let matched = self.matched_ev();
        let total = if offset.abs() < 1e-9 { matched } else { matched + offset };
        let (min, max) = state::PREP_EXPOSURE_RANGE;
        self.set(state::PREP_EXPOSURE, json::num(total.clamp(min, max)));
    }

    #[cfg(test)]
    pub fn exposure_offset_modified(&self) -> bool {
        self.brightness().exposure_offset_modified()
    }

    pub fn reset_exposure_offset(&mut self) {
        let matched = self.matched_ev();
        self.set(state::PREP_EXPOSURE, json::num(matched));
    }

    /// Whether Prep shows Auto exposure and Metering: while matched the meter
    /// only sets where the highlight limit starts, so they show when matching
    /// is off or unavailable, or when changed.
    #[cfg(test)]
    pub fn shows_meter(&self) -> bool {
        self.brightness().shows_meter()
    }

    /// The preferences the inspector reads.
    fn inspector_prefs(&self) -> inspector_view::Prefs<'_> {
        let p = &self.prefs;
        inspector_view::Prefs {
            lab_all_controls: p.lab_all_controls,
            more_adjustments: &p.more_adjustments,
            match_new_photos: p.match_new_photos,
            color_space: &p.color_space,
            output_format: &p.output_format,
            jpeg_quality: p.jpeg_quality,
            png_bit_depth: p.png_bit_depth,
            tiff_bit_depth: p.tiff_bit_depth,
            filter_shift_link: &p.filter_shift_link,
            tone_graph_channel: &p.tone_graph_channel,
        }
    }

    /// Everything the inspector's view and the tabs' edit lists read
    /// (`inspector_view::build`, `edits`).
    pub fn inspector_facts(&self) -> inspector_view::InspectorFacts<'_> {
        let negative = self.is_negative().then(|| inspector_view::NegativeFacts {
            sentence: self.negative_sentence(),
            warning: self.negative_warning(),
            base: self.negative_base(),
            flat_field: self.flat_field(),
            busy: self.negative_busy(),
            backlight_shown: self.negative.backlight_shown,
        });
        inspector_view::InspectorFacts {
            params: self.params(),
            color_filters: self.color_filter_facts(),
            brightness: self.brightness(),
            prefs: self.inspector_prefs(),
            is_raw: self.is_raw,
            lens_supported: self.lens_supported,
            database_lens: self.database_lens.as_deref(),
            lens: self.lens_facts(),
            has_source: self.source.is_some(),
            photo_size: self.photo_size(),
            source_size: self.source_size,
            preview_scale: self.preview_scale,
            image_shown: self.image.is_some(),
            size_error: self.size_error.as_deref(),
            custom_film_format: self.custom_film_format,
            balancing_print: self.balancing_print,
            can_balance_print: self.can_balance_print(),
            can_export: self.can_export(),
            cropping: self.cropping(),
            negative,
            scan_tab: self.scan_tab,
        }
    }

    fn cancel_brightness_match(&mut self) {
        self.match_request.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if self.matching_brightness {
            self.matching_brightness = false;
            self.mark(dirty::INSPECTOR);
        }
    }

    /// Under a lab scanner's Auto balance the match is 0 EV for the current
    /// settings, applied at once, though not between a slider's frames or in
    /// Crop.
    fn rest_brightness_match(&mut self) {
        if self.closing || self.interacting() || self.cropping() || !self.brightness().auto_balanced() || !self.brightness_match_pending() {
            return;
        }
        // A solve for the settings before would keep Save and Export waiting.
        self.cancel_brightness_match();
        self.apply_brightness_match(0.0, false, state::match_inputs(&self.state));
    }

    /// Solves the match when it's on and stale, before anything renders
    /// (ticket 39): a decode alone first, which the helper keeps for the
    /// render (nearly free when it holds the photograph already), with the
    /// camera preview read meanwhile, then the solve on it. A solve kept in
    /// the match cache for this file and request is used as it is. One solve
    /// at a time; its answer looks again, so edits made meanwhile coalesce,
    /// then renders (`render_after_match`). A result is applied only if the
    /// inputs it was solved for are still current, without an undo step of
    /// its own: Undo restores a state together with the match solved for it,
    /// and a restored state whose match is stale is solved again.
    fn reconcile_brightness_match(&mut self) {
        // Nothing to decode or solve, so before all a solve waits for.
        self.rest_brightness_match();
        // Cheap checks first: this runs on every edit, drag frames included.
        if self.matching_brightness
            || self.develop_hold.is_some()
            || self.first_view_due
            || self.making_first_view()
            || self.interacting()
            || self.rendering
            || !self.ready
            || self.cropping()
            || self.closing
            || self.state.brightness_match.is_none()
            // Until its films are looked at, a photograph without one isn't decoded.
            || (self.state.undeveloped && !self.previews_on_screen())
            || self.match_decode_failed == Some((self.revision, self.source_generation))
            || !self.brightness_match_pending()
        {
            return;
        }
        let (Some(engine), Some(source)) = (self.engine.clone(), self.source.clone()) else { return };
        let inputs = state::match_inputs(&self.state);
        let id = self.match_request.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let current = self.match_request.clone();
        let (revision, generation) = (self.revision, self.source_generation);
        // The solve's own exposure: Prep and the print exposure are the user's.
        let mut request = self.render_state();
        json::set(&mut request.params, "prep", json::get(&self.defaults, "prep").clone());
        json::set(&mut request.params, "enlarger.print_exposure", json::get(&self.defaults, "enlarger.print_exposure").clone());
        json::set(&mut request.params, "vignette", json::get(&self.defaults, "vignette").clone());
        let reference = engine.directory().join(format!("camera-brightness-{id}.png"));
        let decode = json!({
            "command": "thumbnail", "input": source, "source_generation": generation,
            "film": request.film, "paper": request.paper, "params": request.params,
            "long_side": 16, "preview_path": engine.directory().join("decode-only.rgba"),
            "reduced_decode": false, "decode_only": true,
        });
        let made = self.match_reference.clone().filter(|(made, ..)| *made == generation);
        let stamp = self.match_engine_stamp();
        // A RAW by its name; the decode says for sure.
        let named_raw = is_raw(&source);
        crate::trace::event("match_start", || json!({"match": id, "revision": revision, "generation": generation}));
        self.matching_brightness = true;
        self.mark(dirty::INSPECTOR);
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            let panic_inputs = inputs.clone();
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                #[cfg(test)]
                if BRIGHTNESS_SOLVE_PANIC_ONCE.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    panic!("injected brightness solve panic");
                }
                Self::run_brightness_solve(
                    id, revision, generation, current, engine, source, request, inputs,
                    decode, reference, made, stamp, named_raw,
                );
            }));
            if run.is_err() {
                host::post(move |model: &mut Model| {
                    model.brightness_solved(id, generation, panic_inputs, Err(anyhow!("Brightness matching failed unexpectedly.")))
                });
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn run_brightness_solve(
        id: u64,
        revision: u64,
        generation: u64,
        current: Arc<std::sync::atomic::AtomicU64>,
        engine: Arc<EngineClient>,
        source: PathBuf,
        request: EditState,
        inputs: Value,
        decode: Value,
        reference: PathBuf,
        made: Option<(u64, (u32, u32), Arc<Vec<u8>>)>,
        stamp: Option<String>,
        named_raw: bool,
    ) {
        let superseded = || current.load(std::sync::atomic::Ordering::Relaxed) != id;
        let answer = move |result: Result<Value>| host::post(move |model: &mut Model| model.brightness_solved(id, generation, inputs, result));
        // Solved before on this file for this very request: the same value.
        let key = stamp.and_then(|stamp| crate::match_cache::key(&source, &request, &stamp).map(|key| (key, stamp)));
        if let Some((key, _)) = &key
            && let Some((ev, limited)) = crate::match_cache::shared().solved(key)
        {
            return answer(Ok(json!({"exposure_ev": ev, "highlight_limited": limited, "kept": true})));
        }
        // The whole photograph, as a render decodes it, with the
        // pipeline the solve and the render use; the camera preview is
        // read meanwhile, once a photograph.
        let (sender, receiver) = std::sync::mpsc::channel();
        let wanted = {
            let current = current.clone();
            move || current.load(std::sync::atomic::Ordering::Relaxed) == id
        };
        engine.request_while(decode, engine::timeout_for("thumbnail"), wanted.clone(), move |result| {
            let _ = sender.send(result);
        });
        let preview = (named_raw && made.is_none()).then(|| crate::brightness::read_camera_preview(&source));
        let decoded = match receiver.recv() {
            Ok(Ok((_, decoded))) => decoded,
            // The render reports why, as it would without the match.
            Ok(Err(error)) => {
                return host::post(move |model: &mut Model| model.match_decode_failed(id, (revision, generation), error));
            }
            // Shut down.
            Err(_) => return answer(Err(anyhow!("superseded"))),
        };
        let size = (json::number(&decoded["source_width"]) as u32, json::number(&decoded["source_height"]) as u32);
        let raw = json::boolean(&decoded["raw"]);
        crate::trace::event("match_decoded", || json!({"match": id, "generation": generation, "elapsed_ms": decoded["elapsed_ms"]}));
        if superseded() {
            return answer(Err(anyhow!("superseded")));
        }
        let png = match made.filter(|(_, at, _)| *at == size) {
            Some((.., png)) => Ok(png),
            None => crate::brightness::reference(&source, raw, preview, size).map(Arc::new),
        };
        host::post(move |model: &mut Model| model.match_decoded(generation, size, raw));
        let png = match png {
            Ok(png) => png,
            Err(error) => return answer(Err(error)),
        };
        host::post({
            let png = png.clone();
            move |model: &mut Model| {
                if model.source_generation == generation {
                    model.match_reference = Some((generation, size, png));
                }
            }
        });
        if let Err(error) = std::fs::write(&reference, png.as_slice()) {
            return answer(Err(error.into()));
        }
        if superseded() {
            let _ = std::fs::remove_file(&reference);
            return answer(Err(anyhow!("superseded")));
        }
        let command = json!({
            "command": "place_exposure", "input": source, "source_generation": generation,
            "film": request.film, "paper": request.paper, "params": request.params, "reference_path": reference,
        });
        engine.request_while(command, engine::timeout_for("place_exposure"), wanted, move |result| {
            let _ = std::fs::remove_file(&reference);
            let result = result.map(|(_, r)| r);
            // Kept unless the file changed while it was solved.
            if let (Ok(solved), Some((key, stamp))) = (&result, key)
                && let Some(ev) = solved["exposure_ev"].as_f64().filter(|ev| ev.is_finite())
                && crate::match_cache::key(&source, &request, &stamp).as_ref() == Some(&key)
            {
                crate::match_cache::shared().store(key, ev, json::boolean(&solved["highlight_limited"]));
            }
            answer(result);
        });
    }

    /// The match cache's name for the engine (`match_cache::engine_stamp`),
    /// worked out once per helper.
    fn match_engine_stamp(&mut self) -> Option<String> {
        let paths = self.paths.as_ref()?;
        if !self.match_engine.as_ref().is_some_and(|(helper, data, _)| *helper == paths.helper && *data == paths.data) {
            self.match_engine = Some((paths.helper.clone(), paths.data.clone(), crate::match_cache::engine_stamp(paths)));
        }
        self.match_engine.as_ref().map(|(.., stamp)| stamp.clone())
    }

    /// A solve's decode: the photograph's size and kind, known before its
    /// first render.
    fn match_decoded(&mut self, generation: u64, size: (u32, u32), raw: bool) {
        if generation == self.source_generation && !self.closing && size.0 > 0 && size.1 > 0 {
            self.source_size = size;
            self.is_raw = raw;
            self.decoded = Some(generation);
        }
    }

    /// A solve couldn't decode the photograph: the render runs and reports it.
    fn match_decode_failed(&mut self, id: u64, frame: (u64, u64), error: anyhow::Error) {
        crate::trace::event("match_solved", || json!({"match": id, "generation": frame.1, "decode_error": format!("{error:#}")}));
        if id != self.match_request.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        self.matching_brightness = false;
        self.mark(dirty::INSPECTOR);
        if self.closing || frame.1 != self.source_generation {
            return;
        }
        self.match_decode_failed = Some(frame);
        self.reconcile_brightness_match();
        self.release_held();
        self.settle_quick_frame();
        self.render_after_match();
        self.settle_outputs();
    }

    /// The solve is over and the edit it waited for is still unrendered: a
    /// match that moved the exposure rendered already (a new edit), so this
    /// is one it left as it was, or a failed one.
    fn render_after_match(&mut self) {
        if !self.ready
            || self.source.is_none()
            || self.closing
            || self.state.undeveloped
            || self.preview_current
            || self.render_failed
            || self.rendering
            || self.pending_render
            || self.matching_brightness
            || self.interacting()
            || self.cropping()
            || self.held.is_some()
        {
            return;
        }
        self.schedule_render();
    }

    fn brightness_solved(&mut self, id: u64, generation: u64, inputs: Value, result: Result<Value>) {
        crate::trace::event("match_solved", || match &result {
            Ok(r) => json!({"match": id, "generation": generation, "exposure_ev": r["exposure_ev"], "elapsed_ms": r["elapsed_ms"], "kept": r["kept"]}),
            Err(error) => json!({"match": id, "generation": generation, "error": format!("{error:#}")}),
        });
        // Opening another photograph or shutting down superseded this one.
        if id != self.match_request.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        self.matching_brightness = false;
        self.mark(dirty::INSPECTOR | dirty::STRUCTURE);
        if self.closing || generation != self.source_generation {
            return;
        }
        let solved = result.and_then(|r| match r["exposure_ev"].as_f64() {
            Some(ev) if ev.is_finite() && (state::PREP_EXPOSURE_RANGE.0..=state::PREP_EXPOSURE_RANGE.1).contains(&ev) => {
                Ok((ev, json::boolean(&r["highlight_limited"])))
            }
            _ => Err(anyhow!("No reliable brightness match with these settings.")),
        });
        match solved {
            Ok((ev, limited)) => self.apply_brightness_match(ev, limited, inputs),
            Err(error) => {
                if json::same(&state::match_inputs(&self.state), &inputs) {
                    let (message, photograph) = crate::brightness::failure(&error);
                    self.brightness_failure = Some((generation, (!photograph).then_some(inputs), message));
                }
            }
        }
        self.reconcile_brightness_match();
        // An unchanged answer or a failure leaves the held frame current:
        // shown, unless another solve started. A changed exposure was an
        // edit, which dropped it and renders the matched one. A quick frame
        // then settles (at the matched exposure). Otherwise the edit the
        // solve waited for renders now.
        self.release_held();
        self.settle_quick_frame();
        self.render_after_match();
        self.settle_outputs();
    }

    /// Nothing for the preview to do: no render running or scheduled, no
    /// solve running or due, and the shown preview is the current edit's (or
    /// it failed). The render benchmark (`crate::trace`) waits for this.
    pub fn render_idle(&self) -> bool {
        if self.state.undeveloped {
            return !self.rendering && !self.matching_brightness;
        }
        !self.rendering
            && !self.pending_render
            && !self.matching_brightness
            && !self.brightness_match_pending()
            && (self.preview_current || self.render_failed)
    }

    /// Moves the total with the match, keeping the user's exposure above it.
    /// A change under 0.05 EV keeps the values and only marks them current.
    fn apply_brightness_match(&mut self, ev: f64, limited: bool, inputs: Value) {
        if !json::same(&state::match_inputs(&self.state), &inputs) {
            return;
        }
        // As a batch applies it to a photograph it exports.
        let Some(next) = crate::batch::matched(&self.state, ev, limited, inputs) else { return };
        // The photograph's own develop was matched too: it's still the one.
        let as_opened = self.as_opened;
        self.replace_state(next);
        self.as_opened = as_opened;
    }

    /// Save and Export wait for a pending match and its preview, and for the
    /// settled frame after a quick one.
    fn outputs_wait(&self) -> bool {
        self.brightness_match_pending()
            || self.matching_brightness
            // Under a scanner's Auto balance there's no matched frame to wait for.
            || (!self.preview_current && !self.render_failed && self.brightness_match_active() && !self.brightness().auto_balanced())
            || self.quick_frame_unsettled()
    }

    /// Something running or due will end the wait: a render, a solve, a held
    /// frame (its solve, or what keeps it from starting), a slider held, a
    /// crop that keeps a pending solve from starting (its end starts it), or
    /// a quick frame whose settled render `settle_quick_frame` starts.
    fn outputs_progressing(&self) -> bool {
        self.rendering
            || self.pending_render
            || self.develop_hold.is_some()
            || self.making_first_view()
            || self.matching_brightness
            || self.held.is_some()
            || self.interacting()
            || (self.cropping() && self.brightness_match_pending())
            || self.quick_frame_unsettled()
    }

    /// The current edit's quick frame is done and its settled frame isn't
    /// (ticket 28).
    fn quick_frame_unsettled(&self) -> bool {
        self.quick_step == Some((self.revision, self.source_generation)) && !self.preview_current && !self.render_failed
    }

    fn after_brightness(&mut self, output: Output, action: impl FnOnce(&mut Model) + 'static) {
        if !self.outputs_wait() {
            return action(self);
        }
        self.waiting_output = Some((Instant::now(), output, Box::new(action)));
        self.resume_profile_refinement();
        // It doesn't wait for the photographs developed ahead as well.
        if self.develop_hold.is_some() {
            self.release_develop();
        }
        self.status = if self.quick_frame_unsettled() && !self.brightness_match_pending() && !self.matching_brightness {
            "Developing the preview…".into()
        } else {
            "Matching camera brightness…".into()
        };
        self.mark(dirty::STATUS | dirty::CHROME);
        self.check_outputs_later();
        // A failed render won't finish the wait.
        self.settle_outputs();
    }

    /// Looks again every `OUTPUT_PATIENCE` while Save or Export waits.
    fn check_outputs_later(&mut self) {
        host::after(OUTPUT_PATIENCE, |model: &mut Model| {
            model.settle_outputs();
            if model.waiting_output.is_some() {
                model.check_outputs_later();
            }
        });
    }

    /// Runs a waiting Save or Export once nothing is pending, so it writes the
    /// matched frame. It never runs on another frame: while a render or solve
    /// is running or due it keeps waiting (a large RAW on the CPU takes about
    /// a minute); once nothing is, after `OUTPUT_PATIENCE`, or at once when
    /// the render failed, it gives up and says so.
    fn settle_outputs(&mut self) {
        let Some((started, output, _)) = &self.waiting_output else { return };
        let (started, output) = (*started, *output);
        if self.closing {
            self.waiting_output = None;
            return;
        }
        if self.outputs_wait() {
            let stuck = !self.outputs_progressing() && (self.render_failed || started.elapsed() >= OUTPUT_PATIENCE);
            if stuck {
                self.waiting_output = None;
                crate::trace::event("output_abandoned", || json!({"output": output.verb(), "revision": self.revision, "render_failed": self.render_failed}));
                let verb = output.verb();
                self.report(&if self.render_failed {
                    anyhow!("Couldn’t {verb}: the preview didn’t develop, so the camera brightness couldn’t be matched.")
                } else {
                    anyhow!("Couldn’t {verb}: the preview with the camera brightness match isn’t ready. Try again once it shows.")
                });
                self.mark(dirty::CHROME);
            }
            return;
        }
        let Some((_, _, action)) = self.waiting_output.take() else { return };
        action(self);
    }

    /// Solves the enlarger's magenta and yellow shifts so a mid-grey prints
    /// neutral with the current settings (upstream's print balance), and
    /// sets them as one undoable edit. Doesn't depend on the photograph. A
    /// negative is printed as Prep's Auto prints it instead: a grey card
    /// at the exposure its frame was metered to says little about it.
    pub fn balance_print(&mut self) {
        if !self.can_balance_print() {
            return;
        }
        if self.is_negative() {
            return self.auto_print_negative();
        }
        let Some(engine) = self.engine.clone() else { return };
        let command = json!({"command": "balance_print", "film": self.state.film,
            "paper": self.state.paper, "params": self.state.params});
        self.balancing_print = true;
        self.status = "Balancing print…".into();
        self.mark(dirty::INSPECTOR | dirty::STATUS);
        engine.request(command, engine::timeout_for("balance_print"), move |result| {
            host::post(move |model: &mut Model| {
                model.balancing_print = false;
                match result {
                    Ok((_, reply)) => {
                        let (m, y) = (json::number(&reply["m_filter_shift"]), json::number(&reply["y_filter_shift"]));
                        let mut next = model.state.clone();
                        json::set(&mut next.params, "enlarger.m_filter_shift", json!(m));
                        json::set(&mut next.params, "enlarger.y_filter_shift", json!(y));
                        model.apply(next, "Balance Print");
                        model.status = format!("Print balanced: magenta {m:.2}, yellow {y:.2}");
                    }
                    Err(error) => model.report(&error),
                }
                model.mark(dirty::INSPECTOR | dirty::STATUS);
            });
        });
    }

    pub fn export_lut(&mut self, destination: PathBuf) {
        if !self.can_export_lut() || !self.check_destination(&destination) {
            return;
        }
        let Some(engine) = self.engine.clone() else { return };
        let staging = engine::staging_path(&destination);
        let command = json!({"command": "export_lut", "film": self.state.film,
            "paper": self.state.paper, "params": self.state.params, "size": 33, "output": staging});
        self.saving = true;
        self.status = "Exporting LUT…".into();
        self.mark(dirty::CHROME | dirty::STATUS);
        engine.request(command, engine::timeout_for("export_lut"), move |result| {
            let result = result.and_then(|_| crate::platform::replace_file(&staging, &destination));
            let _ = std::fs::remove_file(&staging);
            host::post(move |model: &mut Model| {
                model.saving = false;
                match result {
                    Ok(()) => model.status = format!("Exported {}", file_name(&destination)),
                    Err(error) => model.report(&error),
                }
                model.mark(dirty::STATUS | dirty::CHROME);
            });
        });
    }

    /// Saves once a pending brightness match and its preview are done; the
    /// preview then develops in the save's colour space.
    pub fn save_preview(&mut self, destination: PathBuf, size: ExportSize, save: SaveSettings) {
        self.after_brightness(Output::Save, move |model| {
            model.save_preview_now(destination, size, save);
            model.follow_preview_space();
        });
    }

    fn save_preview_now(&mut self, destination: PathBuf, size: ExportSize, save: SaveSettings) {
        if self.uses_external_developer() {
            self.export_external(destination, size, save);
            return;
        }
        if !self.can_save() || !self.check_destination(&destination) {
            return;
        }
        let Some(engine) = self.engine.clone() else { return };
        self.saving = true;
        self.mark(dirty::CHROME);
        let command = self.save_command(&destination, size, save);
        engine.request(command, engine::timeout_for("save"), move |result| {
            host::post(move |model: &mut Model| {
                model.saving = false;
                match result {
                    Ok(_) => model.status = format!("Saved {}", file_name(&destination)),
                    Err(error) => model.report(&error),
                }
                model.mark(dirty::STATUS | dirty::CHROME);
            });
        });
    }

    /// Exports at full resolution. A current preview at export size is what
    /// a Fast export would render, so it is saved instead, through a hidden
    /// sibling renamed into place; if that save fails (an edit arrived
    /// meanwhile), the exporter runs. An export in another colour space than
    /// the preview's always develops again in it.
    pub fn export(&mut self, destination: PathBuf, engine_choice: ExportEngine, size: ExportSize, save: SaveSettings) {
        self.after_brightness(Output::Export, move |model| {
            model.export_now(destination, engine_choice, size, save);
            model.follow_preview_space();
        });
    }

    fn export_now(&mut self, destination: PathBuf, engine_choice: ExportEngine, size: ExportSize, save: SaveSettings) {
        if self.uses_external_developer() {
            self.export_external(destination, size, save);
            return;
        }
        if !self.check_destination(&destination) || self.exporting || self.saving {
            return;
        }
        if engine_choice == ExportEngine::Fast && save.space_name() == self.rendered_space && self.can_save() && self.render_at_export_size {
            if let Some(engine) = self.engine.clone() {
                self.saving = true;
                self.mark(dirty::CHROME);
                let staging = engine::staging_path(&destination);
                let command = self.save_command(&staging, size, save);
                let rating = self.export_rating();
                engine.request(command, engine::timeout_for("save"), move |result| {
                    let moved = result.map(|_| {
                        // The rating goes in as Lightroom writes it, before the file is in place.
                        if let Some(rating) = rating {
                            negs_library::xmp::embed_in_file(&staging, rating)?;
                        }
                        crate::platform::replace_file(&staging, &destination)
                    });
                    let _ = std::fs::remove_file(&staging);
                    host::post(move |model: &mut Model| {
                        model.saving = false;
                        model.mark(dirty::CHROME | dirty::STATUS);
                        match moved {
                            Ok(Ok(())) => {
                                model.status = if model.render_on_gpu {
                                    format!("Exported {}", file_name(&destination))
                                } else {
                                    format!("Exported {} on the CPU (32-bit): no GPU was available for Fast export", file_name(&destination))
                                };
                                host::export_finished();
                            }
                            Ok(Err(error)) => model.report(&error),
                            Err(_) => model.run_export(destination, engine_choice, size, save),
                        }
                    });
                });
                return;
            }
        }
        self.run_export(destination, engine_choice, size, save);
    }

    fn run_export(&mut self, destination: PathBuf, engine_choice: ExportEngine, size: ExportSize, save: SaveSettings) {
        let (Some(source), Some(engine), Some(paths)) = (self.source.clone(), self.engine.clone(), self.paths.clone()) else { return };
        let executable = match engine_choice.executable(&paths) {
            Ok(executable) => executable,
            Err(error) => return self.report(&error),
        };
        let photo = self.photo_size();
        let mut params = self.state.params.clone();
        json::set(&mut params, "settings.serial_grain", Value::Bool(self.prefs.low_memory_export));
        let request = ExportRequest {
            executable,
            engine: engine_choice,
            data: paths.data.clone(),
            scratch: engine.directory().to_path_buf(),
            source,
            destination: destination.clone(),
            film: self.state.film.clone(),
            paper: self.state.paper.clone(),
            params,
            scan_film: json::boolean(self.state.value("io.scan_film")),
            repairs: self.state.repairs.clone(),
            dodge_burn: self.state.dodge_burn.clone(),
            crop: self.state.crop.cropped().then_some(self.state.crop),
            border: self.state.border.exported(photo.width as u32, photo.height as u32),
            size_arguments: size.arguments(),
            save_arguments: save.arguments(),
        };
        let handle = ExportHandle::default();
        self.export = Some(handle.clone());
        self.exporting = true;
        self.export_started = Instant::now();
        self.mark(dirty::CHROME | dirty::STATUS);
        let rating = self.export_rating();
        std::thread::spawn(move || {
            let outcome = engine::run_export(&request, &handle);
            // The rating, as Lightroom writes it (`xmp:Rating`); the pixels stay.
            let outcome = outcome.and_then(|done| match rating {
                Some(rating) => negs_library::xmp::embed_in_file(&request.destination, rating).map(|_| done).map_err(anyhow::Error::from),
                None => Ok(done),
            });
            host::post(move |model: &mut Model| {
                model.exporting = false;
                model.export = None;
                model.mark(dirty::CHROME | dirty::STATUS);
                match outcome {
                    Ok(outcome) => {
                        model.status = if outcome.fell_back_to_cpu {
                            format!("Exported {} on the CPU (32-bit): no GPU was available for Fast export", file_name(&destination))
                        } else {
                            format!("Exported {}", file_name(&destination))
                        };
                        host::export_finished();
                    }
                    Err(error) if error.is::<engine::Cancelled>() => model.status = "Export cancelled".into(),
                    Err(error) => model.report(&error),
                }
            });
        });
    }

    pub fn cancel_export(&mut self) {
        if let Some(handle) = &self.export {
            handle.cancel();
        }
    }

    pub fn shutdown(&mut self) {
        self.stop_transfer();
        self.library_close_quietly();
        self.closing = true;
        self.cancel_brightness_match();
        self.drop_held("close");
        self.waiting_output = None;
        self.cancel_export();
        self.stop_batch_for_quit();
        self.close_ahead();
        if let Some(engine) = &self.engine {
            engine.stop();
        }
        self.compare.stop_external_pool();
        self.plugins.stop_all();
        self.preview_cache.flush();
        crate::match_cache::shared().flush();
    }

    /// Lets the helper free the film side it keeps between renders
    /// (ticket 41): the grid opened over the photograph, or memory is low.
    pub fn release_film_cache(&mut self, reason: crate::film_cache_release::Reason) {
        if reason == crate::film_cache_release::Reason::MemoryPressure {
            self.release_ahead();
            self.external_preview_cache.clear();
            self.preview_cache.write_soon();
        }
        if let Some(engine) = &self.engine
            && !self.closing
        {
            crate::film_cache_release::release(engine, reason);
        }
    }

    /// Try Again on the canvas: develops the current edit once more.
    pub fn retry_develop(&mut self) {
        if !self.render_failed || self.source.is_none() || self.closing {
            return;
        }
        self.render_failed = false;
        self.develop_error = None;
        self.preview_current = false;
        self.mark(dirty::CANVAS | dirty::STATUS | dirty::CHROME);
        self.schedule_render();
        self.schedule_activity();
    }

    pub fn report(&mut self, error: &anyhow::Error) {
        self.error = Some(format!("{error:#}"));
        self.status = "Could not complete the operation".into();
        self.mark(dirty::ERROR | dirty::STATUS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prophoto_needs_sixteen_bits() {
        assert_eq!(SaveSettings::effective_space(PROPHOTO, 16), PROPHOTO);
        assert_eq!(SaveSettings::effective_space(PROPHOTO, 8), PROPHOTO_FALLBACK);
        assert_eq!(SaveSettings::effective_space(1, 8), 1);
        assert_eq!(SaveSettings::effective_space(99, 16), PROPHOTO);
    }

    #[test]
    fn save_settings_reach_the_engine() {
        let save = SaveSettings { bit_depth: 16, color_space: 1, jpeg_quality: 80 };
        assert_eq!(save.json(), json!({"jpeg_quality": 80, "bit_depth": 16, "color_space": "Display P3"}));
        assert_eq!(save.arguments(), ["--jpeg-quality", "80", "--bit-depth", "16", "--color-space", "Display P3"]);
        assert!(!save.is_srgb());
        assert_eq!(SaveSettings { color_space: 0, ..save }.summary(true, "sRGB"), None);
        // A save in the preview's space keeps its values; another converts it.
        assert_eq!(save.summary(false, "Display P3").as_deref(), Some("Keeps the preview's Display P3 colours and embeds its profile"));
        assert_eq!(
            save.summary(false, "sRGB").as_deref(),
            Some("Converts the sRGB preview to Display P3, clipping colours outside the smaller space; the preview then shows Display P3")
        );
        assert_eq!(
            SaveSettings { color_space: 0, ..save }.summary(true, "Display P3").as_deref(),
            Some("Develops in sRGB and embeds its profile; the preview then shows sRGB")
        );
    }

    /// A finished render of `width` pixels across a 2400 × 1600 working frame.
    fn rendered(model: &Model, width: u32, interactive: bool) -> Rendered {
        let height = width * 2 / 3;
        let result = json!({
            "width": width, "height": height, "photo_width": 2400, "photo_height": 1600,
            "source_width": 96, "source_height": 64, "working_width": 2400, "working_height": 1600,
            "output_width": width, "output_height": height, "elapsed_ms": 10, "backend": "wgpu",
        });
        let picture = Picture::new(vec![0; width as usize * height as usize * 4], width, height);
        Rendered { id: 1, revision: model.revision, generation: model.source_generation, interactive, result, picture, cached: None, live: None }
    }

    /// Settings › Fotufilm films: From datasheets hides the sampled ports,
    /// None every port; the photograph's film stays listed.
    #[test]
    fn fotufilm_films_filter_the_lists_but_keep_the_film_in_use() {
        let stock = |id: &str, fotufilm: bool, manufacturer_data: bool| Stock {
            id: id.into(), name: id.into(), paper: false, positive: false, bw: false, target: String::new(), times: vec![], grain: Value::Null, fotufilm, manufacturer_data, negs_built: false, cine_print: false,
        };
        let mut model = Model::new(Preferences::default());
        model.stocks = vec![stock("portra", false, true), stock("sheet", true, true), stock("sampled", true, false)];
        model.state.film = "portra".into();
        let listed = |m: &Model| m.listed_films().iter().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(listed(&model), ["portra", "sheet", "sampled"]);
        // Set directly: `set_fotufilm_films` writes the settings file.
        model.prefs.fotufilm_films = state::FotufilmFilms::Datasheets.key().into();
        assert_eq!(listed(&model), ["portra", "sheet"]);
        model.prefs.fotufilm_films = state::FotufilmFilms::Off.key().into();
        assert_eq!(listed(&model), ["portra"]);
        model.state.film = "sampled".into();
        assert_eq!(listed(&model), ["portra", "sampled"]);
        // An old catalog without the fields lists every film.
        let old = Stock::new(&json!({"id": "x", "name": "X"}));
        assert!(!old.fotufilm && old.manufacturer_data);
    }

    /// The welcome card (ticket 56): opening it lists both film families and
    /// leaves the theme and sheet as they were; closing it saves the flag
    /// at once, and the next launch doesn't show it. In a child process with
    /// its own settings folder, since it writes the settings file.
    #[test]
    fn the_welcome_turns_films_on_and_is_seen_once_closed() {
        super::harness::isolated(concat!(module_path!(), "::the_welcome_turns_films_on_and_is_seen_once_closed"), || {
            let updater = Preferences {
                app_theme: "plain".into(),
                viewer_sheet: "grey22".into(),
                show_negs_built_films: false,
                fotufilm_films: state::FotufilmFilms::Off.key().into(),
                ..Preferences::default()
            };
            updater.save();
            let prefs = Preferences::load();
            assert!(crate::session::welcome_wanted(prefs.welcome_seen, false, false), "an older settings file shows it");
            let mut model = Model::new(prefs);
            model.welcome_opened();
            assert!(model.prefs.show_negs_built_films && model.fotufilm_films() == state::FotufilmFilms::All);
            assert_eq!((model.prefs.app_theme.as_str(), model.prefs.viewer_sheet.as_str()), ("plain", "grey22"));
            let saved = Preferences::load();
            assert!(saved.show_negs_built_films && saved.fotufilm_films == "all" && !saved.welcome_seen, "films saved as they change");
            model.welcome_closed();
            let next_launch = Preferences::load();
            assert!(next_launch.welcome_seen);
            assert!(!crate::session::welcome_wanted(next_launch.welcome_seen, false, false), "not again");
            assert_eq!(next_launch.app_theme, "plain");
        });
    }

    /// Settings › Show Negs-built films: off by default they're hidden, on
    /// they're listed; the photograph's film stays listed.
    #[test]
    fn negs_built_films_are_hidden_until_shown() {
        let stock = |id: &str, paper: bool, negs_built: bool| Stock {
            id: id.into(), name: id.into(), paper, positive: false, bw: false, target: String::new(), times: vec![], grain: Value::Null, fotufilm: false, manufacturer_data: true, negs_built, cine_print: paper,
        };
        let mut model = Model::new(Preferences::default());
        assert!(!model.prefs.show_negs_built_films, "off by default");
        model.stocks = vec![stock("portra", false, false), stock("eterna", false, true), stock("k2383", true, false), stock("cp3513", true, true)];
        (model.state.film, model.state.paper) = ("portra".into(), "k2383".into());
        let listed = |m: &Model| m.listed_films().iter().chain(&m.listed_papers()).map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!(listed(&model), ["portra", "k2383"]);
        (model.state.film, model.state.paper) = ("eterna".into(), "cp3513".into());
        assert_eq!(listed(&model), ["portra", "eterna", "k2383", "cp3513"], "the stocks in use stay listed");
        (model.state.film, model.state.paper) = ("portra".into(), "k2383".into());
        // Set directly: `set_show_negs_built_films` writes the settings file.
        model.prefs.show_negs_built_films = true;
        assert_eq!(listed(&model), ["portra", "eterna", "k2383", "cp3513"]);
        let old = Stock::new(&json!({"id": "x", "name": "X"}));
        assert!(!old.negs_built, "an old catalog without the field lists the film");
    }

    /// The paper lock, through the film menu.
    #[test]
    fn keep_paper_leaves_the_paper_alone() {
        let stock = |id: &str, paper: bool, target: &str| Stock {
            id: id.into(), name: id.into(), paper, positive: false, bw: false, target: target.into(), times: vec![], grain: Value::Null, fotufilm: false, manufacturer_data: true, negs_built: false, cine_print: false,
        };
        for keep in [false, true] {
            let mut model = Model::new(Preferences { keep_paper: keep, ..Preferences::default() });
            model.stocks = vec![stock("portra", false, "endura"), stock("vision", false, "print_film"), stock("endura", true, ""), stock("crystal", true, ""), stock("print_film", true, "")];
            model.state = EditState { film: "portra".into(), paper: "crystal".into(), params: json!({"print_render": {"development_time": 2.0}}), ..Default::default() };
            model.choose_film("vision");
            assert_eq!(model.state.film, "vision");
            assert_eq!(model.state.paper, if keep { "crystal" } else { "print_film" });
            assert_eq!(model.state.value("print_render.development_time").is_null(), !keep);
            assert_eq!(model.undo_title(), Some("Change Film"));
            // Loading a catalog still pairs the film with its paper.
            let mut loaded = model.state.clone();
            model.pair_film(&mut loaded);
            assert_eq!(loaded.paper, "print_film");
        }
    }

    /// The film tray's search: thumbnails only for its matches, in the order
    /// the tray lists them, without the favourites; cleared, every film
    /// again with the favourites first. Searching never edits.
    #[test]
    fn a_film_search_asks_only_for_its_matching_thumbnails() {
        let prefs = Preferences { previews: true, inspector_pane: "Adjustments".into(), favorite_films: vec!["gold".into()], ..Preferences::default() };
        let mut model = catalog_model(prefs);
        model.source = Some(PathBuf::from("photo.png"));
        let wanted = |model: &Model, paper: bool| -> Vec<String> {
            model.wanted_previews().into_iter().filter_map(|(target, ..)| match target { Target::Stock { id, paper: p } if p == paper => Some(id), _ => None }).collect()
        };
        assert!(wanted(&model, false).is_empty(), "nothing until the tray opens");
        model.open_tray(false);
        assert_eq!(wanted(&model, false), ["gold", "portra"]);
        let (edit, undo) = (model.state.clone(), model.undo_title().map(str::to_owned));
        model.set_tray_query("PORTRA");
        assert_eq!(wanted(&model, false), ["portra"]);
        // A favourite that matches is asked for once, under its group.
        model.set_tray_query("gold color negative");
        assert_eq!(wanted(&model, false), ["gold"]);
        // Both, in catalog order: the favourite no longer leads.
        model.set_tray_query("color");
        assert_eq!(wanted(&model, false), ["portra", "gold"]);
        model.set_tray_query("nothing like it");
        assert!(wanted(&model, false).is_empty());
        // Only spaces, or cleared: everything, favourites first.
        for query in ["   ", ""] {
            model.set_tray_query(query);
            assert_eq!(wanted(&model, false), ["gold", "portra"]);
        }
        // Papers have no search; one tray at a time. Lab Scanners lead the output tray.
        model.open_tray(true);
        assert!(model.previews.open(true) && !model.previews.open(false));
        let expected_output = [
            crate::tray_rules::SCANNER_FRONTIER,
            crate::tray_rules::SCANNER_NORITSU,
            crate::tray_rules::SCANNER_NEUTRAL,
            crate::tray_rules::SCANNER_RAW,
            "endura",
            "crystal",
        ];
        assert_eq!(wanted(&model, true), expected_output);
        assert!(wanted(&model, false).is_empty());
        model.set_tray_query("crystal");
        assert_eq!(wanted(&model, true), expected_output);
        assert_eq!((model.state.clone(), model.undo_title().map(str::to_owned)), (edit, undo));
    }

    /// The GPUI app's paper list searches too (its scanners as well); ↑ ↓
    /// step down the columns. Searching never edits; stepping tries.
    #[test]
    fn the_gpui_paper_list_searches_and_steps_by_rows() {
        let prefs = Preferences { previews: true, inspector_pane: "Adjustments".into(), ..Preferences::default() };
        let mut model = catalog_model(prefs);
        model.scan_tab = true;
        model.source = Some(PathBuf::from("photo.png"));
        let ids = |model: &Model| -> Vec<String> { model.tray_sections().into_iter().flat_map(|s| s.stocks.into_iter().map(|e| e.id)).collect() };
        model.open_tray(true);
        let (edit, undo) = (model.state.clone(), model.undo_title().map(str::to_owned));
        model.set_tray_query("crystal");
        assert_eq!(ids(&model), ["crystal"]);
        model.set_tray_query("noritsu");
        assert_eq!(ids(&model), [crate::tray_rules::SCANNER_NORITSU]);
        model.set_tray_query("");
        assert_eq!((model.state.clone(), model.undo_title().map(str::to_owned)), (edit, undo));
        // Frontier · Noritsu / Neutral · Raw / Endura · Crystal: down from
        // the paper (Endura) is held; up goes to the scanner above it.
        assert_eq!(model.tray_current(true, false), "endura");
        model.step_tray_row(false);
        assert_eq!(model.tray_current(true, false), crate::tray_rules::SCANNER_NEUTRAL);
        assert!(model.lab_scan_active());
        model.step_tray_row(true);
        assert_eq!(model.tray_current(true, false), "endura");
        assert!(!model.lab_scan_active());
        model.end_tray(true);
        // Without the Scan tab (Win32) the paper tray still has no search.
        model.scan_tab = false;
        model.open_tray(true);
        model.set_tray_query("crystal");
        assert!(model.tray().is_some_and(|t| t.query.is_empty()));
    }

    /// Linked shifts: a double-click on the track is one step, its first
    /// click undone before the reset (`resetFilterShiftAfterClick`).
    #[test]
    fn a_double_click_on_a_linked_shift_is_one_undo_step() {
        let mut model = catalog_model(Preferences { previews: true, ..Preferences::default() });
        model.source = Some(PathBuf::from("photo.png"));
        model.prefs.filter_shift_link = "together".into();
        model.set_filter_shift(state::FilterLink::MAGENTA, 10.0);
        let (steps, before) = (model.undo.undo.len(), model.state.clone());
        // The first click moves both; the second resets both.
        model.set_filter_shift(state::FilterLink::MAGENTA, 30.0);
        assert_eq!(json::number(model.value(state::FilterLink::YELLOW)), json::number(before.value(state::FilterLink::YELLOW)) + 20.0, "linked");
        model.reset_filter_shift_after_click(state::FilterLink::MAGENTA);
        assert_eq!(json::number(model.value(state::FilterLink::MAGENTA)), json::number(model.default_value(state::FilterLink::MAGENTA)));
        assert_eq!(json::number(model.value(state::FilterLink::YELLOW)), json::number(model.default_value(state::FilterLink::YELLOW)));
        assert_eq!(model.undo.undo.len(), steps + 1, "the click and the reset are one step");
        model.perform_undo();
        assert_eq!(model.state, before, "undo goes back to before the double-click");
    }

    /// A visit to the tray is one undo step however many stocks were tried;
    /// Esc puts back the stock from before; another edit keeps the stock
    /// being tried first, as its own step after the visit's.
    #[test]
    fn a_visit_to_the_tray_is_one_undo_step() {
        let prefs = Preferences { previews: true, favorite_films: vec!["portra".into()], ..Preferences::default() };
        let mut model = catalog_model(prefs);
        model.source = Some(PathBuf::from("photo.png"));
        model.choose_film("gold");
        let steps = model.undo.undo.len();
        let gold = model.state.clone();
        model.open_tray(false);
        model.try_stock("portra");
        assert_eq!(model.state.film, "portra");
        // Not a film in the paper's place, nor a paper as a film.
        model.try_stock("endura");
        assert_eq!(model.state.film, "portra");
        // Back to Scan's Your negative, the first group (as the Mac's
        // `StockTrayRules.step`), held there, and on again.
        model.step_tray(-1);
        assert!(model.is_negative(), "back from the favourites to Your negative");
        model.step_tray(-1);
        assert!(model.is_negative(), "held at the row's start");
        model.step_tray(1);
        assert_eq!((model.state.film.as_str(), model.is_negative()), ("portra", false));
        model.step_tray(1);
        assert_eq!(model.state.film, "gold", "on from the favourites into the group");
        model.step_tray(1);
        assert_eq!(model.state.film, "gold", "held at the row's end");
        model.step_tray(-1);
        assert_eq!(model.state.film, "portra");
        assert_eq!(model.undo.undo.len(), steps, "tries aren't steps");
        assert_eq!(model.tray_before_name().as_deref(), Some("gold"));
        model.end_tray(true);
        assert!(model.tray().is_none());
        assert_eq!((model.undo.undo.len(), model.undo_title()), (steps + 1, Some("Change Film")));
        model.perform_undo();
        assert_eq!(model.state.film, "gold");
        assert_eq!(model.state, model.with_preferences(gold.clone()));

        // Esc: back, and no step.
        model.open_tray(false);
        model.try_stock("portra");
        model.end_tray(false);
        assert_eq!((model.state.film.as_str(), model.undo.undo.len()), ("gold", steps));

        // Another edit keeps the stock first, as a step of its own.
        model.open_tray(false);
        model.try_stock("portra");
        model.set("post.contrast", json!(10));
        assert!(model.tray().is_none());
        assert_eq!(model.undo.undo.len(), steps + 2);
        model.perform_undo();
        assert_eq!(model.state.film, "portra");
        model.perform_undo();
        assert_eq!(model.state.film, "gold");

        // Search: Return tries the first match, then keeps; Esc clears, then goes back.
        model.open_tray(false);
        model.set_tray_query("portra");
        model.tray_submit();
        assert_eq!(model.state.film, "portra");
        assert!(model.tray().is_some());
        model.tray_cancel_search();
        assert_eq!(model.tray().map(|t| t.query.as_str()), Some(""));
        model.tray_cancel_search();
        assert!(model.tray().is_none());
        assert_eq!(model.state.film, "gold");
        // Cropping and turning the tiles off close it, keeping the stock.
        model.open_tray(false);
        model.try_stock("portra");
        model.set_previews(false);
        assert!(model.tray().is_none());
        assert_eq!((model.state.film.as_str(), model.undo_title()), ("portra", Some("Change Film")));
        model.open_tray(false);
        assert!(model.tray().is_none(), "no tray without its tiles");
    }

    /// Lens corrections: on for every new edit and after Reset, though the
    /// engine's default is off; the switch shows only for a supported RAW.
    #[test]
    fn lens_corrections_are_on_for_new_edits_and_after_reset() {
        let mut model = Model::new(Preferences::default());
        model.apply_catalog(json!({"profiles": [], "defaults": {"io": {"lens_correction": {"enabled": false}, "rotate_cw": 0}}}));
        assert_eq!(model.value(state::LENS_CORRECTION), &json!(true));
        model.set(state::LENS_CORRECTION, json!(false));
        assert_eq!(model.value(state::LENS_CORRECTION), &json!(false));
        model.reset();
        assert_eq!(model.value(state::LENS_CORRECTION), &json!(true));
        let (revision, generation) = (model.revision, model.source_generation);
        let mut frame = rendered(&model, 1200, false);
        frame.result["raw"] = json!(true);
        frame.result["lens_correction_supported"] = json!(true);
        model.render_finished(Ok(frame), revision, generation, FrameKind::Settled);
        // Reset started a new match (Settings matches new photographs), so
        // the frame is held: the match reads `is_raw` at once, the switch
        // follows the frame once it shows.
        assert!(model.is_raw && !model.lens_supported && model.held_frame().is_some());
        model.set_matches_brightness(false);
        assert!(model.held_frame().is_none() && model.preview_current);
        assert!(model.is_raw && model.lens_supported);
    }

    /// The Image Size notice describes the settled preview, so reduced drag
    /// frames don't insert or reword it and move the sliders below it.
    #[test]
    fn drag_frames_keep_the_preview_scale() {
        for settled in [2400, 1200] {
            let mut model = Model::new(Preferences::default());
            let (revision, generation) = (model.revision, model.source_generation);
            model.render_finished(Ok(rendered(&model, settled, false)), revision, generation, FrameKind::Settled);
            let scale = model.preview_scale;
            assert_eq!(scale, settled as f64 / 2400.0);

            model.begin_interaction();
            model.render_finished(Ok(rendered(&model, 600, true)), revision, generation, FrameKind::Drag);
            assert!(model.showing_interactive_frame);
            assert_eq!(model.preview_scale, scale, "A drag frame must not change the Image Size notice");

            model.end_interaction("Adjust");
            model.render_finished(Ok(rendered(&model, settled, false)), revision, generation, FrameKind::Settled);
            assert_eq!(model.preview_scale, scale);
        }
    }

    /// The tone graph's histogram is the shown photograph's: each render
    /// replaces it, and opening another photograph clears it at once.
    #[test]
    fn the_film_histogram_follows_the_shown_photograph() {
        let mut model = Model::new(Preferences::default());
        let (revision, generation) = (model.revision, model.source_generation);
        let mut frame = rendered(&model, 1200, false);
        frame.result["film_histogram"] = json!({"stops": [-8, 8], "ev": 0, "counts": [[1, 2], [3, 4], [5, 6]]});
        model.render_finished(Ok(frame), revision, generation, FrameKind::Settled);
        assert_eq!(model.film_histogram.as_ref().map(|h| h.bins(None)), Some(vec![3.0, 4.0]));
        // A render for the previous photograph is dropped with its histogram.
        let file = std::env::temp_dir().join(format!("negs-film-histogram-{}.png", std::process::id()));
        std::fs::write(&file, b"not a photograph").unwrap();
        model.dirty = 0;
        model.open(&file);
        let _ = std::fs::remove_file(&file);
        assert!(model.film_histogram.is_none());
        assert_ne!(model.dirty & dirty::TONE_GRAPH, 0);
        let mut old = rendered(&model, 1200, false);
        old.result["film_histogram"] = json!({"stops": [-8, 8], "ev": 0, "counts": [[9, 9], [9, 9], [9, 9]]});
        model.render_finished(Ok(old), model.revision, generation, FrameKind::Settled);
        assert!(model.film_histogram.is_none());
    }

    /// Open Folder and a dropped folder open its first photograph in
    /// name order, a RAW for its camera JPEG; a folder without one says so.
    #[test]
    fn a_folder_opens_on_its_first_photograph() {
        let folder = std::env::temp_dir().join(format!("negs-open-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let mut model = Model::new(Preferences::default());
        assert!(!model.open_folder(&folder));
        assert_eq!(model.error.as_deref(), Some(format!("“{}” has no photographs Negs can open.", file_name(&folder)).as_str()));
        model.error = None;
        for name in ["notes.txt", "IMG_10.NEF", "IMG_2.JPG", "IMG_2.NEF", "z.png"] {
            std::fs::write(folder.join(name), b"not a photograph").unwrap();
        }
        assert!(model.open_folder(&folder));
        let opened = model.source.clone();
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(opened.as_deref().and_then(|p| p.file_name()).and_then(|n| n.to_str()), Some("IMG_2.NEF"));
        assert!(model.error.is_none());
    }

    /// #20: a remembered Longest side too large for the crop gives way to
    /// the crop's own longest side instead of refusing the switch, and stays
    /// remembered; one that fits is still used. In a child process with a
    /// profile of its own, since choosing a size saves the preferences.
    #[test]
    fn longest_side_falls_back_to_the_crop_when_the_remembered_one_does_not_fit() {
        super::harness::isolated(concat!(module_path!(), "::longest_side_falls_back_to_the_crop_when_the_remembered_one_does_not_fit"), || {
            let cropped = |remembered: Option<u32>, side: f64| {
                let mut model = catalog_model(Preferences { image_size_long_side: remembered, ..Preferences::default() });
                model.source_size = (6000, 4000);
                let mut next = model.state.clone();
                next.crop.rect = crate::crop::Rect { x: 0.1, y: 0.1, width: side, height: side };
                model.apply(next, "Crop");
                model.choose_image_size(state::SizeMode::LongestSide);
                model
            };
            // 6000 px on a 20% crop needs a 30000 × 20000 px frame, over the limit.
            let model = cropped(Some(6000), 0.2);
            assert_eq!(model.size_mode(), state::SizeMode::LongestSide);
            assert_eq!(state::size_target(&model.state.params), Some(1200));
            assert_eq!(model.size_error, None);
            assert_eq!(model.prefs.image_size_long_side, Some(6000));
            // A remembered value that fits is used as before.
            let model = cropped(Some(6000), 0.5);
            assert_eq!(state::size_target(&model.state.params), Some(6000));
            // Without one, the crop's own side is used, and remembered.
            let model = cropped(None, 0.5);
            assert_eq!(state::size_target(&model.state.params), Some(3000));
            assert_eq!(model.prefs.image_size_long_side, Some(3000));
        });
    }

    /// A catalog with two films and two papers, and defaults for what the
    /// new rules read.
    fn catalog_model(prefs: Preferences) -> Model {
        let mut model = Model::new(prefs);
        let stock = |id: &str, paper: bool, target: &str| json!({"id": id, "name": id, "paper": paper, "positive": false, "bw": false, "target_print": target});
        model.apply_catalog(json!({
            "profiles": [stock("portra", false, "endura"), stock("gold", false, "endura"), stock("endura", true, ""), stock("crystal", true, "")],
            "defaults": {
                "io": {"lens_correction": {"enabled": false}, "rotate_cw": 0, "photo_long_side_px": null, "scan_film": false,
                    "output_cctf_encoding": true, "input_interpretation": {"mode": "auto"}, "raw_white_balance": {"mode": "as_shot"}},
                "prep": {"exposure_ev": 0.0, "shadows": 0.0, "highlights": 0.0},
                "post": {"contrast": 0.0, "saturation": 0.0},
                "camera": {"exposure_compensation_ev": 0.0, "film_format_mm": 35.0, "auto_exposure": true, "auto_exposure_method": "center_weighted"},
                "enlarger": {"print_exposure": 1.0},
            },
        }));
        model.ready = true;
        model
    }

    fn photo(name: &str) -> PathBuf {
        let file = std::env::temp_dir().join(format!("negs-{name}-{}.png", std::process::id()));
        std::fs::write(&file, b"not a photograph").unwrap();
        file
    }

    /// Edits a photograph the way a user would before opening the next.
    fn edit(model: &mut Model) {
        model.choose_film("gold");
        model.set("prep.shadows", json!(30));
        model.set("camera.exposure_compensation_ev", json!(1.5));
        model.set(state::SIZE_TARGET, json!(3000));
        model.set("io.output_cctf_encoding", json!(false));
        model.set("io.rotate_cw", json!(1));
        model.set_border(|b| b.enabled = true, "Change Border");
        model.state.crop.angle = 2.0;
    }

    /// Settings › New photographs: Start fresh (the default) keeps the film,
    /// paper, Image Size and output colour and resets the rest; Keep the
    /// previous edits carries them, apart from crop, rotation and lens
    /// corrections, and the exposure above the match (`LifecycleTests`).
    #[test]
    fn new_photographs_start_fresh_or_keep_the_previous_edits() {
        let file = photo("fresh");
        let mut model = catalog_model(Preferences::default());
        edit(&mut model);
        model.custom_film_format = true;
        model.open(&file);
        let s = &model.state;
        assert_eq!((s.film.as_str(), s.paper.as_str()), ("gold", "endura"));
        assert_eq!(json::number(s.value("prep.shadows")), 0.0);
        assert_eq!(json::number(s.value("camera.exposure_compensation_ev")), 0.0);
        assert_eq!(json::number(s.value(state::SIZE_TARGET)), 3000.0);
        assert_eq!(s.value("io.output_cctf_encoding"), &json!(false));
        assert_eq!((s.rotation(), s.crop, s.border.enabled), (0, CropSettings::default(), false));
        assert_eq!(s.value(state::LENS_CORRECTION), &json!(true));
        assert_eq!(s.brightness_match, Some(state::BrightnessMatch::default()), "Settings › Match new photographs is on");
        assert!(!model.custom_film_format);

        let mut prefs = Preferences::default();
        prefs.fresh_edits = false;
        prefs.match_new_photos = false;
        let mut model = catalog_model(prefs);
        edit(&mut model);
        model.state.brightness_match = Some(state::BrightnessMatch { ev: Some(0.4), ..Default::default() });
        model.set(state::PREP_EXPOSURE, json!(0.9));
        model.open(&file);
        let s = &model.state;
        assert_eq!(json::number(s.value("prep.shadows")), 30.0);
        assert_eq!(json::number(s.value("camera.exposure_compensation_ev")), 1.5);
        assert!(s.border.enabled);
        assert_eq!((s.rotation(), s.crop), (0, CropSettings::default()));
        assert_eq!(s.brightness_match, None);
        assert!((json::number(s.value(state::PREP_EXPOSURE)) - 0.5).abs() < 1e-9, "Only the exposure above the match carries");
        let _ = std::fs::remove_file(file);
    }

    /// Restoring: an older session's Post edits go (no control can undo
    /// them now), and its per-photograph preview limit becomes the setting.
    #[test]
    fn restored_sessions_drop_post_edits_and_lend_the_preview_limit() {
        let file = photo("restore");
        let mut model = catalog_model(Preferences::default());
        let mut state = model.state.clone();
        json::set(&mut state.params, "post.contrast", json!(20));
        json::set(&mut state.params, "prep.shadows", json!(15));
        state.limit_preview = true;
        state.brightness_match = Some(state::BrightnessMatch { ev: Some(0.3), inputs: Some(json!({"a": 1})), highlight_limited: true });
        let session = EditorSession { schema: EditorSession::SCHEMA, source: file.clone(), state, inspector_visible: true, fit_image: true, library: false };
        model.open_restoring(&file, Some(session.clone()));
        assert_eq!(json::number(model.state.value("post.contrast")), 0.0);
        assert_eq!(json::number(model.state.value("prep.shadows")), 15.0);
        assert_eq!((model.prefs.limit_preview, model.state.limit_preview), (Some(true), true));
        assert_eq!(model.state.brightness_match, session.state.brightness_match, "The match restores with the session");
        // Once a preference, a session no longer changes it.
        model.prefs.limit_preview = Some(false);
        model.open_restoring(&file, Some(session));
        assert_eq!((model.prefs.limit_preview, model.state.limit_preview), (Some(false), false));
        let _ = std::fs::remove_file(file);
    }

    /// Limit preview to 12 MP is a preference: Undo and Reset leave it.
    #[test]
    fn the_preview_limit_stays_through_undo_and_reset() {
        let mut model = catalog_model(Preferences::default());
        model.set("prep.shadows", json!(10));
        model.prefs.limit_preview = Some(true);
        model.replace_state(model.state.clone());
        assert!(model.state.limit_preview);
        model.perform_undo();
        assert!(model.state.limit_preview && json::number(model.value("prep.shadows")) == 0.0);
        model.reset();
        assert!(model.state.limit_preview);
        assert_eq!(model.undo_title(), Some("Reset Adjustments"));
    }

    /// Lab › Film format: a format writes its long edge; Custom keeps the
    /// value and the slider until a format, Reset or Start fresh.
    #[test]
    fn film_formats_write_the_long_edge() {
        let mut model = catalog_model(Preferences::default());
        assert!(!model.film_format_custom(), "The engine's 35 is 135");
        model.choose_film_format(Some(4));
        assert_eq!(json::number(model.value("camera.film_format_mm")), 70.0);
        model.choose_film_format(None);
        assert!(model.film_format_custom());
        assert_eq!(json::number(model.value("camera.film_format_mm")), 70.0, "Custom keeps the value");
        model.choose_film_format(Some(0));
        assert!(!model.film_format_custom());
        model.set("camera.film_format_mm", json!(45));
        assert!(model.film_format_custom(), "A value no format has reads as Custom");
        model.reset();
        assert!(!model.film_format_custom());
    }

    /// A solve as the helper answers it.
    fn solve(model: &mut Model, inputs: Value, ev: f64) {
        let id = model.match_request.load(std::sync::atomic::Ordering::Relaxed);
        let generation = model.source_generation;
        model.matching_brightness = true;
        model.brightness_solved(id, generation, inputs, Ok(json!({"exposure_ev": ev, "highlight_limited": false})));
    }

    fn matched(model: &Model) -> f64 {
        json::number(model.value(state::PREP_EXPOSURE))
    }

    /// The match moves the total; Exposure is the offset above it and
    /// survives a new match; Undo restores the film with its match; answers
    /// for other inputs or superseded requests are dropped (`ExposurePlacementTests`).
    #[test]
    fn brightness_matches_apply_for_their_own_inputs() {
        let mut model = catalog_model(Preferences::default());
        model.is_raw = true;
        model.set_matches_brightness(true);
        assert!(model.brightness_match_pending());
        assert_eq!(model.brightness_match_note().as_deref(), Some("Matching…"));
        let first = state::match_inputs(&model.state);
        solve(&mut model, first.clone(), 0.8);
        assert_eq!((matched(&model), model.exposure_offset()), (0.8, 0.0));
        assert!(!model.brightness_match_pending() && !model.exposure_offset_modified());
        assert_eq!(model.brightness_match_note().as_deref(), Some("Starts at +0.80 EV to match the camera."));
        let (low, high) = model.exposure_offset_range();
        assert!((low + 3.8).abs() < 1e-9 && (high - 2.2).abs() < 1e-9, "The total stays within ±3 EV");
        // Prep and the print exposure are the user's: they never re-solve.
        model.set("prep.shadows", json!(20));
        model.set("enlarger.print_exposure", json!(1.2));
        assert!(!model.brightness_match_pending());
        model.set_exposure_offset(0.5);
        assert!((matched(&model) - 1.3).abs() < 1e-9 && model.exposure_offset_modified());
        let before = model.state.clone();
        // Another paper prints brighter: the match is stale until solved again.
        model.choose_paper("crystal");
        assert!(model.brightness_match_pending());
        solve(&mut model, first.clone(), 0.1);
        assert!(model.brightness_match_pending(), "An answer for the old paper is dropped");
        let inputs = state::match_inputs(&model.state);
        solve(&mut model, inputs, 1.4);
        assert!((matched(&model) - 1.9).abs() < 1e-9 && (model.exposure_offset() - 0.5).abs() < 1e-9);
        // Under 0.05 EV only marks the match current.
        model.choose_paper("endura");
        let inputs = state::match_inputs(&model.state);
        solve(&mut model, inputs, 1.42);
        assert!((matched(&model) - 1.9).abs() < 1e-9 && !model.brightness_match_pending());
        model.perform_undo();
        model.perform_undo();
        assert_eq!(model.state, before, "Undo restores the paper with its match");
        assert!(!model.brightness_match_pending());
        // A request superseded by opening another photograph is dropped.
        let id = model.match_request.load(std::sync::atomic::Ordering::Relaxed);
        model.cancel_brightness_match();
        model.choose_paper("crystal");
        let (inputs, generation) = (state::match_inputs(&model.state), model.source_generation);
        model.brightness_solved(id, generation, inputs, Ok(json!({"exposure_ev": 2.0})));
        assert!(model.brightness_match_pending());
    }

    #[test]
    fn a_scanners_auto_balance_rests_the_match() {
        let mut model = catalog_model(Preferences::default());
        model.is_raw = true;
        model.set_matches_brightness(true);
        let inputs = state::match_inputs(&model.state);
        solve(&mut model, inputs, 0.8);
        model.set_exposure_offset(0.5);
        // `matched` is the total the engine gets.
        let ev = |m: &Model| m.state.brightness_match.as_ref().and_then(|m| m.ev);
        // A scanner without Auto balance is matched as a paper is.
        model.choose_lab_scanner("frontier");
        assert!(model.brightness_match_pending());
        let inputs = state::match_inputs(&model.state);
        solve(&mut model, inputs, 0.6);
        assert!((matched(&model) - 1.1).abs() < 1e-9);
        // With it, the match is 0 EV at once and the user's exposure stays.
        for auto in ["density", "color"] {
            model.set("lab_scan.auto", json!(auto));
            assert!(!model.brightness_match_pending() && !model.matching_brightness && !model.outputs_wait(), "{auto}");
            assert_eq!(ev(&model), Some(0.0), "{auto}");
            assert!((matched(&model) - 0.5).abs() < 1e-9 && (model.exposure_offset() - 0.5).abs() < 1e-9, "{auto}");
            assert_eq!(model.brightness_match_note().as_deref(), Some("The scanner’s Auto balance sets the brightness."));
        }
        assert!(model.brightness_match_active() && !model.shows_meter());
        // One solved under Auto balance before it rested stays, and is named.
        let kept = model.state.brightness_match.clone();
        model.state.brightness_match.as_mut().unwrap().ev = Some(-2.0);
        assert!(!model.brightness_match_pending());
        assert_eq!(model.brightness_match_note().as_deref(), Some("Starts at −2.00 EV to match the camera."));
        model.state.brightness_match = kept;
        // Nor does a photograph without a camera preview stand in the way.
        model.brightness_failure = Some((model.source_generation, None, "This RAW has no camera preview to match.".into()));
        assert_eq!(model.brightness_match_unavailable(), None);
        model.brightness_failure = None;
        // Undo brings the scanner back with the match it had.
        model.perform_undo();
        model.perform_redo();
        assert_eq!(ev(&model), Some(0.0));
        assert!((matched(&model) - 0.5).abs() < 1e-9);
        // Not between a slider's frames.
        model.begin_interaction();
        model.set("lab_scan.contrast", json!(1.0));
        assert!(model.brightness_match_pending());
        model.end_interaction("Change Adjustment");
        assert!(!model.brightness_match_pending());
        // Back to a paper: solved again, under the same exposure of the user's.
        model.choose_paper("crystal");
        assert!(model.brightness_match_pending());
        assert_eq!(model.brightness_match_note().as_deref(), Some("Matching…"));
        let inputs = state::match_inputs(&model.state);
        solve(&mut model, inputs, 1.2);
        assert_eq!(ev(&model), Some(1.2));
        assert!((matched(&model) - 1.7).abs() < 1e-9 && (model.exposure_offset() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn turning_matching_off_keeps_the_brightness() {
        let mut model = catalog_model(Preferences::default());
        model.is_raw = true;
        model.set_matches_brightness(true);
        let inputs = state::match_inputs(&model.state);
        solve(&mut model, inputs, 0.6);
        model.set_matches_brightness(false);
        assert_eq!(model.undo_title(), Some("Stop Matching Camera Brightness"));
        assert!(!model.brightness_match_active() && model.shows_meter());
        assert_eq!((matched(&model), model.exposure_offset()), (0.6, 0.6), "Off, Exposure shows all of it");
        model.choose_paper("crystal");
        assert!(!model.brightness_match_pending(), "Off, nothing re-solves");
        model.set_matches_brightness(true);
        assert_eq!(matched(&model), 0.0);
        assert!(!model.shows_meter(), "While matched the meter hides unless changed");
        model.set("camera.auto_exposure_method", json!("matrix"));
        assert!(model.shows_meter());
    }

    /// A RAW without a usable preview can't be matched, for the photograph;
    /// a failed solve holds until the next edit; the engine's reasons are
    /// worded for the note.
    #[test]
    fn failed_matches_explain_themselves() {
        let mut model = catalog_model(Preferences::default());
        model.is_raw = true;
        model.set_matches_brightness(true);
        let (id, generation) = (model.match_request.load(std::sync::atomic::Ordering::Relaxed), model.source_generation);
        let inputs = state::match_inputs(&model.state);
        model.brightness_solved(id, generation, inputs.clone(), Err(crate::brightness::Unusable("This RAW has no camera preview to match.".into()).into()));
        assert_eq!(model.brightness_match_unavailable().as_deref(), Some("This RAW has no camera preview to match."));
        assert!(!model.brightness_match_active() && !model.brightness_match_pending() && model.shows_meter());
        model.set("prep.shadows", json!(5));
        assert!(model.brightness_match_unavailable().is_some(), "Another try can't find a preview either");

        let mut model = catalog_model(Preferences::default());
        model.is_raw = true;
        model.set_matches_brightness(true);
        let inputs = state::match_inputs(&model.state);
        let generation = model.source_generation;
        model.brightness_solved(model.match_request.load(std::sync::atomic::Ordering::Relaxed), generation, inputs, Err(anyhow!("Camera brightness requires exposure outside the supported ±3 EV range")));
        assert_eq!(model.brightness_match_note().as_deref(), Some("Matching would take more than ±3 EV."));
        assert!(!model.brightness_match_pending());
        model.choose_paper("crystal");
        assert!(model.brightness_match_pending(), "The next edit tries again");
        // Files: matching reads their own tags.
        model.is_raw = false;
        model.set("io.input_interpretation.mode", json!("assume"));
        assert!(model.brightness_match_unavailable().unwrap().contains("Set Input Colour to Automatic"));
    }

    /// Save and Export wait for a pending match, then run.
    #[test]
    fn outputs_wait_for_a_pending_match() {
        let mut model = catalog_model(Preferences::default());
        model.is_raw = true;
        model.set_matches_brightness(true);
        let ran = std::rc::Rc::new(std::cell::Cell::new(0));
        let counter = ran.clone();
        model.after_brightness(Output::Save, move |_| counter.set(counter.get() + 1));
        assert_eq!(ran.get(), 0);
        assert_eq!(model.status, "Matching camera brightness…");
        model.preview_current = true;
        let inputs = state::match_inputs(&model.state);
        solve(&mut model, inputs, 0.2);
        // The solved exposure develops again; the output waits for that preview.
        model.preview_current = false;
        model.settle_outputs();
        assert_eq!(ran.get(), 0);
        model.preview_current = true;
        model.settle_outputs();
        assert_eq!(ran.get(), 1);
        model.after_brightness(Output::Save, move |_| ran.set(ran.get() + 10));
    }

    /// Favourites lead the film tiles' thumbnails, in the order starred.
    #[test]
    fn favourites_come_first() {
        let mut model = catalog_model(Preferences::default());
        model.prefs.toggle_favorite("gold", false);
        model.prefs.toggle_favorite("crystal", true);
        model.prefs.toggle_favorite("missing", false);
        assert_eq!(model.favorite_stocks(false).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["gold"]);
        assert_eq!(model.favorite_stocks(true).iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["crystal"]);
    }

    /// `render_step`'s inputs, as the Mac's `QuickFrameStepTests` sets them:
    /// a 24 MP photograph on a canvas at a quarter of its pixels per side.
    #[derive(Clone, Copy)]
    struct Step {
        interacting: bool,
        scale: Option<f64>,
        pixels: f64,
        has_frame: bool,
        done: bool,
        reuses: bool,
    }

    impl Default for Step {
        fn default() -> Self {
            Step { interacting: false, scale: Some(0.25), pixels: 24e6, has_frame: true, done: false, reuses: false }
        }
    }

    impl Step {
        fn step(self) -> RenderStep {
            render_step(self.interacting, self.scale, self.pixels, self.has_frame, self.done, self.reuses)
        }
    }

    /// The Mac's `testDiscreteEditsOfLargePhotosRenderAQuickFrameFirst`.
    #[test]
    fn discrete_edits_of_large_photos_render_a_quick_frame_first() {
        let s = Step::default();
        assert_eq!(s.step(), RenderStep::Quick(0.25));
        assert_eq!(Step { done: true, ..s }.step(), RenderStep::Settled, "its quick frame is done: settle");
        assert_eq!(Step { has_frame: false, ..s }.step(), RenderStep::Settled, "a new photograph has no frame to replace yet");
        assert_eq!(Step { reuses: true, ..s }.step(), RenderStep::Settled, "post-only edits reuse the helper's output");
        assert_eq!(Step { pixels: 4e6, ..s }.step(), RenderStep::Settled, "small photographs render fast enough");
        assert_eq!(Step { scale: Some(0.8), ..s }.step(), RenderStep::Settled, "the canvas shows most pixels anyway");
        assert_eq!(Step { scale: Some(1.0), ..s }.step(), RenderStep::Settled, "zoomed in");
        assert_eq!(Step { scale: None, ..s }.step(), RenderStep::Settled, "no canvas");
        // The limits themselves: 4.5 MP and half the pixels are in.
        assert_eq!(Step { pixels: QUICK_FRAME_MIN_PIXELS, ..s }.step(), RenderStep::Quick(0.25));
        assert_eq!(Step { pixels: QUICK_FRAME_MIN_PIXELS - 1.0, ..s }.step(), RenderStep::Settled);
        let half = QUICK_FRAME_MAX_PIXEL_FRACTION.sqrt();
        assert_eq!(Step { scale: Some(half - 1e-9), ..s }.step(), RenderStep::Quick(half - 1e-9));
        assert_eq!(Step { scale: Some(half + 1e-9), ..s }.step(), RenderStep::Settled);
        assert_eq!(Step { scale: Some(0.0), ..s }.step(), RenderStep::Settled, "no canvas (`set_fixed_scale(Some(0.0))`)");
    }

    /// The Mac's `testDragsAreUnchanged`.
    #[test]
    fn drags_are_unchanged() {
        let s = Step { interacting: true, ..Step::default() };
        assert_eq!(s.step(), RenderStep::Drag(0.25));
        assert_eq!(Step { pixels: 1e6, has_frame: false, done: true, reuses: true, ..s }.step(), RenderStep::Drag(0.25));
        assert_eq!(Step { scale: Some(1.0), ..s }.step(), RenderStep::Settled);
        assert_eq!(Step { scale: None, ..s }.step(), RenderStep::Settled);
        assert_eq!(RenderStep::Drag(0.25).kind(), FrameKind::Drag);
        assert_eq!(RenderStep::Quick(0.25).kind(), FrameKind::Quick);
        assert_eq!((RenderStep::Quick(0.3).interactive_scale(), RenderStep::Settled.interactive_scale()), (Some(0.3), None));
    }

    /// The canvas scale is in physical pixels (`view.zoom`, PerMonitorV2):
    /// the same window in DIPs shows 1.5 times the pixels at 150 %. A
    /// 1300 DIP wide view of the 3072 px test photograph gets a quick frame
    /// at 100 % and 150 %; a 2000 DIP one only at 100 %.
    #[test]
    fn the_quick_frame_limit_counts_physical_pixels() {
        let photo = (3072.0, 2048.0);
        let step = |view_dips: f64, dpi_scale: f64| {
            let screen_scale = view_dips * dpi_scale / photo.0;
            Step { scale: Some(screen_scale), pixels: photo.0 * photo.1, ..Step::default() }.step()
        };
        assert!(matches!(step(1300.0, 1.0), RenderStep::Quick(s) if (s - 0.4232).abs() < 1e-3));
        assert!(matches!(step(1300.0, 1.5), RenderStep::Quick(s) if (s - 0.6348).abs() < 1e-3));
        assert!(matches!(step(2000.0, 1.0), RenderStep::Quick(_)));
        assert_eq!(step(2000.0, 1.5), RenderStep::Settled, "0.98 of the pixels per side");
        // The measurements' window: 1600 × 1000 DIP at 125 % on the 60 MP DNG.
        assert!(matches!(Step { scale: Some(1300.0 * 1.25 / 9504.0), pixels: 9504.0 * 6320.0, ..Step::default() }.step(), RenderStep::Quick(_)));
    }

    /// The Mac's `testReuseKeyIgnoresOnlyPostAndThePreviewPath`, plus: the
    /// comparison is by value (`json::same`), and the crop is in the key.
    #[test]
    fn the_reuse_key_ignores_only_post_and_the_preview_path() {
        let command = json!({
            "command": "render", "film": "a", "preview_path": "C:\\x",
            "params": {"post": {"contrast": 0}, "camera": {"exposure_compensation_ev": 0}},
        });
        let mut post = command.clone();
        post["params"]["post"]["contrast"] = json!(20);
        post["preview_path"] = json!("C:\\y");
        assert!(json::same(&reuse_key(&command), &reuse_key(&post)));
        assert!(reuse_key(&post).get("preview_path").is_none());
        assert_eq!(reuse_key(&post)["params"]["post"], Value::Null);
        let mut camera = command.clone();
        camera["params"]["camera"]["exposure_compensation_ev"] = json!(1);
        assert!(!json::same(&reuse_key(&command), &reuse_key(&camera)));
        let mut scaled = command.clone();
        scaled["interactive_scale"] = json!(0.25);
        assert!(!json::same(&reuse_key(&command), &reuse_key(&scaled)));
        // 0 and 0.0 are the same value.
        let mut float = command.clone();
        float["params"]["camera"]["exposure_compensation_ev"] = json!(0.0);
        assert_ne!(reuse_key(&command), reuse_key(&float));
        assert!(json::same(&reuse_key(&command), &reuse_key(&float)));
        // A crop (Longest side) is part of the request, so of the key: the
        // helper itself keys on the resolved working size instead.
        let mut cropped = command.clone();
        cropped["crop"] = json!({"x": 0.1, "y": 0.1, "width": 0.5, "height": 0.5, "angle": 0});
        assert!(!json::same(&reuse_key(&command), &reuse_key(&cropped)));
    }

    /// A quick frame is a preview of the edit, not the edit's frame: Save,
    /// the export-size flag and the render id stay as they were; the status
    /// says "Preview", with the backend. (The preview cache: lifecycle test.)
    #[test]
    fn a_quick_frame_is_not_the_current_preview() {
        let mut model = Model::new(Preferences::default());
        model.render_id = 7;
        model.render_at_export_size = true;
        let mut quick = rendered(&model, 600, true);
        quick.result["backend"] = json!("cpu");
        model.present(quick, FrameKind::Quick);
        assert!(!model.preview_current && !model.can_save() && model.showing_interactive_frame);
        assert_eq!((model.render_id, model.render_at_export_size), (7, true));
        assert_eq!(model.status, "Preview · 600 × 400 · developed in 0.01 s on the CPU");
        assert!(model.shows_quick_frame());
        assert_eq!(model.shown_frame.map(|f| f.kind), Some(FrameKind::Quick));
        // A settled frame of the same edit replaces it.
        model.present(rendered(&model, 2400, false), FrameKind::Settled);
        assert!(model.preview_current && !model.shows_quick_frame() && model.render_id == 1);
    }
}

// The film and paper tray: trying, keeping and going back.
mod tray;

// Your negative: the base, the balance, the pickers.
pub mod negative;

// Compare and Original ⌄.
pub mod compare;

// Retouch › Heal.
pub mod dodge_burn;
pub mod retouch;

#[cfg(test)]
pub mod harness;
#[cfg(test)]
mod lifecycle_tests;
#[cfg(all(test, unix))]
mod plugin_tests;

/// Presets through the real helper (`target\release`, built from this
/// checkout); skipped without it. `NEGS_PRESETS_TEST_DIR` (or
/// `%USERPROFILE%\negs-presets-test`) adds every file there.
#[cfg(test)]
mod preset_tests {
    use super::*;
    use crate::preset_sheet::{Section, Tick};
    use std::sync::mpsc;

    struct Live {
        model: Model,
        engine: Arc<EngineClient>,
        folder: PathBuf,
    }

    impl Drop for Live {
        fn drop(&mut self) {
            self.engine.stop();
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    fn ask(engine: &EngineClient, command: Value) -> Result<Value> {
        let (sender, receiver) = mpsc::channel();
        engine.request(command, Duration::from_secs(300), move |result| {
            let _ = sender.send(result);
        });
        receiver.recv()?.map(|(_, value)| value)
    }

    /// A model with the helper's catalog and an empty Presets folder. Its
    /// own requests go nowhere (no window); tests ask the helper themselves.
    fn live(test: &str) -> Option<Live> {
        let Ok(paths) = EnginePaths::locate() else {
            assert!(std::env::var_os("NEGS_REQUIRE_HELPER").is_none(), "NEGS_REQUIRE_HELPER is set and the release helper isn't built");
            eprintln!("skipped: build the release helper first");
            return None;
        };
        let engine = Arc::new(EngineClient::start(paths).ok()?);
        let catalog = ask(&engine, json!({"command": "catalog"})).unwrap();
        assert_eq!(catalog["capabilities"]["presets"], json!(true), "the helper predates presets");
        let mut model = Model::new(Preferences::default());
        model.apply_catalog(catalog);
        model.ready = true;
        model.engine = Some(engine.clone());
        let folder = std::env::temp_dir().join(format!("negs-presets-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        model.preset_library = presets::Library::new(folder.clone());
        Some(Live { model, engine, folder })
    }

    impl Live {
        /// What the panel does on a click, with the helper's answer.
        fn apply(&mut self, name: &str, text: &str) -> Result<()> {
            let snapshot = self.model.state.clone();
            let result = ask(&self.engine, json!({"command": "preset_import", "text": text, "params": snapshot.params,
                "film": snapshot.film, "paper": snapshot.paper}))?;
            self.model.preset_imported(name.into(), text.into(), snapshot, 0, Ok((0, result)));
            match self.model.error.take() {
                Some(error) => Err(anyhow!(error)),
                None => Ok(()),
            }
        }

        /// The New Preset sheet as it opens, `ticked`, and saved.
        fn export_with(&mut self, ticked: impl FnOnce(&mut PresetSheet)) -> String {
            self.model.cancel_preset_sheet();
            self.model.new_preset();
            let mut sheet = self.model.preset_sheet.take().expect("the sheet opens");
            ticked(&mut sheet);
            let result = ask(&self.engine, sheet.command()).unwrap();
            result["text"].as_str().unwrap().to_owned()
        }

        /// With everything ticked.
        fn export(&mut self) -> String {
            self.export_with(|sheet| sheet.set_all(true))
        }

        /// What the panel does with a file it lists.
        fn check(&mut self, name: &str, text: &str) -> PresetFile {
            let file = self.model.preset_library.add(text.as_bytes(), name).unwrap();
            self.model.refresh_presets();
            let result = ask(&self.engine, json!({"command": "preset_import", "text": text}));
            self.model.preset_checked(file.clone(), text.to_owned(), result.map(|v| (0, v)));
            file
        }
    }

    const DOUBLE_X: &str = r#"{"simulation": {"film_stock": "kodak_doublex", "print_paper": "kodak_2302"},
        "film_chemistry": {"development_time": 8.0}, "couplers": {"langmuir_donor_k_rgb": [Infinity, 1.0, 1.0]},
        "camera": {"exposure_compensation_ev": -0.5}, "load_raw": {"white_balance": "daylight"}}"#;

    #[test]
    fn applying_is_one_undo_step_and_keeps_the_photographs_settings() {
        let Some(mut live) = live("apply") else { return };
        let model = &mut live.model;
        // The photograph's own settings, which a preset never changes.
        model.set(state::SIZE_TARGET, json!(3000));
        model.set("io.rotate_cw", json!(1));
        model.set("post.contrast", json!(20));
        model.set("settings.use_cat16", json!(false));
        model.set(state::LENS_CORRECTION, json!(false));
        model.set("camera.exposure_compensation_ev", json!(1.5));
        model.prefs.limit_preview = Some(true);
        model.replace_state(model.state.clone());
        let before = model.state.clone();
        let steps = model.undo.undo.len();

        live.apply("Double-X", DOUBLE_X).unwrap();
        let model = &mut live.model;
        assert_eq!((model.state.film.as_str(), model.state.paper.as_str()), ("kodak_doublex", "kodak_2302"));
        assert_eq!(model.value("camera.exposure_compensation_ev"), &json!(-0.5));
        // Snapped to a time Double-X lists, so the Development list shows it.
        assert_eq!(json::number(model.value("film_render.development_time")), 9.0);
        assert_eq!(model.value("film_render.dir_couplers.langmuir_donor_k_rgb.0"), &Value::Null);
        assert_eq!(model.value("io.raw_white_balance.mode"), &json!("daylight"));
        for path in [state::SIZE_TARGET, "io.rotate_cw", "post.contrast", "settings.use_cat16", state::LENS_CORRECTION] {
            assert!(json::same(model.value(path), before.value(path)), "{path}");
        }
        assert!(model.state.limit_preview);
        assert_eq!(model.undo.undo.len(), steps + 1);
        assert_eq!(model.undo_title(), Some("Apply Preset “Double-X”"));
        assert_eq!(model.status, "Applied preset “Double-X”");
        model.perform_undo();
        assert_eq!(model.state, before);
        model.perform_redo();
        assert_eq!(model.state.film, "kodak_doublex");
        assert_eq!(model.value("camera.exposure_compensation_ev"), &json!(-0.5));
    }

    #[test]
    fn prep_and_cat16_travel_with_a_preset_and_apply_as_one_undo_step() {
        let Some(mut live) = live("prep") else { return };
        let model = &mut live.model;
        model.set("prep.highlights", json!(-40));
        model.set("prep.shadows", json!(25));
        model.set("settings.use_cat16", json!(false));
        // Prep starts unticked: the sheet as it opens leaves it out.
        let without = live.export_with(|_| {});
        assert!(serde_json::from_str::<Value>(&without).unwrap().get("prep").is_none());
        let with = live.export_with(|sheet| sheet.toggle(Section::Prep));

        // Another photograph, with its own Prep and matched exposure.
        let model = &mut live.model;
        for (path, value) in [("prep.highlights", json!(10)), ("prep.shadows", json!(0)), ("prep.contrast", json!(30)),
            (state::PREP_EXPOSURE, json!(0.7)), ("settings.use_cat16", json!(true))] {
            model.set(path, value);
        }
        model.state.brightness_match = Some(state::BrightnessMatch { ev: Some(0.4), ..Default::default() });
        model.replace_state(model.state.clone());
        let before = model.state.clone();
        let steps = model.undo.undo.len();
        let prep = |m: &Model, path: &str| json::number(m.value(path));

        live.apply("Tone", &with).unwrap();
        let model = &mut live.model;
        assert_eq!(prep(model, "prep.highlights"), -40.0);
        assert_eq!(prep(model, "prep.shadows"), 25.0);
        assert_eq!(prep(model, "prep.contrast"), 0.0, "everything else at its default");
        assert!((prep(model, state::PREP_EXPOSURE) - 0.7).abs() < 1e-6, "the photograph's exposure stays");
        assert_eq!(model.state.brightness_match.as_ref().and_then(|m| m.ev), Some(0.4));
        assert!((model.exposure_offset() - 0.3).abs() < 1e-6);
        assert_eq!(model.value("settings.use_cat16"), &json!(false));
        assert_eq!(model.undo.undo.len(), steps + 1);
        model.perform_undo();
        assert_eq!(model.state, before);

        // Without Prep the photograph's stays; CAT16 still comes, with Scan.
        live.apply("Look", &without).unwrap();
        let model = &mut live.model;
        assert_eq!(prep(model, "prep.highlights"), 10.0);
        assert_eq!(prep(model, "prep.contrast"), 30.0);
        assert_eq!(model.value("settings.use_cat16"), &json!(false));

        // The list knows which file carries Prep.
        for (text, name, carries) in [(&with, "Tone", true), (&without, "Look", false)] {
            let file = live.check(name, text);
            assert!(matches!(live.model.preset_status.get(&file), Some(PresetStatus::Valid { prep, .. }) if *prep == carries), "{name}");
        }
    }

    #[test]
    fn a_chosen_preset_applies_only_what_it_holds_with_its_border() {
        let Some(mut live) = live("chosen") else { return };
        let model = &mut live.model;
        model.choose_film("kodak_portra_400");
        model.set("camera.lens_blur_um", json!(6.0));
        model.set("camera.exposure_compensation_ev", json!(1.0));
        model.set_border(|b| (b.enabled, b.color) = (true, BorderColor::BLACK), "Change Border");
        // Lens blur and the border, nothing else.
        let text = live.export_with(|sheet| {
            sheet.set_all(false);
            sheet.toggle(Section::Lab);
            sheet.toggle_rest(Section::Lab);
            let exposure = sheet.groups.iter().find(|g| g.section == Section::Lab).unwrap().rows.iter().position(|r| r.title == "Exposure compensation");
            sheet.toggle_row(Section::Lab, exposure.unwrap());
            sheet.toggle(Section::Border);
        });
        let model = &mut live.model;
        model.choose_film("kodak_ektar_100");
        model.set("camera.lens_blur_um", json!(0.0));
        model.set("camera.exposure_compensation_ev", json!(-0.5));
        model.set_border(|b| b.enabled = false, "Change Border");
        let before = model.state.clone();
        let steps = model.undo.undo.len();

        live.apply("Soft", &text).unwrap();
        let model = &mut live.model;
        assert_eq!((model.state.film.as_str(), model.state.paper.as_str()), ("kodak_ektar_100", before.paper.as_str()));
        assert_eq!(json::number(model.value("camera.lens_blur_um")), 6.0);
        assert_eq!(model.value("camera.exposure_compensation_ev"), &json!(-0.5));
        assert!(model.state.border.enabled);
        assert_eq!(model.state.border.color, BorderColor::BLACK);
        assert_eq!(model.undo.undo.len(), steps + 1);
        model.perform_undo();
        assert_eq!(model.state, before);

        // Its tile depends on the film and everything but the lens blur.
        let file = live.check("Soft", &text);
        let model = &mut live.model;
        let status = model.preset_status.get(&file).unwrap();
        assert!(matches!(status, PresetStatus::Valid { includes: Some(_), border: Some(_), prep: false, .. }));
        let replaced = model.preset_replaces(status, &model.state);
        assert_eq!(replaced, previews::Replaced { params: vec!["camera.lens_blur_um".into()], film: false, paper: false });
    }

    #[test]
    fn a_preset_on_a_negative_keeps_how_its_read_and_its_tile_follows_that() {
        let Some(mut live) = live("chosen-negative") else { return };
        let text = live.export();
        let file = live.check("All", &text);
        let model = &mut live.model;
        let status = model.preset_status.get(&file).unwrap().clone();
        let scene = model.preset_replaces(&status, &model.state);
        assert!(scene.film && scene.paper);
        for path in ["enlarger.print_exposure", "io.raw_white_balance.mode", "lab_scan.keys.d", "io.scan_film"] {
            assert!(scene.params.iter().any(|p| p == path), "{path}");
        }
        let mut negative = model.state.clone();
        json::set(&mut negative.params, crate::negative::ROUTE_PATH, json!(crate::negative::ROUTE));
        let replaced = model.preset_replaces(&status, &negative);
        assert!(!replaced.film && !replaced.paper);
        for path in ["enlarger.print_exposure", "enlarger.m_filter_shift", "io.raw_white_balance.mode", "film_render.base.cyan", "lab_scan.keys.d",
            "io.scan_film", "lab_scan.active"]
        {
            assert!(!replaced.params.iter().any(|p| p == path), "{path}");
        }
        assert!(replaced.params.iter().any(|p| p == "camera.lens_blur_um"));
    }

    #[test]
    fn the_sheet_saves_under_a_free_name_and_remembers_its_groups() {
        let Some(mut live) = live("sheet") else { return };
        live.model.preset_library.add(DOUBLE_X.as_bytes(), "Mine").unwrap();
        live.model.refresh_presets();
        live.model.new_preset();
        let film = live.model.film_name();
        assert_eq!(live.model.preset_sheet.as_ref().unwrap().suggested, film);
        // Cancel remembers nothing.
        live.model.preset_sheet.as_mut().unwrap().set_all(false);
        live.model.cancel_preset_sheet();
        assert_eq!((live.model.preset_sheet.is_none(), &live.model.prefs.preset_groups), (true, &None));
        // Nothing ticked: Save does nothing.
        live.model.new_preset();
        live.model.preset_sheet.as_mut().unwrap().set_all(false);
        live.model.save_preset("New");
        assert!(live.model.preset_sheet.is_some() && live.model.prefs.preset_groups.is_none());
        live.model.preset_sheet.as_mut().unwrap().toggle(Section::Scan);
        for (name, problem) in [("  ", "Enter a name."), ("mine", "A preset named “mine” already exists."), ("a/b", "can’t contain")] {
            live.model.save_preset(name);
            let error = live.model.preset_sheet.as_ref().unwrap().error.clone().unwrap();
            assert!(error.contains(problem), "{error}");
        }
        live.model.save_preset(" Scan look ");
        assert!(live.model.preset_sheet.is_none());
        assert_eq!(live.model.prefs.preset_groups, Some(vec!["scan".to_string()]));
        live.model.new_preset();
        let sheet = live.model.preset_sheet.as_ref().unwrap();
        assert_eq!(sheet.groups.iter().filter(|g| g.tick() == Tick::On).map(|g| g.section).collect::<Vec<_>>(), [Section::Scan]);
    }

    /// The entries of the New Preset sheet's rows for the settings as they
    /// are, and the file saved with everything ticked.
    fn rows_and_file(live: &mut Live) -> (Vec<String>, String) {
        let mut entries = vec![];
        let text = live.export_with(|sheet| {
            // A choice with everything else and no ticks leaves out each row.
            sheet.set_all(false);
            for section in [Section::Lab, Section::Scan, Section::WhiteBalance, Section::Prep, Section::Vignette] {
                sheet.toggle_rest(section);
            }
            let selection = sheet.command()["selection"].clone();
            for group in selection.as_object().unwrap().values() {
                entries.extend(group["except"].as_array().into_iter().flatten().map(|e| e.as_str().unwrap().to_owned()));
            }
            sheet.set_all(true);
        });
        (entries, text)
    }

    /// A value other than `value`, that the setting at `path` can hold.
    fn another(path: &str, value: &Value) -> Value {
        match value {
            Value::Bool(on) => json!(!on),
            Value::Number(n) => n.as_i64().map_or_else(|| json!(n.as_f64().unwrap() + 0.25), |n| json!(n + 1)),
            Value::String(_) => json!(match path {
                "io.raw_white_balance.mode" => "custom",
                "camera.auto_exposure_method" => "matrix",
                "camera.color_filter" => "hoya_y2",
                "camera.diffusion_filter.filter_family" | "enlarger.diffusion_filter.filter_family" => "cinebloom",
                "enlarger.illuminant" => "D65",
                "lab_scan.scanner" => "noritsu",
                "lab_scan.auto" => "color",
                "io.input_gamut_compress.algorithm" => "off",
                "io.input_gamut_compress.boundary" => "locus",
                "io.input_gamut_compress.center" => "reference",
                "io.output_gamut_compress.algorithm" => "aces_rgc",
                "settings.rgb_to_raw_method" => "mallett2019",
                _ => panic!("{path}: name another value"),
            }),
            // Unset, and the film has no value of its own.
            Value::Null => match path {
                "lab_scan.tuning.sat_in_film" => json!(false),
                _ if path.ends_with("_tint") => json!([0.1, 0.0, -0.1]),
                _ if path.starts_with("lab_scan.") => json!(0.5),
                _ if path.ends_with("development_time") => json!(9.25),
                _ => panic!("{path}: name a value"),
            },
            _ => panic!("{path}: {value}"),
        }
    }

    /// Every setting applying a preset can change, changed on its own:
    /// whenever the file saved with everything ticked changes, the sheet has a
    /// row for it, and it has none that saves nothing. Those no file holds
    /// aren't in the engine's groups, and get no row.
    #[test]
    fn every_setting_a_preset_saves_has_a_row() {
        let Some(mut live) = live("rows") else { return };
        let catalog = live.model.catalog.clone();
        let fresh = live.model.state.clone();
        let under = |path: &str, prefix: &str| path.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
        let photographs = [
            // No lab scanner and no vignette, then both.
            ("kodak_portra_400", vec![]),
            ("kodak_portra_400", vec![("lab_scan.active", json!(true)), ("vignette.amount", json!(-30.0))]),
            ("ilford_hp5_plus", vec![("lab_scan.active", json!(true))]),
            ("kodak_portra_400", vec![(crate::negative::ROUTE_PATH, json!(crate::negative::ROUTE))]),
        ];
        // The groups' settings, and whatever else a preset doesn't keep.
        let mut settings: Vec<(String, bool)> = catalog["preset_groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|group| group["paths"].as_array().unwrap().iter().map(|p| (p.as_str().unwrap().to_owned(), group["id"] == "paper")))
            .collect();
        let grouped = settings.len();
        let kept = catalog["preset_kept"].as_array().unwrap();
        let mut objects = vec![(String::new(), &catalog["defaults"])];
        while let Some((path, value)) = objects.pop() {
            if let Some(fields) = value.as_object() {
                let join = |key: &str| if path.is_empty() { key.to_owned() } else { format!("{path}.{key}") };
                objects.extend(fields.iter().map(|(key, value)| (join(key), value)));
            } else if !kept.iter().any(|kept| under(&path, kept.as_str().unwrap())) && !settings.iter().any(|(p, _)| *p == path) {
                settings.push((path, false));
            }
        }
        assert!(settings.len() > grouped, "no setting outside the groups is checked");
        let (mut checked, mut unseen, mut nothing) = (0, vec![], vec![]);
        for (film, base) in photographs {
            live.model.state = fresh.clone();
            live.model.choose_film(film);
            for (path, value) in &base {
                json::set(&mut live.model.state.params, path, value.clone());
            }
            let start = live.model.state.clone();
            let (_, plain) = rows_and_file(&mut live);
            let own = catalog["profiles"].as_array().unwrap().iter().find(|p| p["paper"] == false && p["id"] == film).unwrap();
            for (path, paper) in &settings {
                let (path, paper) = (path.as_str(), *paper);
                let mut current = start.value(path).clone();
                if let Some((module, field)) = path.strip_prefix("film_render.").and_then(|p| p.split_once('.'))
                    && current.is_null()
                {
                    current = own[module][field].clone();
                }
                // Each element of an array on its own.
                let changes: Vec<(String, Value)> = match current.as_array() {
                    Some(items) => (0..items.len())
                        .map(|i| {
                            let mut items = items.clone();
                            items[i] = another(path, &items[i]);
                            (format!("{path}.{i}"), Value::Array(items))
                        })
                        .collect(),
                    None => vec![(path.to_owned(), another(path, &current))],
                };
                for (changed, value) in changes {
                    live.model.state = start.clone();
                    json::set(&mut live.model.state.params, path, value);
                    let (entries, text) = rows_and_file(&mut live);
                    // The film and paper group has its two rows always.
                    let listed = paper || entries.iter().any(|e| under(&changed, e) || under(e, &changed));
                    let case = format!("{changed} on {film} with {base:?}");
                    if text != plain && !listed {
                        unseen.push(case);
                    } else if text == plain && listed && !paper {
                        nothing.push(case);
                    }
                    checked += 1;
                }
            }
        }
        assert!(unseen.is_empty(), "saved without a row: {unseen:#?}");
        assert!(nothing.is_empty(), "a row that saves nothing: {nothing:#?}");
        assert!(checked > 700, "{checked} changes");
    }

    /// A whole preset writes the stocks' grain, DIR, halation and development
    /// values out as numbers: they aren't changes. Another time than the
    /// stock's own is one.
    #[test]
    fn a_stock_s_own_values_written_out_have_no_row() {
        let Some(mut live) = live("own-values") else { return };
        let fresh = live.model.state.clone();
        let development = [crate::edits::FILM_DEVELOPMENT, crate::edits::PRINT_DEVELOPMENT];
        // The film, its paper, and another time of each family they have.
        for (film, paper, others) in [
            ("kodak_portra_400", "kodak_portra_endura", [None, None]),
            ("ilford_hp5_plus", "ilford_mgrc_deluxe_grade2", [Some(9.5), None]),
            ("kodak_doublex", "kodak_2302", [Some(5.0), Some(7.0)]),
        ] {
            live.model.state = fresh.clone();
            live.model.choose_film(film);
            live.model.state.paper = paper.into();
            let state = &live.model.state;
            let command = json!({"command": "preset_export", "film": state.film, "paper": state.paper, "params": state.params});
            let whole = ask(&live.engine, command).unwrap();
            live.apply("Whole", whole["text"].as_str().unwrap()).unwrap();
            assert!(!live.model.value("film_render.dir_couplers.gamma_samelayer_rgb").is_null());
            let written = development.map(|path| live.model.value(path).as_f64());
            assert_eq!(written.map(|time| time.is_some()), others.map(|time| time.is_some()), "{film}: {written:?}");
            let (entries, _) = rows_and_file(&mut live);
            assert_eq!(entries, Vec::<String>::new(), "{film}");

            let start = live.model.state.clone();
            for (path, time) in development.into_iter().zip(others) {
                let Some(time) = time else { continue };
                live.model.state = start.clone();
                json::set(&mut live.model.state.params, path, json!(time));
                let (entries, text) = rows_and_file(&mut live);
                assert_eq!(entries, [path], "{film}");
                let file: Value = serde_json::from_str(&text.replace("Infinity", "null")).unwrap();
                let section = if path == crate::edits::FILM_DEVELOPMENT { "film_chemistry" } else { "chemistry" };
                assert_eq!(file[section]["development_time"], time, "{film}");
            }
        }
    }

    /// The vignette's rows show from the weight the engine renders it at, its
    /// amount's too, however little it is.
    #[test]
    fn a_vignette_has_rows_from_the_weight_that_renders() {
        let Some(mut live) = live("weak-vignette") else { return };
        let start = live.model.state.clone();
        for (amount, rows) in [
            (5e-7, vec![]),
            (f64::from(1e-6_f32), vec!["vignette.amount", "vignette.midpoint"]),
            (1e-6, vec!["vignette.amount", "vignette.midpoint"]),
        ] {
            live.model.state = start.clone();
            json::set(&mut live.model.state.params, "vignette.amount", json!(amount));
            json::set(&mut live.model.state.params, "vignette.midpoint", json!(10.0));
            let (mut entries, _) = rows_and_file(&mut live);
            entries.sort();
            assert_eq!(entries, rows, "{amount}");
        }
    }

    #[test]
    fn a_saved_white_balance_has_a_row_on_a_photograph_that_isnt_a_raw() {
        let Some(mut live) = live("white-balance") else { return };
        live.apply("Double-X", DOUBLE_X).unwrap();
        assert!(!live.model.is_raw);
        // Python's JSON writes an open Langmuir knee as Infinity.
        let saved = |text: String| serde_json::from_str::<Value>(&text.replace("Infinity", "null")).unwrap()["load_raw"]["white_balance"].clone();
        assert_eq!(saved(live.export_with(|_| {})), "daylight");
        live.model.cancel_preset_sheet();
        live.model.new_preset();
        let sheet = live.model.preset_sheet.as_ref().unwrap();
        let group = sheet.groups.iter().find(|g| g.section == Section::WhiteBalance).unwrap();
        let rows: Vec<_> = group.rows.iter().map(|r| (r.title.as_str(), r.value.as_str(), r.ticked)).collect();
        assert_eq!(rows, [("White balance", "Daylight", true)]);
        // Unticked, "Everything else" doesn't bring it back.
        assert_eq!(saved(live.export_with(|sheet| sheet.toggle_row(Section::WhiteBalance, 0))), "as_shot");
    }

    #[test]
    fn a_film_change_after_a_preset_brings_back_the_films_own_presets() {
        let Some(mut live) = live("films") else { return };
        let stock_paths: Vec<String> = state::DIR_HALATION_STOCK_PATHS
            .iter()
            .map(|p| p.to_string())
            .chain(state::GRAIN_STOCK_FIELDS.iter().map(|f| format!("film_render.grain.{f}")))
            .collect();
        let explicit = r#"{"simulation": {"film_stock": "kodak_portra_400", "print_paper": "kodak_portra_endura"},
            "couplers": {"gamma_samelayer_rgb": [0.5, 0.5, 0.25]}, "halation": {"strength": [0.1, 0.02, 0.0]}}"#;
        // Film A, a preset with explicit DIR and halation values, film B, film A.
        live.model.choose_film("kodak_portra_400");
        live.apply("Explicit", explicit).unwrap();
        let applied = live.model.state.clone();
        assert!(!applied.value("film_render.dir_couplers.gamma_samelayer_rgb").is_null());
        live.model.choose_film("kodak_gold_200");
        live.model.choose_film("kodak_portra_400");
        for path in &stock_paths {
            assert!(live.model.state.value(path).is_null(), "{path} kept the preset's value");
        }
        // Undo goes back through B to the preset's values.
        live.model.perform_undo();
        live.model.perform_undo();
        assert_eq!(live.model.state, applied);
    }

    #[test]
    fn a_session_saved_after_applying_restores_the_same_params() {
        let Some(mut live) = live("session") else { return };
        live.apply("Double-X", DOUBLE_X).unwrap();
        let photo = live.folder.join("photo.png");
        std::fs::create_dir_all(&live.folder).unwrap();
        std::fs::write(&photo, b"x").unwrap();
        let session = EditorSession { schema: EditorSession::SCHEMA, source: photo, state: live.model.state.clone(), inspector_visible: true, fit_image: true, library: false };
        let store = crate::session::SessionStore { file: live.folder.join("session.json") };
        store.save(&session).unwrap();
        let loaded = store.load().unwrap().unwrap();
        let restored = json::restoring(&live.model.defaults, &loaded.state.params, &live.model.nullable_paths);
        assert!(json::same(&restored, &live.model.state.params));
        assert_eq!(loaded.state.film, "kodak_doublex");
    }

    #[test]
    fn a_saved_preset_joins_the_list_and_reads_back() {
        let Some(mut live) = live("new") else { return };
        live.apply("Double-X", DOUBLE_X).unwrap();
        live.model.preset_library.add(DOUBLE_X.as_bytes(), "Double-X").unwrap();
        live.model.refresh_presets();
        let text = live.export();
        let name = presets::name::from_file_name(&live.model.film_name());
        live.model.preset_exported(name.clone(), Ok((0, json!({"text": text}))));
        let saved = live.model.presets.last().cloned().unwrap();
        assert_eq!(saved.name(), name);
        assert_eq!(live.model.preset_added.as_ref(), Some(&saved.path));
        assert_eq!(live.model.status, format!("Saved “{name}”"));
        // It reads back as the same stocks.
        let check = ask(&live.engine, json!({"command": "preset_import", "text": presets::text(&std::fs::read(&saved.path).unwrap()).unwrap()})).unwrap();
        assert_eq!((check["film"].as_str(), check["paper"].as_str()), (Some("kodak_doublex"), Some("kodak_2302")));
        let model = &mut live.model;
        model.rename_preset(&saved, "Mine");
        // Dragging the last row to the top is remembered.
        let order = vec![model.presets[1].clone(), model.presets[0].clone()];
        model.move_presets(order);
        assert_eq!(model.presets.iter().map(PresetFile::name).collect::<Vec<_>>(), ["Mine", "Double-X"]);
        let reread = presets::Library::new(live.folder.clone()).list().unwrap();
        assert_eq!(reread.iter().map(PresetFile::name).collect::<Vec<_>>(), ["Mine", "Double-X"]);
    }

    #[test]
    fn files_the_engine_refuses_are_listed_with_the_reason() {
        let Some(mut live) = live("refused") else { return };
        let exotic = live.model.preset_library.add(br#"{"output_gamut_compress": {"algorithm": "jzazbz"}}"#, "Exotic").unwrap();
        live.model.refresh_presets();
        let text = presets::text(&std::fs::read(&exotic.path).unwrap()).unwrap();
        let result = ask(&live.engine, json!({"command": "preset_import", "text": text}));
        live.model.preset_checked(exotic.clone(), text, result.map(|v| (0, v)));
        match live.model.preset_status.get(&exotic) {
            Some(PresetStatus::Invalid(reason)) => assert!(reason.contains("jzazbz"), "{reason}"),
            other => panic!("accepted: {other:?}"),
        }
        // Importing refuses a file the same way and copies nothing.
        let outside = live.folder.with_extension("refused.json");
        std::fs::write(&outside, br#"{"simulation": {"film_stock": "kodak_unknown"}}"#).unwrap();
        let text = presets::text(&std::fs::read(&outside).unwrap()).unwrap();
        let result = ask(&live.engine, json!({"command": "preset_import", "text": text}));
        let job = PresetImport { sources: VecDeque::new(), position: None, added: vec![], failures: vec![] };
        live.model.engine = None;
        let label = file_name(&outside);
        live.model.import_checked(job, label, "Refused".into(), text.into_bytes(), result.map(|v| (0, v)));
        let _ = std::fs::remove_file(&outside);
        let (message, reasons) = live.model.notice.take().unwrap_or_default();
        assert_eq!(message, "No presets were imported.");
        assert!(reasons.contains(".refused.json: ") && reasons.contains("kodak_unknown"), "{reasons}");
        assert_eq!(live.model.presets.len(), 1);
    }

    #[test]
    fn every_test_preset_imports_and_applies_and_exports_again() {
        let Some(mut live) = live("all") else { return };
        let mut files: Vec<PathBuf> = vec![];
        let shared = std::env::var_os("NEGS_PRESETS_TEST_DIR")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("negs-presets-test")));
        if let Some(Ok(entries)) = shared.map(std::fs::read_dir) {
            files.extend(entries.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")));
        }
        files.push(live.engine.paths.data.join("presets").join("spektrafilm-gui-default-28bf883.json"));
        eprintln!("{} preset files", files.len());
        // The photograph's own settings survive every one.
        live.model.set("io.rotate_cw", json!(3));
        live.model.set("post.saturation", json!(-40));
        for file in &files {
            let text = presets::text(&std::fs::read(file).unwrap()).unwrap();
            let name = file.file_stem().unwrap().to_string_lossy().into_owned();
            live.apply(&name, &text).unwrap_or_else(|e| panic!("{}: {e:#}", file.display()));
            assert_eq!(json::number(live.model.value("io.rotate_cw")), 3.0, "{name}");
            assert_eq!(json::number(live.model.value("post.saturation")), -40.0, "{name}");
            // Saved again by New Preset, it applies to the same settings.
            let (film, paper, params) = (live.model.state.film.clone(), live.model.state.paper.clone(), live.model.state.params.clone());
            let again = live.export();
            live.model.set("camera.exposure_compensation_ev", json!(2.75));
            live.apply("again", &again).unwrap();
            assert_eq!((&live.model.state.film, &live.model.state.paper), (&film, &paper), "{name}");
            let ev = |p: &Value| json::number(json::get(p, "camera.exposure_compensation_ev"));
            assert_eq!(ev(&live.model.state.params), ev(&params), "{name}");
        }
    }

    /// Matches a photograph the way `reconcile_brightness_match` does, through
    /// the helper: develop it, make the reference, solve, and hand the answer
    /// to the model.
    fn match_through_the_helper(live: &mut Live, path: &Path, raw: bool) -> Value {
        let model = &mut live.model;
        model.is_raw = raw;
        model.set_matches_brightness(false);
        model.set_matches_brightness(true);
        let preview = live.folder.join("preview.rgba");
        std::fs::create_dir_all(&live.folder).unwrap();
        let state = model.render_state();
        let rendered = ask(&live.engine, json!({"command": "render", "input": path, "source_generation": model.source_generation,
            "film": state.film, "paper": state.paper, "params": state.params, "limit_preview": true, "preview_path": preview})).unwrap();
        let size = (json::number(&rendered["source_width"]) as u32, json::number(&rendered["source_height"]) as u32);
        let png = if raw { crate::brightness::camera_reference(path, size) } else { crate::brightness::file_reference(path, size) }.unwrap();
        let reference = image::load_from_memory(&png).unwrap();
        assert!(reference.width().max(reference.height()) <= 512);
        assert!(crate::brightness::same_shape(reference.width() as f64 / reference.height() as f64, size.0 as f64 / size.1 as f64));
        let file = live.folder.join("reference.png");
        std::fs::write(&file, png).unwrap();
        let mut params = state.params.clone();
        json::set(&mut params, "prep", json::get(&model.defaults, "prep").clone());
        let inputs = state::match_inputs(&model.state);
        let reply = ask(&live.engine, json!({"command": "place_exposure", "input": path, "source_generation": model.source_generation,
            "film": state.film, "paper": state.paper, "params": params, "reference_path": file}));
        let id = model.match_request.load(std::sync::atomic::Ordering::Relaxed);
        let generation = model.source_generation;
        model.matching_brightness = true;
        model.brightness_solved(id, generation, inputs, reply);
        assert!(!model.brightness_match_pending(), "{:?}", model.brightness_match_note());
        let ev = model.state.brightness_match.as_ref().and_then(|m| m.ev).unwrap();
        assert!((json::number(model.value(state::PREP_EXPOSURE)) - ev).abs() < 1e-9 && model.exposure_offset().abs() < 1e-9);
        json!(ev)
    }

    /// Optional: a real RAW (`NEGS_TEST_RAW`) is matched to its camera's
    /// preview; docs/card.jpg to itself (in a checkout: release source
    /// archives, which Arch's check() builds from, leave docs/ out).
    #[test]
    fn photographs_are_matched_through_the_helper() {
        let Some(mut live) = live("brightness") else { return };
        let card = live.engine.paths.data.parent().unwrap().join("docs").join("card.jpg");
        if card.is_file() {
            let ev = match_through_the_helper(&mut live, &card, false);
            eprintln!("card.jpg matched at {ev} EV: {:?}", live.model.brightness_match_note());
            assert!(live.model.brightness_match_note().unwrap().contains("match the original"));
        } else {
            eprintln!("skipped card.jpg: not in this source tree");
        }
        let Some(raw) = std::env::var_os("NEGS_TEST_RAW").map(PathBuf::from) else {
            eprintln!("skipped the RAW: set NEGS_TEST_RAW");
            return;
        };
        let ev = match_through_the_helper(&mut live, &raw, true);
        eprintln!("{} matched at {ev} EV: {:?}", raw.display(), live.model.brightness_match_note());
        assert!(live.model.brightness_match_note().unwrap().contains("match the camera"));
    }

    /// The tone graph through the real helper: one curve request at a time,
    /// edits meanwhile ask again on its answer, and the prediction from the
    /// last curve matches the helper's own for a new print exposure.
    #[test]
    fn tone_curves_are_asked_one_at_a_time_and_predicted_between() {
        let Some(mut live) = live("tone") else { return };
        let model = &mut live.model;
        assert_eq!(model.catalog["capabilities"]["tone_curve"], json!(true), "the helper predates the tone graph");
        // Hidden: nothing asked.
        model.set(tone_graph::PRINT_EXPOSURE, json!(1.0));
        assert!(!model.tone_curve_pending);
        model.show_tone_graph(true);
        assert!(model.tone_curve_pending);
        let (first, controls) = (model.tone_request(), model.tone_controls());
        // Edits while it's computed don't ask again yet.
        model.set(tone_graph::PRINT_EXPOSURE, json!(2.0));
        assert!(model.tone_curve_stale);

        let mut command = first.clone();
        command["command"] = json!("tone_curve");
        command["count"] = json!(tone_graph::POINTS);
        let reply = ask(&live.engine, command).unwrap();
        let model = &mut live.model;
        model.tone_curve_arrived(first.clone(), controls, Ok((0, reply)));
        let curve = model.tone_curve.clone().unwrap();
        assert!(json::same(&curve.request, &first));
        // It stands in for print exposure 2 while that curve is asked for.
        assert!(model.tone_curve_current());
        assert!(model.tone_curve_pending && !model.tone_curve_stale);
        // A failed answer keeps the last curve.
        model.tone_curve_arrived(model.tone_request(), model.tone_controls(), Err(anyhow!("helper stopped")));
        assert_eq!(model.tone_curve.as_ref(), Some(&curve));
        assert!(!model.tone_curve_pending);

        let display = curve.predicted(model.tone_controls());
        let mut command = model.tone_request();
        command["command"] = json!("tone_curve");
        command["count"] = json!(tone_graph::POINTS);
        let exact = Curve::parse(&ask(&live.engine, command).unwrap(), Value::Null, live.model.tone_controls()).unwrap();
        // Over the stops the graph shows, where the shifted paper exposure is
        // one the last curve reached: beyond it (the deepest shadows, where
        // the paper's exposure flattens) the prediction holds the last value.
        let paper = curve.paper.as_ref().unwrap();
        let shift = 2f64.log10();
        let reached = |c: usize, i: usize| (paper[c][paper[c].len() - 1]..=paper[c][0]).contains(&(paper[c][i] + shift));
        let shown: Vec<(usize, usize)> = (0..3)
            .flat_map(|c| (0..exact.stops.len()).map(move |i| (c, i)))
            .filter(|&(c, i)| (tone_graph::SHOWN.0..=tone_graph::SHOWN.1).contains(&exact.stops[i]) && reached(c, i))
            .collect();
        assert!(shown.len() > 300);
        let worst = shown.iter().map(|&(c, i)| (display.rgb[c][i] - exact.rgb[c][i]).abs()).fold(0.0, f64::max);
        assert!(worst < 0.002, "predicted vs helper: {worst}");
        let (_, middle, _) = exact.predicted(exact.controls).handles(None).unwrap();
        assert!((display.handles(None).unwrap().1 - middle).abs() < 0.05);

        // Another paper: the old curve no longer stands in.
        let model = &mut live.model;
        let other = model.papers().into_iter().map(|s| s.id.clone()).find(|id| *id != model.state.paper).unwrap();
        model.choose_paper(&other);
        assert!(!model.tone_curve_current());
    }

    #[test]
    fn preview_color_recalibration_clears_tiles_and_drops_stale_inflight_arrivals() {
        let mut model = Model::new(Preferences::default());
        model.prefs.previews = true;
        let p3_colorants = [[0.5151, 0.2920, 0.1571], [0.2412, 0.6922, 0.0666], [-0.0011, 0.0419, 0.7841]];
        let make_transform = |gamma: f64| {
            let profile = crate::icc::MatrixProfile {
                colorants: p3_colorants,
                curves: [0, 1, 2].map(|_| crate::icc::Curve::Gamma(gamma)),
            };
            Arc::new(profile.transform(Path::new("Monitor.icc")).unwrap())
        };
        let target = previews::Target::Stock { id: "kodak_portra_400".into(), paper: false };
        let key = previews::Key { generation: model.source_generation, request: "req".into() };
        let bmp = || Ok(previews::Bitmap { bgra: vec![0; 16], width: 2, height: 2, source: None });

        model.set_preview_color(Some(make_transform(2.2)));
        let epoch_v1 = model.previews.color_epoch;
        model.thumbnail_finished(target.clone(), key.clone(), epoch_v1, bmp());
        assert!(model.previews.thumb(&target).and_then(|t| t.image.as_ref()).is_some());

        // Same mapping under same path: keeps cached tiles and epoch.
        model.set_preview_color(Some(make_transform(2.2)));
        assert_eq!(model.previews.color_epoch, epoch_v1);
        assert!(model.previews.thumb(&target).and_then(|t| t.image.as_ref()).is_some());

        // Recalibrated under the exact same path ("Monitor.icc"): clears tiles and bumps epoch.
        model.set_preview_color(Some(make_transform(2.4)));
        assert_ne!(model.previews.color_epoch, epoch_v1);
        assert!(model.previews.thumb(&target).is_none());

        // An in-flight tile rendered with the old epoch is dropped on arrival.
        model.thumbnail_finished(target.clone(), key.clone(), epoch_v1, bmp());
        assert!(model.previews.thumb(&target).is_none());

        // A tile rendered with the current epoch is accepted.
        let epoch_v2 = model.previews.color_epoch;
        model.thumbnail_finished(target.clone(), key, epoch_v2, bmp());
        assert!(model.previews.thumb(&target).and_then(|t| t.image.as_ref()).is_some());
    }
}
