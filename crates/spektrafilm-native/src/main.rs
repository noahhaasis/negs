//! Private, serial JSON-lines protocol for the native macOS client.
//! stdout is protocol-only; diagnostics go to stderr. EOF releases all caches.
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use spektrafilm_core::{
    flat_field,
    dodge_burn::{Adjustment, DodgeBurn},
    heal::{self, Healed, Repair},
    image_size,
    params::{LabAutoBalance, RuntimeParams},
    pipeline::Pipeline,
    post::{PostParams, PostProcess},
    preset_selection::Selection,
    presets,
    preview::*,
    profile,
};
use spektrafilm_gpu::ComputeBackend;
use spektrafilm_io::{
    border::{BorderOptions, BorderStyle, add_border, extend_for_instagram},
    crop::Crop,
    encoding::Encoding,
    resize::{self, Fit},
    vignette::{self, VignetteParams},
};
use spektrafilm_core::stages::scanning::convert_output;
use spektrafilm_math::{colorspace::RgbColourspace, image::ImageBuf};
use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    time::Instant,
};

mod pipelines;

/// EditorModel.readPreview rejects larger preview buffers.
const DISPLAY_MAX_DIM: usize = 8192;

#[derive(Deserialize)]
struct Request {
    id: u64,
    /// With a decode alone, `place_exposure` or `render`: from a RAW's quick
    /// first view (`spektrafilm_io::load_first_view`) unless the session
    /// holds its whole develop already. Shown until that one is there and
    /// never kept: anything asked without this reads the photograph itself,
    /// and Save has no output of it. An error where it would save nothing.
    #[serde(default)]
    first_view: bool,
    /// With `first_view`: also starts decoding the photograph itself, beside
    /// the first view, for the request after it that needs it.
    #[serde(default)]
    whole_beside: bool,
    #[serde(flatten)]
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
enum Command {
    /// The enlarger M/Y filter shifts that print a mid-grey neutral with
    /// these settings (upstream's print balance); image-independent.
    BalancePrint {
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
    },
    Catalog,
    ExportLut {
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        size: u32,
        output: PathBuf,
    },
    /// Unprocessed, identically framed source for the Windows original view.
    /// This does not replace the retained film render used by Save.
    /// A preset file's text (Python spektrafilm's GUI state) as the stocks
    /// and params to apply over `params`, which keeps what a preset doesn't
    /// carry (see `spektrafilm_core::presets::KEPT`). Without `params`, over
    /// the defaults: enough to check a file. `film` and `paper` are the
    /// photograph's, which a preset that leaves one out keeps
    /// (`presets::apply_on`). The answer also says what the file includes
    /// (`includes`, null for a file that holds everything), its `border` (or
    /// null), whether it carries Prep sliders (`prep`) and the params paths
    /// it overwrites (`takes`).
    PresetImport {
        text: String,
        #[serde(default)]
        params: Option<Box<RuntimeParams>>,
        #[serde(default)]
        film: Option<String>,
        #[serde(default)]
        paper: Option<String>,
    },
    /// The settings as a preset file's text: all of them, or those
    /// `selection` names (`spektrafilm_core::preset_selection`), with
    /// `border` when there is one.
    PresetExport {
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        #[serde(default)]
        selection: Option<Value>,
        #[serde(default)]
        border: Option<Value>,
    },
    Original {
        input: PathBuf,
        params: Box<RuntimeParams>,
        limit_preview: bool,
        preview_path: PathBuf,
        /// Optional pixel cap for bounded preview decoding (`limit_preview: true`).
        #[serde(default)]
        max_source_pixels: Option<usize>,
    },
    /// The colour space a RAW's camera preview says it's in, for the Mac's
    /// Match camera brightness reference (`spektrafilm_io::brightness::
    /// preview_colour_space`): "srgb", "adobe_rgb", "other" or null.
    PreviewColourSpace {
        input: PathBuf,
    },
    /// A colour-managed camera/original reference for clients without a
    /// native colour-managed extractor. Independent of retained render state.
    BrightnessReference {
        input: PathBuf,
        reference_path: PathBuf,
        expected_width: u32,
        expected_height: u32,
    },
    /// Fit the graded exposure to an embedded camera-preview reference without
    /// replacing the current render or changing the decoded source.
    PlaceExposure {
        input: PathBuf,
        source_generation: u64,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        reference_path: PathBuf,
    },
    Render {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        limit_preview: bool,
        /// Optional RGBA8 display buffer path; omit on export renders that are
        /// only followed by `save` to skip writing an unused preview file.
        #[serde(default)]
        preview_path: Option<PathBuf>,
        /// While a slider moves: render at this fraction of the photograph's
        /// size (the canvas resolution), a preview that is never saved.
        #[serde(default)]
        interactive_scale: Option<f32>,
        /// Without an `interactive_scale`: a frame with this long side when
        /// that is much less to develop than the whole photograph
        /// (`screen_scale`), which the reply says as `screen_frame`. A
        /// photograph's first frame, and one developed before it's opened.
        #[serde(default)]
        screen_side: Option<u32>,
        /// The crop, sent with an Image Size target only: the target describes
        /// the cropped photograph, so its extent sets the working size. The
        /// render itself is never cropped.
        #[serde(default)]
        crop: Option<Crop>,
        /// Optional source pixel cap for bounded preview decoding when
        /// `limit_preview` is true (ignored for full-resolution exports).
        #[serde(default)]
        max_source_pixels: Option<usize>,
        /// Whether to retain the float `f32` scan in `Session.output` (for
        /// `save` or post-only reuse). When `false` with `limit_preview: true`,
        /// sRGB renders read back compact 4 B/px RGBA8 directly from the GPU.
        #[serde(default)]
        retain_output: Option<bool>,
        /// Dust and hairs covered with clean patches, in the order they were
        /// made (`spektrafilm_core::heal`).
        #[serde(default)]
        repairs: Vec<Repair>,
        /// Parts of the print dodged or burned (`spektrafilm_core::dodge_burn`).
        #[serde(default)]
        dodge_burn: Vec<Adjustment>,
    },
    /// A small render of the current source with another film/paper or a
    /// preset, for the stock and preset previews. Independent of the main render: it never replaces the
    /// retained output (Save) nor the cached main pipeline.
    Thumbnail {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        /// The thumbnail's long edge in pixels.
        long_side: u32,
        preview_path: PathBuf,
        /// The photograph's crop. The whole frame is developed, as for the
        /// main preview, then cut, so grain and halation keep their scale.
        #[serde(default)]
        crop: Option<Crop>,
        /// A preset file's text, applied over `film`, `paper` and `params` as
        /// `preset_import` applies it.
        #[serde(default)]
        preset: Option<String>,
        /// Read a RAW only as large as this thumbnail needs, where the decoder
        /// can, instead of the whole sensor: far quicker, with the same colours.
        /// The source it leaves is decoded again for anything larger.
        #[serde(default)]
        reduced_decode: bool,
        /// Only decode, as this thumbnail would, and leave what its develop
        /// leaves for a `place_exposure` after: no develop, no preview.
        #[serde(default)]
        decode_only: bool,
        /// Also read `preview_colour_space`'s answer for `input`, while it
        /// decodes, as "preview_colour_space".
        #[serde(default)]
        preview_colour_space: bool,
        /// A negative's tile for another film it could be read as: its
        /// base is found and it's printed as Auto prints it first, as
        /// choosing it does (`negative_base`).
        #[serde(default)]
        read_negative: Option<ReadNegative>,
        /// A negative's tile for another paper: printed as Auto prints it
        /// there (`negative_auto`, metered inside `bounds`), as choosing
        /// that paper does. A preset's tile on a negative with another
        /// paper is printed so whether or not this is sent.
        #[serde(default)]
        auto_negative: Option<AutoNegative>,
        /// Dust and hairs covered with clean patches, in the order they were
        /// made (`spektrafilm_core::heal`).
        #[serde(default)]
        repairs: Vec<Repair>,
        /// Parts of the print dodged or burned (`spektrafilm_core::dodge_burn`).
        #[serde(default)]
        dodge_burn: Vec<Adjustment>,
    },
    /// A scanned colour negative's film base (convert-film route): found
    /// in the clear film, or read at `point` (fractions of the whole,
    /// uncropped photograph), then the frame printed as `negative_auto`
    /// prints it, whatever the enlarger settings were
    /// (`negative::read_and_print`). `print_exposure` is null when there was
    /// no picture to meter.
    NegativeBase {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        #[serde(default)]
        point: Option<[f64; 2]>,
    },
    /// Whether the photograph looks like a scan of a colour negative read as
    /// `film` (`negative::looks_negative`, after finding its base), whatever
    /// its route: where the app places "Your negative". Read from the
    /// decoded source the session holds for the photograph's own white
    /// balance, lens correction and interpretation; no print balance.
    NegativeCheck {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        film: String,
        params: Box<RuntimeParams>,
    },
    /// A minilab's auto print of the negative: the enlarger's magenta,
    /// yellow and print exposure for this frame (`negative::auto_print`),
    /// metered inside `bounds` (the picture: left, top, right, bottom as
    /// fractions of the whole, uncropped photograph; without them the
    /// frame less a border).
    NegativeAuto {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        #[serde(default)]
        bounds: Option<[f64; 4]>,
    },
    /// Measures 3-band neutral-axis crossover on this negative using the
    /// caller's settled base and exposure (`negative::measure_cast`): used by
    /// roll frames that inherit the reference frame's base and EXIF exposure.
    NegativeCast {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        #[serde(default)]
        bounds: Option<[f64; 4]>,
    },
    /// The print exposure alone for this frame, metered as `negative_auto`
    /// meters it, keeping the enlarger's filtration
    /// (`negative::meter_print_exposure`): a darkroom roll shares its
    /// filtration and each frame gets its own exposure.
    NegativeMeter {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        #[serde(default)]
        bounds: Option<[f64; 4]>,
    },
    /// The magenta and yellow that print `point` (fractions of the whole
    /// photograph) neutral (`negative::neutral_print`).
    NegativeNeutral {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        point: [f64; 2],
    },
    /// Where a new repair could copy from, best first
    /// (`spektrafilm_core::heal::find_sources`): the app keeps one with the
    /// repair, and steps through the others for "Another source".
    HealSources {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        params: Box<RuntimeParams>,
        /// The repairs made before this one: it may copy from them.
        #[serde(default)]
        repairs: Vec<Repair>,
        /// The brush's path and radius, as a repair's.
        points: Vec<[f64; 2]>,
        radius: f64,
    },
    /// Evaluates a downsampled stops map (`width * height` little-endian `f32`
    /// values written to `output_path`) for Show mask when any adjustment uses
    /// `edges: true`, reusing the session's cached pre-Prep edge guide and
    /// guided-filter coefficients.
    DodgeBurnMask {
        input: PathBuf,
        #[serde(default)]
        source_generation: u64,
        params: Box<RuntimeParams>,
        #[serde(default)]
        repairs: Vec<Repair>,
        dodge_burn: Vec<Adjustment>,
        #[serde(default = "default_mask_long_side")]
        long_side: u32,
        output_path: PathBuf,
    },
    /// Frees the thumbnails' caches (the previews were turned off).
    ReleaseThumbnails,
    /// Extracts a rendered-grain loupe crop and real grain statistics from the
    /// rendered RGBA8 preview buffer using `spektrafilm_math::grain_loupe`.
    GrainLoupe {
        preview_path: PathBuf,
        width: u32,
        height: u32,
        x: f64,
        y: f64,
        zoom: u32,
        mode: String,
        out_size: u32,
        film_format_mm: f64,
        #[serde(default)]
        crop: Option<Crop>,
        #[serde(default)]
        rotation: i32,
        #[serde(default)]
        flip: bool,
        output_path: PathBuf,
    },
    /// Frees the GPU's kept film sides (ticket 41): the editor closed or
    /// memory is short. Safe at any time; the next render just misses.
    ReleaseFilmCache,
    /// Reports process identity and resident memory watermarks (for benchmarks
    /// and Android Test Lab diagnostics).
    ProcessStats,
    /// The tone graph's curve: `count` greys through film → print → scan
    /// (`spektrafilm_core::tone_curve`). Image-independent.
    ToneCurve {
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        #[serde(default)]
        count: Option<usize>,
    },
    Save {
        render_id: u64,
        output: PathBuf,
        #[serde(default)]
        save_options: spektrafilm_io::save::SaveOptions,
        /// Match the displayed preview and CLI: adjust before interpolating a
        /// straightened crop. Older clients retain their existing save order.
        #[serde(default)]
        crop_after_post: bool,
        #[serde(default)]
        border: Option<BorderStyle>,
        #[serde(default)]
        border_options: BorderOptions,
        /// Extend the border to Instagram's 3:4.
        #[serde(default)]
        instagram: bool,
        #[serde(default)]
        crop: Option<Crop>,
        /// Clockwise quarter turns. The preview is never rotated, so turning
        /// the photograph doesn't need a new render.
        #[serde(default)]
        rotate_cw: i32,
        /// Mirrored left to right after the crop, before `rotate_cw`
        /// (`IoParams::flip`). The preview is never mirrored either.
        #[serde(default)]
        flip: bool,
        /// Resample the saved file to this edge, after the border.
        #[serde(default)]
        fit: Option<Fit>,
        /// Optional post-crop vignette override; defaults to the render's vignette.
        #[serde(default)]
        vignette: Option<VignetteParams>,
    },
    /// Memory-bounded tiled full-resolution export directly to disk.
    /// Keeps large RAWs compact in RAM and renders fixed-size padded tiles on
    /// GPU (with exact two-pass global grain USM sums) so mobile and low-VRAM
    /// devices export 24–60 MP photos without holding a full-frame f32 image.
    ExportTiled {
        input: PathBuf,
        film: String,
        paper: String,
        params: Box<RuntimeParams>,
        output: PathBuf,
        #[serde(default)]
        save_options: spektrafilm_io::save::SaveOptions,
        #[serde(default = "default_true")]
        crop_after_post: bool,
        #[serde(default)]
        border: Option<BorderStyle>,
        #[serde(default)]
        border_options: BorderOptions,
        #[serde(default)]
        instagram: bool,
        #[serde(default)]
        crop: Option<Crop>,
        #[serde(default)]
        rotate_cw: i32,
        #[serde(default)]
        flip: bool,
        #[serde(default)]
        fit: Option<Fit>,
        /// Target padded tile pixel count (defaults to ~2.4 MP on GPU, ~1.8 MP on CPU).
        #[serde(default)]
        target_tile_pixels: Option<u64>,
        /// Maximum per-tile overlap halo in pixels (defaults to 384).
        #[serde(default)]
        max_halo: Option<u32>,
        /// Emit streaming JSON-line progress updates on stdout before the final result.
        #[serde(default)]
        progress: bool,
        /// Optional sentinel file path; if it exists on disk, abort export cooperatively.
        #[serde(default)]
        cancel_path: Option<PathBuf>,
        /// Dust and hairs covered with clean patches, in the order they were
        /// made (`spektrafilm_core::heal`).
        #[serde(default)]
        repairs: Vec<Repair>,
        /// Parts of the print dodged or burned (`spektrafilm_core::dodge_burn`).
        #[serde(default)]
        dodge_burn: Vec<Adjustment>,
    },
    /// Procedurally render a 35mm film strip preview PNG for a stock and format.
    BorderPreview {
        film: String,
        /// "full" (3:2) or "half" (3:4).
        format: String,
        /// Target resolution in pixels per millimetre (e.g. 32.0 -> ~1216x1120).
        px_per_mm: f32,
        output: PathBuf,
    },
    /// Procedurally render a 120 film border mask PNG for a photo aspect and seed.
    FilmBorderPreview {
        width: u32,
        height: u32,
        #[serde(default)]
        seed: u32,
        output: PathBuf,
    },
}

fn default_true() -> bool {
    true
}

fn default_mask_long_side() -> u32 {
    512
}

/// The scale of a frame `side` on its long side, when it has at most half the
/// photograph's pixels and the photograph is large enough for that to save
/// time (the app's rules for a quick frame, ticket 28); else None, and the
/// photograph is developed whole.
fn screen_scale((width, height): (u32, u32), side: u32) -> Option<f32> {
    const MIN_PIXELS: f64 = 4.5e6;
    let scale = f64::from(side) / f64::from(width.max(height).max(1));
    (side > 0 && f64::from(width) * f64::from(height) >= MIN_PIXELS && scale * scale <= 0.5).then_some(scale as f32)
}

#[derive(Default)]
struct Session {
    source_generation: u64,
    /// The request being answered takes a first view ([`Request::first_view`]),
    /// and has the photograph itself decoded beside it.
    first_view: bool,
    whole_beside: bool,
    /// The photograph's own decode, started beside its first view.
    beside: Option<Beside>,
    backend: Option<Box<dyn ComputeBackend>>,
    source: Option<Source>,
    /// The source resized to the working/preview dimensions, so edits that
    /// don't change the size skip a full-resolution resample.
    scaled: Option<((u32, u32), ImageBuf)>,
    /// The same for interactive renders, kept beside `scaled` so a drag
    /// after a full-size render doesn't resample the source again.
    interactive: Option<((u32, u32), ImageBuf)>,
    /// Prep's output for the photograph-size and the interactive frame (see
    /// `Pipeline::with_prepared_frame`): each slot only ever sees its frame's
    /// one resample of `source` per size, and is replaced with the source.
    prepared_photo: spektrafilm_core::prep::PreparedFrame,
    prepared_interactive: spektrafilm_core::prep::PreparedFrame,
    /// The source's auto-exposure metering frame. Every render of the source,
    /// at any preview or working size, meters it, as the exporter does, so
    /// the preview's exposure is the export's.
    metering: Option<ImageBuf>,
    /// Calibrated pipelines for every command that renders (ticket 29).
    pipelines: pipelines::Pipelines,
    output: Option<Rendered>,
    /// The source reduced for stock and preset thumbnails.
    thumbnail_source: Option<((u32, u32), ImageBuf)>,
    /// Reduced sources for preset thumbnails whose RAW white balance isn't
    /// the main source's, most recent last.
    thumbnail_wb_sources: Vec<WbSource>,
    /// The metering frame's film exposure in stops for the tone graph's
    /// histogram, keyed by the source and the render pipeline.
    film_stops: Option<(String, Vec<[f32; 3]>)>,
    /// Cached per-frame lab scanner meter (density, cast, HyperTone guide),
    /// keyed by the source and film-side settings so key taps and scanner
    /// switches never re-meter.
    lab_meter: Option<(String, std::sync::Arc<spektrafilm_core::lab_scan::meter::LabMeter>)>,
    /// The source reduced for a negative's base and auto print
    /// (`negative::analysis_frame`), until the source changes.
    negative_frame: Option<ImageBuf>,
    /// The last reading of `negative_frame` (film density and the film's
    /// greys), under its film and `FrameReading::key`: each paper tried on a
    /// negative is printed from it.
    negative_reading: Option<(String, spektrafilm_core::negative::FrameReading)>,
    /// Counts the sources decoded, and the changes to their repairs: with a
    /// slot and a size it names a working frame's pixels for the backend's
    /// film-side cache (ticket 41).
    source_loads: u64,
    /// The last light frame read for a negative's flat field, under its
    /// [`light_frame_key`], or why it couldn't be: read once, not per render.
    light_frame: Option<(String, std::result::Result<std::sync::Arc<flat_field::FlatField>, String>)>,
    /// Drops the platform RAW decoder cache (macOS `CIRAWFilter`) when the
    /// session ends, without preventing `..Default::default()` struct updates.
    _decoder_cache_guard: DecoderCacheGuard,
    /// Pre-Prep edge guide for the held source, built lazily when a brush
    /// adjustment asks for `edges: true`, keyed by
    /// `(source_loads, input_color_space, input_cctf_decoding)`.
    edge_guide: Option<((u64, String, bool), std::sync::Arc<spektrafilm_math::edge_mask::EdgeGuide>)>,
    /// Guided-filter coefficients cached per brush stroke list against
    /// `edge_guide`, so changing `stops`, `on`, film, paper, or Prep reuses them.
    edge_brushes: spektrafilm_core::dodge_burn::EdgeBrushCache,
    /// Downsampled pre-Prep source for `dodge_burn_mask` (Show mask).
    mask_source: Option<((u32, u32), ImageBuf)>,
}

#[derive(Default)]
struct DecoderCacheGuard;

impl Drop for DecoderCacheGuard {
    fn drop(&mut self) {
        spektrafilm_io::raw::clear_decoder_cache();
    }
}

/// A read-as tile's base detection: at `point` when the base was picked
/// there (fractions of the whole photograph), else found.
#[derive(Debug, Deserialize)]
struct ReadNegative {
    #[serde(default)]
    point: Option<[f64; 2]>,
}

/// A paper tile's Auto print: metered inside `bounds` (as `negative_auto`).
#[derive(Debug, Deserialize)]
struct AutoNegative {
    #[serde(default)]
    bounds: Option<[f64; 4]>,
}

/// The source decoded with another RAW white balance, or divided by another
/// flat field (a film's tile, printed as a scene, on a negative divided by
/// one), reduced to the largest frame a thumbnail develops
/// (`THUMBNAIL_FRAME_MAX`).
struct WbSource {
    /// Effective (`RawWhiteBalance::effective`).
    wb: spektrafilm_io::RawWhiteBalance,
    /// The light frame it was divided by ([`LightFrame::requested`]).
    flat: Option<LightFrame>,
    colour: spektrafilm_io::InputColour,
    image: ImageBuf,
    /// The auto-exposure metering frame of this decode.
    metering: ImageBuf,
    /// Read reduced, at no more than `THUMBNAIL_FRAME_MAX`.
    reduced: bool,
    /// The repairs on `image`.
    repairs: Vec<Repair>,
}

/// Places `heal_sources` offers, enough to step through for a better one.
const HEAL_SOURCES: usize = 8;

/// The longest frame developed for a cropped thumbnail.
const THUMBNAIL_FRAME_MAX: u32 = 1280;
/// White balances kept for preset thumbnails (few presets differ).
const THUMBNAIL_WB_SOURCES: usize = 4;

/// The long side a reduced read needs for a thumbnail's frame
/// ([`thumbnail_dimensions`]) without knowing the photograph's size: the crop's
/// shorter fraction bounds how much larger than `long_side` the frame can be.
fn reduced_read_side(long_side: u32, crop: Option<&Crop>) -> u32 {
    let fraction = crop.map_or(1.0, |c| c.width.min(c.height)).max(1e-6);
    ((long_side as f64 / fraction).ceil().min(THUMBNAIL_FRAME_MAX as f64) as u32).max(long_side)
}

/// `dimensions` within `image`: a reduced read can round a pixel under the
/// frame its full size calls for.
fn within((width, height): (u32, u32), image: &ImageBuf) -> (u32, u32) {
    (width.min(image.width), height.min(image.height))
}

/// The frame developed for a thumbnail: large enough that the crop fills
/// `long_side`, within a bound (a tight crop then gets fewer pixels).
fn thumbnail_dimensions((width, height): (u32, u32), long_side: u32, crop: Option<&Crop>) -> (u32, u32) {
    let (fraction_w, fraction_h) = crop.map_or((1.0, 1.0), |c| (c.width, c.height));
    let cropped_long = (width as f64 * fraction_w).max(height as f64 * fraction_h).max(1.0);
    let frame_long = (width.max(height) as f64 * long_side as f64 / cropped_long).min(THUMBNAIL_FRAME_MAX as f64);
    let scale = frame_long / width.max(height) as f64;
    if scale >= 1.0 {
        (width, height)
    } else {
        (((width as f64 * scale).round() as u32).max(1), ((height as f64 * scale).round() as u32).max(1))
    }
}

/// How the held source was bounded when decoded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DecodeLimit {
    Full,
    LongSide(u32),
    Pixels(usize),
}

/// Optional process-wide preview source pixel cap (set by Android's
/// `MemoryPolicy`; unset on desktop so desktop keeps full-resolution decode).
fn default_preview_max_source_pixels() -> Option<usize> {
    std::env::var("SPEKTRAFILM_MAX_PREVIEW_SOURCE_PIXELS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&n| n > 0)
}

/// When set (Android), `limit_preview: true` renders default to `retain_output: false`
/// so preview readback uses compact GPU RGBA8 instead of 12 B/px `f32`.
fn default_preview_rgba8() -> bool {
    matches!(
        std::env::var("SPEKTRAFILM_PREVIEW_RGBA8").ok().as_deref(),
        Some("1" | "true" | "TRUE")
    )
}

/// The decoded input, and what it was decoded with: a RAW's white balance
/// and a non-RAW file's interpretation each need a new decode.
struct Source {
    path: PathBuf,
    /// The photograph's whole size; `image`'s unless the read was reduced.
    full: (u32, u32),
    /// Whether the read was reduced by long side or pixel budget.
    decode_limit: DecodeLimit,
    /// Only the RAW's quick first view ([`Request::first_view`]).
    first_view: bool,
    wb: spektrafilm_io::RawWhiteBalance,
    /// Whether `image` is a reusable WB base (`D65Unadjusted` / `Monochrome`)
    /// or `Fixed` (already balanced for `wb`, or non-reusable).
    wb_base: spektrafilm_io::RawWbBase,
    lens: spektrafilm_io::LensCorrection,
    lens_support: spektrafilm_io::lens::Support,
    interpretation: spektrafilm_io::InputInterpretation,
    colour: spektrafilm_io::InputColour,
    /// The decoded photograph, with the repairs `healed` holds. When `wb_base`
    /// is `D65Unadjusted`, holds the unadjusted D65 pixels (`healed` is empty
    /// and `flat` is `None`); consumers apply [`Self::wb_matrix`] on the fly.
    image: ImageBuf,
    healed: Healed,
    /// The light frame a negative asked to be divided by
    /// ([`flat_field::requested`]), and whether `image` was.
    flat: Option<(LightFrame, flat_field::Applied)>,
}

/// A decode running beside the session, and what it's of. One at a time: it
/// can't be stopped, and two take two to three times as long.
struct Beside {
    path: PathBuf,
    source_generation: u64,
    wb: spektrafilm_io::RawWhiteBalance,
    lens: spektrafilm_io::LensCorrection,
    defer_wb: bool,
    decode: std::thread::JoinHandle<Result<spektrafilm_io::LoadedImage>>,
}

/// A light frame as a flat field names it: its path, with its size and last
/// change, so a light frame replaced at the same path is read again.
#[derive(Debug, Clone, PartialEq)]
struct LightFrame {
    path: PathBuf,
    stamp: Option<(std::time::SystemTime, u64)>,
}

impl LightFrame {
    fn new(path: &Path) -> Self {
        let stamp = std::fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        Self { path: path.to_path_buf(), stamp }
    }

    /// The light frame `params` ask a scan to be divided by, if any.
    fn requested(params: &RuntimeParams) -> Option<Self> {
        flat_field::requested(params).map(Self::new)
    }
}

impl Source {
    /// Runs `read` on the photograph without its repairs, as metering, a
    /// negative's base, the camera brightness match and the original view
    /// see it.
    fn unhealed<T>(&mut self, read: impl FnOnce(&ImageBuf) -> T) -> T {
        self.healed.without(&mut self.image, read)
    }

    /// The 3×3 matrix that turns `self.image` into the current `self.wb`'s
    /// pixels, or `None` when `self.image` already holds them.
    fn wb_matrix(&self) -> Option<[[f64; 3]; 3]> {
        match self.wb_base {
            spektrafilm_io::RawWbBase::D65Unadjusted => {
                spektrafilm_io::wb_adjustment_matrix(self.wb)
            }
            spektrafilm_io::RawWbBase::Fixed | spektrafilm_io::RawWbBase::Monochrome => None,
        }
    }

    /// True if this source can switch to `wb` without decoding the RAW again,
    /// producing pixels bit-identical to a fresh decode.
    fn can_rebalance_to(
        &self,
        path: &Path,
        wb: spektrafilm_io::RawWhiteBalance,
        lens: spektrafilm_io::LensCorrection,
        flat: Option<&LightFrame>,
    ) -> bool {
        self.path == path
            && spektrafilm_io::is_raw(path)
            && self.lens == lens
            && self.flat.is_none()
            && flat.is_none()
            && self.healed.is_empty()
            && match self.wb_base {
                spektrafilm_io::RawWbBase::Monochrome => true,
                spektrafilm_io::RawWbBase::D65Unadjusted => {
                    wb.mode != spektrafilm_io::RawWhiteBalanceMode::AsShot
                }
                spektrafilm_io::RawWbBase::Fixed => false,
            }
    }

    /// Materialize `self.wb` into `self.image` in place before any operation
    /// that mutates or indexes `self.image` directly (Heal).
    fn bake_wb(&mut self) {
        if self.wb_base == spektrafilm_io::RawWbBase::D65Unadjusted {
            if let Some(matrix) = spektrafilm_io::wb_adjustment_matrix(self.wb) {
                spektrafilm_io::apply_wb_image(&mut self.image, &matrix);
            }
            self.wb_base = spektrafilm_io::RawWbBase::Fixed;
        }
    }

    /// Auto-exposure metering preview of this source under its active WB.
    fn metering_preview(&self) -> ImageBuf {
        spektrafilm_core::stages::filming::metering_preview_with_matrix(
            &self.image,
            self.wb_matrix(),
        )
    }

    fn current(
        &self,
        path: &Path,
        wb: spektrafilm_io::RawWhiteBalance,
        lens: spektrafilm_io::LensCorrection,
        interpretation: &spektrafilm_io::InputInterpretation,
        flat: Option<&LightFrame>,
    ) -> bool {
        self.path == path
            && self.flat.as_ref().map(|(light, _)| light) == flat
            && if spektrafilm_io::is_raw(path) {
                self.wb.effective() == wb.effective() && self.lens == lens
            } else {
                &self.interpretation == interpretation
            }
    }

    /// What a response says about the flat field: null when none was asked
    /// for, else the light frame, whether this photograph was divided by it,
    /// and why not.
    fn flat_answer(&self) -> Value {
        self.flat.as_ref().map_or(Value::Null, |(light, applied)| {
            json!({"path": light.path, "used": applied.used, "reason": applied.reason})
        })
    }

    fn is_reduced(&self) -> bool {
        self.decode_limit != DecodeLimit::Full
    }

    /// Whether this may answer a request that takes a first view, or doesn't.
    fn serves(&self, first_view: bool) -> bool {
        first_view || !self.first_view
    }

    /// Large enough for a read limited to `max_long_side` and/or `max_pixels`
    /// (0 for both means the whole photograph).
    fn covers(&self, max_long_side: u32, max_pixels: usize) -> bool {
        if self.decode_limit == DecodeLimit::Full {
            return true;
        }
        if max_long_side == 0 && max_pixels == 0 {
            return false;
        }
        let side_ok = max_long_side == 0
            || matches!(self.decode_limit, DecodeLimit::LongSide(read) if max_long_side <= read)
            || self.image.width.max(self.image.height) >= max_long_side;
        let pixels_ok = max_pixels == 0
            || matches!(self.decode_limit, DecodeLimit::Pixels(cap) if max_pixels <= cap)
            || (self.image.width as usize).saturating_mul(self.image.height as usize) >= max_pixels;
        side_ok && pixels_ok
    }
}

/// The last render. `image` is the scan before the post adjustments, so a
/// post-only edit reuses it; `key` is everything else the render depended on.
struct Rendered {
    id: u64,
    key: Value,
    /// The response to the render, reused when only the post adjustments change.
    response: Value,
    source: PathBuf,
    film: String,
    /// The render's output space and encoding: the preview space. Post, the
    /// border and resizing work in it; a save to another space converts.
    encoding: Encoding,
    post: PostParams,
    vignette: VignetteParams,
    image: ImageBuf,
}

fn catalog(data: &Path) -> Result<Value> {
    let mut stocks = Vec::new();
    for entry in std::fs::read_dir(data.join("profiles"))? {
        let path = entry?.path();
        if path.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        stocks.push(path.file_stem().unwrap().to_string_lossy().into_owned());
    }
    let mut catalog = spektrafilm_core::catalog::catalog(data, stocks)?;
    ensure!(
        !catalog["profiles"].as_array().is_some_and(Vec::is_empty),
        "No profiles found in {}",
        data.display()
    );
    catalog["protocol"] = json!(1);
    catalog["capabilities"] = json!({"save_options": true, "crop_after_post": true, "color_space": true, "presets": true, "input_interpretation": true, "preview_color_space": true, "tone_curve": true, "place_exposure": true, "brightness_reference": true, "export_tiled": true, "export_tiled_progress": true, "border_preview": true, "film_border_preview": true, "heal": true, "first_view": spektrafilm_io::raw::has_first_view()});
    Ok(catalog)
}

/// `preview_colour_space`'s answer for `input`: "srgb", "adobe_rgb", "other" or None.
fn declared_preview_colour_space(input: &Path) -> Result<Option<&'static str>> {
    use spektrafilm_io::brightness::{Declared, preview_colour_space};
    let file = std::fs::read(input).with_context(|| format!("Couldn't read {}", input.display()))?;
    Ok(preview_colour_space(&file).map(|declared| match declared {
        Declared::Srgb => "srgb",
        Declared::AdobeRgb => "adobe_rgb",
        Declared::Other => "other",
    }))
}

impl Session {
    /// Decodes `input` unless the session already holds it with these
    /// settings, and at least `max_long_side` large (0 is whole: see
    /// [`spektrafilm_io::load_image_colour_limited`]).
    ///
    /// A negative with a flat field (`params`, [`flat_field::requested`]) is
    /// divided by it here, as it is read, so every render, thumbnail and
    /// one-shot solve of the source sees the same flattened scan and none
    /// of them pays for it again.
    /// Drops an unhealthy GPU backend (e.g. after Vulkan device loss) so the
    /// next call cleanly re-initializes or falls back to CPU.
    fn refresh_backend(&mut self) {
        if self.backend.as_ref().is_some_and(|b| !b.is_healthy()) {
            eprintln!("WARN GPU backend reported device loss; recreating compute backend");
            self.backend = None;
        }
    }

    /// Drop every cache derived from the held source's pixels (working copies,
    /// Prep frames, metering, histogram stops, lab meter, negative readings,
    /// thumbnail source, GPU film cache) and advance `source_loads`.
    fn invalidate_source_derived(&mut self) {
        self.scaled = None;
        self.interactive = None;
        self.prepared_photo = Default::default();
        self.prepared_interactive = Default::default();
        self.metering = None;
        self.thumbnail_source = None;
        self.film_stops = None;
        self.lab_meter = None;
        self.negative_frame = None;
        self.negative_reading = None;
        self.edge_guide = None;
        self.edge_brushes.clear();
        self.mask_source = None;
        self.source_loads += 1;
        if let Some(backend) = &self.backend {
            backend.release_film_cache();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn load_source(
        &mut self,
        input: &Path,
        source_generation: u64,
        wb: spektrafilm_io::RawWhiteBalance,
        lens: spektrafilm_io::LensCorrection,
        interpretation: spektrafilm_io::InputInterpretation,
        max_long_side: u32,
        max_pixels: usize,
        params: &RuntimeParams,
    ) -> Result<()> {
        let flat = LightFrame::requested(params);
        // One nobody will ask for any more: its photograph was left, or is held.
        let held = self.source.as_ref().is_some_and(|s| !s.first_view && s.path == input);
        self.beside.take_if(|b| b.decode.is_finished() && (held || b.path != input || b.source_generation != source_generation));
        let current = self.source_generation == source_generation
            && self.source.as_ref().is_some_and(|source| {
                source.serves(self.first_view)
                    && source.current(input, wb, lens, &interpretation, flat.as_ref())
                    && source.covers(max_long_side, max_pixels)
            });
        if current {
            return Ok(());
        }
        // Fast path: reuse the unadjusted D65 (or monochrome) decoded source
        // across white balance changes when proven bit-identical to a reload.
        let rebalance = self.source_generation == source_generation
            && self.source.as_ref().is_some_and(|source| {
                source.serves(self.first_view)
                    && source.can_rebalance_to(input, wb, lens, flat.as_ref())
                    && source.covers(max_long_side, max_pixels)
            });
        if rebalance {
            wb.validate()?;
            let monochrome = self.source.as_ref().unwrap().wb_base == spektrafilm_io::RawWbBase::Monochrome;
            self.source.as_mut().unwrap().wb = wb;
            if !monochrome {
                self.invalidate_source_derived();
            }
            return Ok(());
        }
        // Release the last source's caches before decoding the next.
        let switching_photo = self.source.as_ref().is_some_and(|s| s.path != input);
        self.source = None;
        if switching_photo {
            spektrafilm_io::raw::clear_decoder_cache();
        }
        self.thumbnail_wb_sources = Vec::new();
        self.invalidate_source_derived();
        let defer_wb = flat.is_none();
        // Decoded beside its first view already, or still being. One that
        // failed is decoded here, which says why.
        let beside = self
            .beside
            .take_if(|b| {
                !self.first_view
                    && (max_long_side, max_pixels) == (0, 0)
                    && (b.path.as_path(), b.source_generation, b.wb, b.lens, b.defer_wb) == (input, source_generation, wb, lens, defer_wb)
            })
            .and_then(|b| b.decode.join().ok()?.ok());
        let loaded = if let Some(loaded) = beside {
            loaded
        } else if self.first_view {
            if self.whole_beside && self.beside.as_ref().is_none_or(|b| b.decode.is_finished()) {
                let (path, interpretation) = (input.to_path_buf(), interpretation.clone());
                let decode = std::thread::spawn({
                    let path = path.clone();
                    move || spektrafilm_io::load_image_colour_bounded_deferred_wb(&path, spektrafilm_io::Formats::Any, wb, lens, &interpretation, 0, 0, defer_wb)
                });
                self.beside = Some(Beside { path, source_generation, wb, lens, defer_wb, decode });
            }
            spektrafilm_io::load_first_view(input, wb, lens, defer_wb)?
        } else {
            spektrafilm_io::load_image_colour_bounded_deferred_wb(
                input,
                spektrafilm_io::Formats::Any,
                wb,
                lens,
                &interpretation,
                max_long_side,
                max_pixels,
                defer_wb,
            )?
        };
        let reduced = loaded.full_size != (loaded.image.width, loaded.image.height);
        if reduced && max_pixels > 0 {
            eprintln!(
                "INFO bounded preview decode: {}x{} -> {}x{} (cap {} px)",
                loaded.full_size.0,
                loaded.full_size.1,
                loaded.image.width,
                loaded.image.height,
                max_pixels
            );
        }
        let decode_limit = if !reduced {
            DecodeLimit::Full
        } else if max_pixels > 0 {
            DecodeLimit::Pixels(max_pixels)
        } else {
            DecodeLimit::LongSide(max_long_side)
        };
        let mut image = loaded.image;
        let wb_base = if flat.is_some() {
            spektrafilm_io::RawWbBase::Fixed
        } else {
            loaded.wb_base
        };
        let flat = flat.map(|light| {
            let mut params = params.clone();
            params.io.apply_input_colour(&loaded.colour);
            let applied = self.flatten(&mut image, input, &light.path, &params);
            (light, applied)
        });
        self.source = Some(Source {
            path: input.to_path_buf(),
            full: loaded.full_size,
            decode_limit,
            first_view: self.first_view,
            wb,
            wb_base,
            lens,
            lens_support: loaded.lens_support,
            interpretation,
            colour: loaded.colour,
            image,
            healed: Healed::default(),
            flat,
        });
        self.source_generation = source_generation;
        Ok(())
    }

    /// Puts exactly `repairs` on the held source, dropping what was made from
    /// its old pixels when they change.
    fn heal(&mut self, repairs: &[Repair]) {
        let source = self.source.as_mut().unwrap();
        if !repairs.is_empty() {
            source.bake_wb();
        }
        // Metered before its first repair, so wherever else the metering frame
        // is made, the source has none.
        if source.healed.is_empty() && !repairs.is_empty() && self.metering.is_none() {
            self.metering = Some(source.metering_preview());
        }
        if source.healed.set(&mut source.image, repairs) {
            self.scaled = None;
            self.interactive = None;
            self.prepared_photo = Default::default();
            self.prepared_interactive = Default::default();
            self.thumbnail_source = None;
            self.edge_guide = None;
            self.edge_brushes.clear();
            self.mask_source = None;
            self.source_loads += 1;
        }
    }

    /// Prepares `adjustments` for the held source, lazily building and caching
    /// the pre-Prep [`EdgeGuide`] and per-brush guided-filter coefficients when
    /// any brush adjustment has `edges: true`.
    fn prepare_dodge_burn(
        &mut self,
        adjustments: &[Adjustment],
        params: &RuntimeParams,
    ) -> Option<DodgeBurn> {
        let db = DodgeBurn::new(adjustments)?;
        if !db.needs_guide() {
            return Some(db);
        }
        let key = (
            self.source_loads,
            params.io.input_color_space.clone(),
            params.io.input_cctf_decoding,
        );
        let guide = match &self.edge_guide {
            Some((k, g)) if *k == key => std::sync::Arc::clone(g),
            _ => {
                let s = self.source.as_ref().unwrap();
                let wb_adjusted;
                let source = match s.wb_matrix() {
                    Some(m) => {
                        wb_adjusted = spektrafilm_io::applied_wb_image(&s.image, &m);
                        &wb_adjusted
                    }
                    None => &s.image,
                };
                let g = std::sync::Arc::new(spektrafilm_math::edge_mask::EdgeGuide::from_image(
                    source,
                    &params.io.input_color_space,
                    params.io.input_cctf_decoding,
                ));
                self.edge_guide = Some((key, std::sync::Arc::clone(&g)));
                self.edge_brushes.clear();
                g
            }
        };
        Some(db.with_edges(guide, Some(&mut self.edge_brushes)))
    }

    /// The held source's [`Source::flat_answer`].
    fn flat_answer(&self) -> Value {
        self.source.as_ref().map_or(Value::Null, Source::flat_answer)
    }

    /// Divides `image` (the scan `input`, as decoded; `params` with its input
    /// colour) by the light frame `light`, reading the light frame unless the
    /// session holds it read the same way.
    fn flatten(&mut self, image: &mut ImageBuf, input: &Path, light: &Path, params: &RuntimeParams) -> flat_field::Applied {
        let key = light_frame_key(light, params);
        if self.light_frame.as_ref().is_none_or(|(old, _)| old != &key) {
            self.light_frame = None; // released before the next is read
            let loaded = flat_field::FlatField::load(light, params).map(std::sync::Arc::new);
            self.light_frame = Some((key, loaded));
        }
        match &self.light_frame.as_ref().unwrap().1 {
            Ok(field) => field.flatten(image, input, params),
            Err(reason) => flat_field::Applied::not_used(reason.clone()),
        }
    }

    fn thumbnail(
        &mut self,
        input: PathBuf,
        source_generation: u64,
        mut film: String,
        mut paper: String,
        mut params: Box<RuntimeParams>,
        long_side: u32,
        preview_path: PathBuf,
        crop: Option<Crop>,
        preset: Option<String>,
        reduced_decode: bool,
        decode_only: bool,
        colour_space: bool,
        auto_negative: Option<AutoNegative>,
        repairs: &[Repair],
        dodge_burn: &[Adjustment],
        data: &Path,
    ) -> Result<Value> {
        let started = Instant::now();
        ensure!((16..=1024).contains(&long_side), "Invalid thumbnail size");
        spektrafilm_core::dodge_burn::validate(dodge_burn).map_err(anyhow::Error::msg)?;
        let preset_applied = preset.is_some();
        let auto_bounds = auto_negative.as_ref().and_then(|auto| auto.bounds);
        if let Some(text) = preset {
            let preset = presets::import(&text, data).map_err(anyhow::Error::msg)?;
            let negative = params.workflow.converts_film();
            let (scanning, auto) = (params.lab_scan.active, params.lab_scan.auto);
            let applied = presets::apply_on(&preset, &film, &paper, &params, data).map_err(anyhow::Error::msg)?;
            params = Box::new(applied.params);
            if negative {
                // As the app balances a negative's lab scanner
                // (`negative::balance_scanner`): one in use keeps its auto
                // balance, and a new one starts on colour.
                if params.lab_scan.active {
                    if scanning {
                        params.lab_scan.auto = auto;
                    } else if params.lab_scan.auto == LabAutoBalance::Off {
                        params.lab_scan.auto = LabAutoBalance::Color;
                    }
                }
                // A negative is still read as its film, with its base and
                // balance (`presets::KEPT_NEGATIVE`). A new paper prints it
                // as Auto does there, as the app does when a preset changes it.
                if applied.paper != paper {
                    self.auto_negative_for_tile(&input, source_generation, &film, &applied.paper, &mut params, auto_bounds, data)?;
                }
                paper = applied.paper;
            } else {
                (film, paper) = (applied.film, applied.paper);
            }
        } else if auto_negative.is_some() {
            self.auto_negative_for_tile(&input, source_generation, &film, &paper, &mut params, auto_bounds, data)?;
        }
        if let Some(crop) = &crop {
            crop.validate()?;
        }
        ensure!(
            RgbColourspace::find(&params.io.output_color_space).is_some(),
            "Unknown output colour space: {}",
            params.io.output_color_space
        );
        params.io.raw_white_balance.validate()?;
        params.settings.serial_grain = false;
        let post = std::mem::take(&mut params.post);
        let vignette = std::mem::take(&mut params.vignette).clamped();
        let interpretation = params.io.input_interpretation.clone();
        interpretation.validate()?;
        let (wb, lens) = (params.io.raw_white_balance, params.io.lens_correction);
        // A preset whose RAW white balance isn't the photograph's needs a
        // decode of its own, as does a tile with another flat field (a film
        // printed as a scene, on a negative divided by one). It gets a
        // reduced copy here, so the main render keeps its decoded source.
        // (A preset keeps the lens correction and the interpretation, and on
        // a negative the white balance; a film's tile keeps all three.)
        let flat = LightFrame::requested(&params);
        let own_decode = !decode_only
            && self.source_generation == source_generation
            && self.source.as_ref().is_some_and(|s| {
                s.path == input
                    && (preset_applied && spektrafilm_io::is_raw(&input) && s.wb.effective() != wb.effective()
                        || s.flat.as_ref().map(|(light, _)| light) != flat.as_ref())
            });
        ensure!(!decode_only || !preset_applied, "A preset's thumbnail can't be decoded alone");
        // The camera preview's colour space beside the decode, which takes
        // far longer: the match needs both.
        let declared = std::thread::scope(|scope| -> Result<Option<Option<&'static str>>> {
            let declared = colour_space.then(|| scope.spawn(|| declared_preview_colour_space(&input)));
            if !own_decode {
                let limit = if reduced_decode { reduced_read_side(long_side, crop.as_ref()) } else { 0 };
                let max_pixels = if reduced_decode { 0 } else { default_preview_max_source_pixels().unwrap_or(0) };
                self.load_source(&input, source_generation, wb, lens, interpretation.clone(), limit, max_pixels, &params)?;
            }
            declared.map(|thread| thread.join().map_err(|_| anyhow::anyhow!("Reading the preview's colour space failed"))?).transpose()
        })?;
        let decoded = started.elapsed();
        let Source { full, decode_limit, .. } = self.source.as_ref().unwrap();
        let (full, mut reduced) = (*full, *decode_limit != DecodeLimit::Full);
        // The thumbnail is the whole frame; Image Size describes the export.
        image_size::clear(&mut params);
        let dimensions = thumbnail_dimensions(full, long_side, crop.as_ref());
        let (working, metering) = if own_decode {
            let found = self
                .thumbnail_wb_sources
                .iter()
                .position(|s| s.wb == wb.effective() && s.flat == flat && s.reduced == reduced_decode && s.repairs == repairs);
            let index = match found {
                Some(index) => index,
                None => {
                    let limit = if reduced_decode { THUMBNAIL_FRAME_MAX } else { 0 };
                    let max_pixels = if reduced_decode { 0 } else { default_preview_max_source_pixels().unwrap_or(0) };
                    let mut loaded = spektrafilm_io::load_image_colour_bounded(
                        &input, spektrafilm_io::Formats::Any, wb, lens, &interpretation, limit, max_pixels,
                    )?;
                    if let Some(light) = &flat {
                        let mut flat_params = (*params).clone();
                        flat_params.io.apply_input_colour(&loaded.colour);
                        self.flatten(&mut loaded.image, &input, &light.path, &flat_params);
                    }
                    let metering = spektrafilm_core::stages::filming::metering_preview(&loaded.image);
                    heal::apply(&mut loaded.image, repairs);
                    // The largest frame any thumbnail develops, so a new crop
                    // reduces this copy instead of decoding again.
                    let largest = within(thumbnail_dimensions(full, THUMBNAIL_FRAME_MAX, None), &loaded.image);
                    let image = if largest == (loaded.image.width, loaded.image.height) {
                        loaded.image
                    } else {
                        downsample_area(&loaded.image, largest)
                    };
                    if self.thumbnail_wb_sources.len() >= THUMBNAIL_WB_SOURCES {
                        self.thumbnail_wb_sources.remove(0);
                    }
                    self.thumbnail_wb_sources.push(WbSource {
                        wb: wb.effective(), flat: flat.clone(), colour: loaded.colour, image, metering, reduced: reduced_decode,
                        repairs: repairs.to_vec(),
                    });
                    self.thumbnail_wb_sources.len() - 1
                }
            };
            let entry = self.thumbnail_wb_sources.remove(index);
            params.io.apply_input_colour(&entry.colour);
            reduced = entry.reduced;
            let dimensions = within(dimensions, &entry.image);
            let working = if dimensions == (entry.image.width, entry.image.height) {
                entry.image.clone()
            } else {
                downsample_area(&entry.image, dimensions)
            };
            let metering = Some(entry.metering.clone());
            self.thumbnail_wb_sources.push(entry);
            (working, metering)
        } else {
            // A decode alone develops nothing, and the frame isn't shown.
            if !decode_only {
                self.heal(repairs);
            }
            let source_entry = self.source.as_ref().unwrap();
            let wb_matrix = source_entry.wb_matrix();
            let Source { image: source, colour, .. } = source_entry;
            params.io.apply_input_colour(colour);
            if params.camera.auto_exposure && self.metering.is_none() {
                self.metering = Some(source_entry.metering_preview());
            }
            // A decode alone develops nothing, so it has no frame to shrink.
            let working = if decode_only {
                ImageBuf::from_data(1, 1, vec![Default::default(); 3])
            } else {
                let dimensions = within(dimensions, source);
                if dimensions == (source.width, source.height) {
                    self.thumbnail_source = None;
                    match wb_matrix {
                        Some(m) => spektrafilm_io::applied_wb_image(source, &m),
                        None => source.clone(),
                    }
                } else {
                    working_source_with_matrix(
                        source,
                        &mut self.thumbnail_source,
                        dimensions,
                        downsample_area_with_matrix,
                        wb_matrix,
                    )
                    .clone()
                }
            };
            (working, self.metering.clone())
        };
        let resampled = started.elapsed();
        let key = preview_pipeline_cache_key(&film, &paper, &params);
        let (calibrated, cached) =
            self.pipelines.get_or_build(&key, false, || build_pipeline(data, &film, &paper, &params))?;
        let mut pipeline = calibrated.clone().with_params((*params).clone());
        let prepared_db = if own_decode {
            DodgeBurn::new(dodge_burn)
        } else {
            self.prepare_dodge_burn(dodge_burn, &params)
        };
        pipeline = pipeline.with_dodge_burn(prepared_db);
        if let Some(metering) = metering {
            pipeline = pipeline.with_metering_preview(metering);
        }
        let built = started.elapsed();
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        if decode_only {
            return Ok(json!({
                "source_width": full.0, "source_height": full.1, "reduced_decode": reduced,
                "raw": spektrafilm_io::is_raw(&input),
                "preview_colour_space": declared.flatten(), "elapsed_ms": ms(started.elapsed()), "cached_pipeline": cached,
            }));
        }
        self.refresh_backend();
        let backend = self.backend.get_or_insert_with(spektrafilm_gpu::select_backend);
        let (mut output, used_backend) = pipeline.process_with_backend(working, backend.as_ref());
        let encoding = Encoding::new(&params.io.output_color_space, params.io.output_cctf_encoding);
        if !post.is_identity() || !vignette.is_identity() {
            spektrafilm_core::pipeline::clip_to_display(&mut output, encoding.encoded);
        }
        let mut cropped = crop.map(|crop| crop.apply(&output));
        let output = match &mut cropped {
            Some(img) => img,
            None => &mut output,
        };
        if !post.is_identity() {
            PostProcess::new(&post, encoding.encoded, encoding.space.name).apply(output);
        }
        if !vignette.is_identity() {
            vignette::apply_image(output, &vignette, encoding);
        }
        let processed = started.elapsed();
        let (width, height) = write_display(output, encoding, &PostParams::default(), &preview_path)?;
        let mut result = json!({
            "width": width, "height": height, "backend": used_backend,
            "display_color_space": DisplaySpace::of(encoding).name(),
            // The photograph's whole size, for a camera brightness match and the
            // layout, even from a reduced read.
            "source_width": full.0, "source_height": full.1, "reduced_decode": reduced,
            "elapsed_ms": ms(started.elapsed()), "cached_pipeline": cached,
            "timing_ms": {"decode": ms(decoded), "resample": ms(resampled - decoded),
                "pipeline": ms(built - resampled), "process": ms(processed - built),
                "write": ms(started.elapsed() - processed)},
        });
        if let Some(declared) = declared {
            result["preview_colour_space"] = json!(declared);
        }
        Ok(result)
    }

    /// `params` with the base found (or read at `point`) and the frame
    /// printed as Auto prints it, as `negative_base` answers and the app
    /// writes them on choosing the film: what a read-as tile shows.
    #[allow(clippy::too_many_arguments)]
    fn read_negative_for_tile(
        &mut self,
        input: &Path,
        source_generation: u64,
        film: &str,
        paper: &str,
        params: &mut RuntimeParams,
        point: Option<[f64; 2]>,
        data: &Path,
    ) -> Result<()> {
        let mut read = params.clone();
        let (film, paper, frame) = self.negative_frame(input, source_generation, film, paper, &mut read, data)?;
        spektrafilm_core::negative::read_and_print(film, paper, &mut read, data, &frame, point.map(|[x, y]| (x, y))).map_err(anyhow::Error::msg)?;
        params.film_render.base = read.film_render.base;
        params.film_render.convert = read.film_render.convert;
        params.enlarger = read.enlarger;
        Ok(())
    }

    /// A negative's tile on `paper`: the enlarger's magenta, yellow and
    /// print exposure as Auto prints the frame there (`negative_auto`).
    fn auto_negative_for_tile(
        &mut self,
        input: &Path,
        source_generation: u64,
        film: &str,
        paper: &str,
        params: &mut RuntimeParams,
        bounds: Option<[f64; 4]>,
        data: &Path,
    ) -> Result<()> {
        let auto = self.auto_negative(input, source_generation, film, paper, &mut params.clone(), bounds, data)?;
        params.enlarger.m_filter_shift = auto.m_filter_shift as f32;
        params.enlarger.y_filter_shift = auto.y_filter_shift as f32;
        params.enlarger.print_exposure = auto.print_exposure as f32;
        Ok(())
    }

    /// Auto's print of `input` on `paper`. A frame already read with these
    /// settings isn't read again: the papers of a tray share one reading.
    #[allow(clippy::too_many_arguments)]
    fn auto_negative(
        &mut self,
        input: &Path,
        source_generation: u64,
        film: &str,
        paper: &str,
        params: &mut RuntimeParams,
        bounds: Option<[f64; 4]>,
        data: &Path,
    ) -> Result<spektrafilm_core::negative::PrintSettings> {
        use spektrafilm_core::negative::FrameReading;
        let bounds = picture_bounds(bounds)?;
        let film_id = film;
        let (film, paper, frame) = self.negative_frame(input, source_generation, film, paper, params, data)?;
        let key = format!("{film_id}|{}", FrameReading::key(params));
        if self.negative_reading.as_ref().is_none_or(|(kept, _)| *kept != key) {
            let reading = FrameReading::new(film.clone(), paper.clone(), params, data, &frame).map_err(anyhow::Error::msg)?;
            self.negative_reading = Some((key, reading));
        }
        let (_, reading) = self.negative_reading.as_ref().expect("just read");
        reading.auto_print(film, paper, params, data, &bounds).map_err(anyhow::Error::msg)
    }

    /// The film and paper profiles and the reduced frame a negative's base
    /// and balances read, decoding `input` if the session doesn't hold it.
    /// `params` get the source's input colour.
    fn negative_frame(
        &mut self,
        input: &Path,
        source_generation: u64,
        film: &str,
        paper: &str,
        params: &mut RuntimeParams,
        data: &Path,
    ) -> Result<(profile::Profile, profile::Profile, ImageBuf)> {
        let frame = self.negative_scan(input, source_generation, params)?;
        Ok((profile::load_profile_by_name(data, film)?, profile::load_profile_by_name(data, paper)?, frame))
    }

    /// The reduced frame of `input` a negative's base and balances read
    /// (`negative_frame`), without the profiles.
    fn negative_scan(&mut self, input: &Path, source_generation: u64, params: &mut RuntimeParams) -> Result<ImageBuf> {
        ensure!(params.workflow.converts_film(), "The photograph isn't read as a negative");
        params.io.raw_white_balance.validate()?;
        params.io.input_interpretation.validate()?;
        params.io.scan_film = false;
        spektrafilm_core::illuminants::standard_illuminant_f64(&params.film_render.convert.scan_illuminant)
            .map_err(|_| anyhow::anyhow!("Unknown scan light: {}", params.film_render.convert.scan_illuminant))?;
        let (wb, lens) = (params.io.raw_white_balance, params.io.lens_correction);
        let interpretation = params.io.input_interpretation.clone();
        let side = spektrafilm_core::negative::ANALYSIS_SIDE;
        self.load_source(input, source_generation, wb, lens, interpretation, side, 0, params)?;
        let source = self.source.as_mut().unwrap();
        params.io.apply_input_colour(&source.colour);
        ensure!(RgbColourspace::find(&params.io.input_color_space).is_some(),
            "Unknown input colour space: {}", params.io.input_color_space);
        let matrix = source.wb_matrix();
        Ok(self.negative_frame.get_or_insert_with(|| {
            source.unhealed(|img| spektrafilm_core::negative::analysis_frame_with_matrix(img, matrix))
        }).clone())
    }

    #[cfg(test)]
    fn handle(&mut self, request: Request, data: &Path) -> Result<Value> {
        self.handle_with_progress(request, data, &mut |_, _, _| {})
    }

    fn handle_with_progress(
        &mut self,
        request: Request,
        data: &Path,
        on_progress: &mut dyn FnMut(&str, usize, usize),
    ) -> Result<Value> {
        self.first_view = request.first_view;
        self.whole_beside = request.whole_beside;
        ensure!(
            !request.first_view || matches!(request.command, Command::Thumbnail { decode_only: true, .. } | Command::PlaceExposure { .. } | Command::Render { .. }),
            "This can't be answered from a first view"
        );
        match request.command {
            Command::Catalog => catalog(data),
            Command::BalancePrint { film, paper, params } => {
                let started = Instant::now();
                let (m, y) = spektrafilm_core::print_balance::solve_neutral_filter_shifts(
                    profile::load_profile_by_name(data, &film)?,
                    profile::load_profile_by_name(data, &paper)?,
                    &params,
                    data,
                    spektrafilm_core::print_balance::MIDGRAY,
                )
                .map_err(anyhow::Error::msg)?;
                Ok(json!({"m_filter_shift": m, "y_filter_shift": y,
                          "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0}))
            }
            Command::ExportLut { film, paper, params, size, output } => {
                let started = Instant::now();
                let cube = spektrafilm_core::lut_export::cube(data, &film, &paper, *params, size)
                    .map_err(anyhow::Error::msg)?;
                std::fs::write(&output, cube)?;
                Ok(json!({"size": size, "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0}))
            }
            Command::PresetImport { text, params, film, paper } => {
                let preset = presets::import(&text, data).map_err(anyhow::Error::msg)?;
                let current = params.unwrap_or_default();
                let film = film.unwrap_or_else(|| preset.film.clone());
                let paper = paper.unwrap_or_else(|| preset.paper.clone());
                let applied = presets::apply_on(&preset, &film, &paper, &current, data).map_err(anyhow::Error::msg)?;
                let includes = preset.includes.as_ref().map(|includes| includes.to_json());
                let border = preset.includes.as_ref().and_then(|includes| includes.border.clone());
                Ok(json!({"film": applied.film, "paper": applied.paper, "params": applied.params, "prep": preset.prep.is_some(),
                    "includes": includes, "border": border, "takes": presets::taken(&preset, current.workflow.converts_film())}))
            }
            Command::PresetExport { film, paper, params, selection, border } => {
                ensure!(selection.as_ref().is_none_or(Value::is_object), "A preset's selection must be an object");
                let selection = selection.as_ref().map(Selection::from_json);
                let text = presets::export(&film, &paper, &params, selection.as_ref(), border.as_ref(), data)
                    .map_err(anyhow::Error::msg)?;
                Ok(json!({"text": text}))
            }
            Command::Original { input, params, limit_preview, preview_path, max_source_pixels } => {
                ensure!(input != preview_path, "Choose a different preview path to preserve the source");
                ensure!(params.io.upscale_factor.is_finite()
                    && (0.1..=1.0).contains(&params.io.upscale_factor), "Invalid working resolution");
                params.io.raw_white_balance.validate()?;
                params.io.input_interpretation.validate()?;
                let max_pixels = if limit_preview {
                    max_source_pixels.or_else(default_preview_max_source_pixels).unwrap_or(0)
                } else {
                    0
                };
                // Reuse the already-decoded session source when previewing so
                // holding Show Original on Android doesn't re-decode a 60 MP RAW.
                let reusable = limit_preview
                    && self.source.as_ref().is_some_and(|s| {
                        s.current(
                            &input,
                            params.io.raw_white_balance,
                            params.io.lens_correction,
                            &params.io.input_interpretation,
                            None,
                        ) && s.serves(false) && s.covers(0, max_pixels)
                    });
                let owned_loaded = if reusable {
                    None
                } else {
                    Some(spektrafilm_io::load_image_colour_bounded(
                        &input, spektrafilm_io::Formats::Any, params.io.raw_white_balance,
                        params.io.lens_correction, &params.io.input_interpretation, 0, max_pixels,
                    )?)
                };
                let show = |source: &ImageBuf, colour: &spektrafilm_io::InputColour, wb_matrix: Option<[[f64; 3]; 3]>| -> Result<Value> {
                    // Never enlarged: an Image Size target is ignored, and the
                    // canvas fits the original to the developed photograph.
                    let factor = if params.io.photo_long_side_px.is_some() { 1.0 } else { params.io.upscale_factor };
                    let dimensions = preview_dimensions(source.width, source.height, factor, limit_preview);
                    let resized = if dimensions != (source.width, source.height) {
                        Some(rescale_preview_input_fast_with_matrix(source, dimensions, wb_matrix))
                    } else {
                        wb_matrix.map(|m| spektrafilm_io::applied_wb_image(source, &m))
                    };
                    let working = resized.as_ref().unwrap_or(source);
                    let (encoding, converted) = original_encoding(&params, colour, working);
                    let working = converted.as_ref().unwrap_or(working);
                    let (width, height) = write_display(working, encoding, &PostParams::default(), &preview_path)?;
                    Ok(json!({"width": width, "height": height, "input_colour": colour,
                              "display_color_space": DisplaySpace::of(encoding).name()}))
                };
                match &owned_loaded {
                    Some(loaded) => show(&loaded.image, &loaded.colour, None),
                    None => {
                        let source = self.source.as_mut().unwrap();
                        let colour = source.colour.clone();
                        let wb_matrix = source.wb_matrix();
                        source.unhealed(|image| show(image, &colour, wb_matrix))
                    }
                }
            }
            Command::Thumbnail {
                input, source_generation, film, paper, mut params, long_side, preview_path, crop, preset, reduced_decode, decode_only,
                preview_colour_space, read_negative, auto_negative, repairs, dodge_burn,
            } => {
                if let Some(read) = read_negative {
                    self.read_negative_for_tile(&input, source_generation, &film, &paper, &mut params, read.point, data)?;
                }
                self.thumbnail(
                    input, source_generation, film, paper, params, long_side, preview_path, crop, preset, reduced_decode, decode_only,
                    preview_colour_space, auto_negative, &repairs, &dodge_burn, data,
                )
            }
            Command::ToneCurve { film, paper, params, count } => {
                let started = Instant::now();
                let params = spektrafilm_core::tone_curve::tone_params(&params);
                let key = preview_pipeline_cache_key(&film, &paper, &params);
                let (calibrated, cached) =
                    self.pipelines.get_or_build(&key, false, || build_pipeline(data, &film, &paper, &params))?;
                let pipeline = calibrated.clone().with_params(params);
                let built = started.elapsed();
                let curve = spektrafilm_core::tone_curve::tone_curve(&pipeline, count.unwrap_or(256));
                let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
                Ok(json!({
                    "stops": spektrafilm_core::tone_curve::STOPS,
                    "film": curve.film, "paper": curve.paper, "rgb": curve.rgb,
                    "cached_pipeline": cached,
                    "timing_ms": {"pipeline": ms(built), "curve": ms(started.elapsed() - built)},
                    "elapsed_ms": ms(started.elapsed()),
                }))
            }
            Command::NegativeBase { input, source_generation, film: film_id, paper, mut params, point } => {
                let started = Instant::now();
                let (film, paper, frame) = self.negative_frame(&input, source_generation, &film_id, &paper, &mut params, data)?;
                let point = point.map(|[x, y]| (x, y));
                if let Some((x, y)) = point {
                    ensure!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y), "The point is outside the photograph");
                }
                let read = spektrafilm_core::negative::read_and_print(film, paper, &mut params, data, &frame, point).map_err(anyhow::Error::msg)?;
                let (found, cast_fit) = (read.found, read.cast_fit);
                self.negative_reading = Some((format!("{film_id}|{}", spektrafilm_core::negative::FrameReading::key(&params)), read.reading));
                let (m, y) = (read.print.m_filter_shift, read.print.y_filter_shift);
                let exposure = read.metered.then_some(read.print.print_exposure);
                // The picture inside the film's clear edges, in the decoded
                // photograph's own frame (as `point`): the crop rectangle
                // x0..x1, y0..y1 after straightening by angle_deg (clockwise).
                let picture = found.verdict.picture.as_ref().map(|p| json!({
                    "x0": p.x0, "y0": p.y0, "x1": p.x1, "y1": p.y1, "angle_deg": p.angle_deg,
                    "edges": p.edges.iter().map(|e| e.name()).collect::<Vec<_>>(),
                }));
                Ok(json!({
                    "base": found.base, "exposure_ev": found.exposure_ev,
                    "cast_fit": cast_fit,
                    "found": found.verdict.found, "picked": found.picked,
                    "edge": found.verdict.edge.map(|e| e.name()),
                    "edges": found.verdict.edges.iter().map(|e| e.name()).collect::<Vec<_>>(),
                    "picture": picture,
                    "looks_negative": found.looks_negative,
                    "flat_field": self.flat_answer(),
                    "m_filter_shift": m, "y_filter_shift": y, "print_exposure": exposure,
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            Command::NegativeCheck { input, source_generation, film, mut params } => {
                let started = Instant::now();
                // A scene's source was decoded without a light frame: keep it so.
                if !params.workflow.converts_film() {
                    params.film_render.convert.flat_field.clear();
                    params.workflow.route = spektrafilm_core::params::ROUTE_CONVERT_PRINT.into();
                }
                let frame = self.negative_scan(&input, source_generation, &mut params)?;
                let film = profile::load_profile_by_name(data, &film)?;
                let found = spektrafilm_core::negative::detect_base(&film, &params, &frame, None).map_err(anyhow::Error::msg)?;
                Ok(json!({"looks_negative": found.looks_negative, "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0}))
            }
            Command::NegativeAuto { input, source_generation, film, paper, mut params, bounds } => {
                let started = Instant::now();
                let auto = self.auto_negative(&input, source_generation, &film, &paper, &mut params, bounds, data)?;
                Ok(json!({
                    "m_filter_shift": auto.m_filter_shift, "y_filter_shift": auto.y_filter_shift,
                    "print_exposure": auto.print_exposure,
                    "flat_field": self.flat_answer(),
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            Command::NegativeCast { input, source_generation, film, paper, mut params, bounds } => {
                let started = Instant::now();
                let bounds = picture_bounds(bounds)?;
                let (film, paper, frame) = self.negative_frame(&input, source_generation, &film, &paper, &mut params, data)?;
                let cast_fit = spektrafilm_core::negative::measure_cast(film, paper, &params, data, &frame, &bounds)
                    .map_err(anyhow::Error::msg)?;
                Ok(json!({
                    "cast_fit": cast_fit,
                    "flat_field": self.flat_answer(),
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            Command::NegativeMeter { input, source_generation, film, paper, mut params, bounds } => {
                let started = Instant::now();
                let bounds = picture_bounds(bounds)?;
                let (film, paper, frame) = self.negative_frame(&input, source_generation, &film, &paper, &mut params, data)?;
                let exposure = spektrafilm_core::negative::meter_print_exposure(film, paper, &params, data, &frame, &bounds)
                    .map_err(anyhow::Error::msg)?;
                Ok(json!({
                    "print_exposure": exposure,
                    "flat_field": self.flat_answer(),
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            Command::NegativeNeutral { input, source_generation, film, paper, mut params, point: [x, y] } => {
                let started = Instant::now();
                ensure!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y), "The point is outside the photograph");
                let (film, paper, frame) = self.negative_frame(&input, source_generation, &film, &paper, &mut params, data)?;
                let neutral = spektrafilm_core::negative::neutral_print(film, paper, &params, data, &frame, (x, y))
                    .map_err(anyhow::Error::msg)?;
                Ok(json!({
                    "m_filter_shift": neutral.m_filter_shift, "y_filter_shift": neutral.y_filter_shift,
                    "flat_field": self.flat_answer(),
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            Command::HealSources { input, source_generation, params, repairs, points, radius } => {
                let started = Instant::now();
                Repair { points: points.clone(), radius, source: [0.0; 2] }.validate().map_err(anyhow::Error::msg)?;
                params.io.raw_white_balance.validate()?;
                params.io.input_interpretation.validate()?;
                let (wb, lens) = (params.io.raw_white_balance, params.io.lens_correction);
                // Any copy the session holds will do; a new one is read whole,
                // as the render after this needs it.
                let max_pixels = default_preview_max_source_pixels().unwrap_or(0);
                self.load_source(&input, source_generation, wb, lens, params.io.input_interpretation.clone(), 0, max_pixels, &params)?;
                self.heal(&repairs);
                self.source.as_mut().unwrap().bake_wb();
                let sources = heal::find_sources(&self.source.as_ref().unwrap().image, &points, radius, HEAL_SOURCES);
                Ok(json!({"sources": sources, "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0}))
            }
            Command::DodgeBurnMask {
                input,
                source_generation,
                mut params,
                repairs,
                dodge_burn,
                long_side,
                output_path,
            } => {
                let started = Instant::now();
                ensure!((16..=1024).contains(&long_side), "Invalid mask size");
                spektrafilm_core::dodge_burn::validate(&dodge_burn).map_err(anyhow::Error::msg)?;
                params.io.raw_white_balance.validate()?;
                params.io.input_interpretation.validate()?;
                let (wb, lens) = (params.io.raw_white_balance, params.io.lens_correction);
                let max_pixels = default_preview_max_source_pixels().unwrap_or(0);
                self.load_source(&input, source_generation, wb, lens, params.io.input_interpretation.clone(), 0, max_pixels, &params)?;
                self.heal(&repairs);
                let (full, input_colour) = {
                    let s = self.source.as_ref().unwrap();
                    (s.full, s.colour.clone())
                };
                params.io.apply_input_colour(&input_colour);
                let prepared = self.prepare_dodge_burn(&dodge_burn, &params);
                let scale = f64::from(long_side) / f64::from(full.0.max(full.1).max(1));
                let dims = (
                    ((f64::from(full.0) * scale).round() as u32).max(1),
                    ((f64::from(full.1) * scale).round() as u32).max(1),
                );
                let (source_ref, wb_matrix) = {
                    let s = self.source.as_ref().unwrap();
                    (&s.image, s.wb_matrix())
                };
                let dims = within(dims, source_ref);
                let grid = spektrafilm_math::light_mask::Grid::whole(dims.0, dims.1);
                let stops = match prepared {
                    Some(db) if db.needs_guide() => {
                        let wb_full;
                        let small = if dims == (source_ref.width, source_ref.height) {
                            self.mask_source = None;
                            match wb_matrix {
                                Some(m) => {
                                    wb_full = spektrafilm_io::applied_wb_image(source_ref, &m);
                                    &wb_full
                                }
                                None => source_ref,
                            }
                        } else {
                            working_source_with_matrix(
                                source_ref,
                                &mut self.mask_source,
                                dims,
                                downsample_area_with_matrix,
                                wb_matrix,
                            )
                        };
                        db.stops_with_image(
                            &grid,
                            Some(small),
                            &params.io.input_color_space,
                            params.io.input_cctf_decoding,
                        )
                    }
                    Some(db) => db.stops(&grid),
                    None => None,
                };
                if let Some(parent) = output_path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let empty = stops.is_none();
                let bytes: Vec<u8> = match stops {
                    Some(values) => values.into_iter().flat_map(f32::to_le_bytes).collect(),
                    None => Vec::new(),
                };
                std::fs::write(&output_path, &bytes)
                    .with_context(|| format!("writing mask {}", output_path.display()))?;
                Ok(json!({
                    "width": dims.0,
                    "height": dims.1,
                    "empty": empty,
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            Command::ReleaseThumbnails => {
                self.thumbnail_source = None;
                self.pipelines.release_unpinned();
                self.thumbnail_wb_sources = Vec::new();
                Ok(json!({}))
            }
            Command::GrainLoupe {
                preview_path,
                width,
                height,
                x,
                y,
                zoom,
                mode,
                out_size,
                film_format_mm,
                crop,
                rotation,
                flip,
                output_path,
            } => {
                let rgba = std::fs::read(&preview_path).context("Reading preview buffer for grain loupe")?;
                let expected = width as usize * height as usize * 4;
                ensure!(
                    width > 0 && height > 0 && rgba.len() >= expected,
                    "Preview buffer size mismatch for grain loupe"
                );
                let z = spektrafilm_math::grain_loupe::LoupeZoom::from_factor(zoom);
                let m = spektrafilm_math::grain_loupe::LoupeMode::from_key(&mode);
                let out_dim = out_size.clamp(32, 512);
                let patch_side = spektrafilm_math::grain_loupe::required_patch_side(out_dim, z);
                let patch = extract_loupe_patch_from_rgba(
                    &rgba,
                    width,
                    height,
                    crop.as_ref(),
                    rotation,
                    flip,
                    x,
                    y,
                    patch_side,
                );
                let fmt_mm = if film_format_mm.is_finite() && film_format_mm > 0.0 {
                    film_format_mm
                } else {
                    36.0
                };
                let long_px = width.max(height).max(1) as f64;
                let pixel_pitch_um = (fmt_mm * 1000.0 / long_px) as f32;
                let out = spektrafilm_math::grain_loupe::render_loupe(&patch, z, m, out_dim, pixel_pitch_um);
                std::fs::write(&output_path, &out.rgba).context("Writing grain loupe output")?;
                Ok(json!({
                    "width": out.width,
                    "height": out.height,
                    "luma_rms_pct": out.luma_rms_pct,
                    "chroma_rms_pct": out.chroma_rms_pct,
                    "lag1_acf": out.lag1_acf,
                    "rg_corr": out.rg_corr,
                    "pixel_pitch_um": out.pixel_pitch_um,
                }))
            }
            Command::ReleaseFilmCache => {
                let bytes = self.backend.as_ref().map_or(0, |backend| backend.release_film_cache());
                Ok(json!({"released_bytes": bytes}))
            }
            Command::ProcessStats => Ok(process_stats(self.backend.as_deref().map(|b| b.name()))),
            Command::PreviewColourSpace { input } => Ok(json!({ "colour_space": declared_preview_colour_space(&input)? })),
            Command::BrightnessReference { input, reference_path, expected_width, expected_height } => {
                ensure!(expected_width > 0 && expected_height > 0,
                    "The brightness reference needs the photograph's dimensions");
                ensure!(input != reference_path
                    && !std::fs::canonicalize(&reference_path).ok().is_some_and(|output|
                        std::fs::canonicalize(&input).ok().as_ref() == Some(&output)),
                    "The brightness reference must not replace the original photograph");
                match spektrafilm_io::brightness::reference(&input, (expected_width, expected_height)) {
                    Ok(reference) => {
                        spektrafilm_io::brightness::write_reference(&reference, &reference_path)?;
                        Ok(json!({"usable": true, "reference_path": reference_path,
                            "width": reference.width(), "height": reference.height()}))
                    }
                    Err(error) => {
                        if let Some(spektrafilm_io::brightness::Unusable(reason)) = error.downcast_ref::<spektrafilm_io::brightness::Unusable>() {
                            Ok(json!({"usable": false, "reason": reason, "for_photo": true}))
                        } else {
                            Err(error)
                        }
                    }
                }
            }
            Command::PlaceExposure { input, source_generation, film, paper, mut params, reference_path } => {
                let started = Instant::now();
                params.prep.validate().map_err(anyhow::Error::msg)?;
                params.io.raw_white_balance.validate()?;
                params.io.input_interpretation.validate()?;
                ensure!(params.io.upscale_factor.is_finite()
                    && (0.1..=1.0).contains(&params.io.upscale_factor), "Invalid working resolution");
                ensure!(RgbColourspace::find(&params.io.output_color_space).is_some(),
                    "Unknown output colour space: {}", params.io.output_color_space);
                let source = self.source.as_ref().context("Open a photograph and wait for its preview before placing exposure")?;
                ensure!(self.source_generation == source_generation
                    && source.serves(self.first_view)
                    && source.current(&input, params.io.raw_white_balance, params.io.lens_correction,
                                      &params.io.input_interpretation, LightFrame::requested(&params).as_ref()),
                    "The photograph or RAW settings changed; wait for its current preview and try again");
                let wb_matrix = source.wb_matrix();
                let reference = placement_reference(&reference_path, &source.image)?;
                params.io.apply_input_colour(&source.colour);
                ensure!(RgbColourspace::find(&params.io.input_color_space).is_some(),
                    "Unknown input colour space: {}", params.io.input_color_space);
                image_size::clear(&mut params);
                let key = preview_pipeline_cache_key(&film, &paper, &params);
                // Borrow the calibrated look when possible, but keep all
                // placement work local. Save must still see the last preview.
                let mut pipeline = match self.pipelines.peek(&key) {
                    Some(pipeline) => pipeline.clone().with_params((*params).clone()),
                    None => build_pipeline(data, &film, &paper, &params)?,
                };
                pipeline = pipeline.with_input_wb_matrix(wb_matrix);
                if let Some(metering) = &self.metering {
                    pipeline = pipeline.with_metering_preview(metering.clone());
                }
                self.refresh_backend();
                let backend = self.backend.get_or_insert_with(spektrafilm_gpu::select_backend);
                let placement = self.source.as_mut().unwrap().unhealed(|image| {
                    spektrafilm_core::exposure_placement::place_exposure(&pipeline, image, &reference, backend.as_ref())
                }).map_err(anyhow::Error::msg)?;
                let mut result = serde_json::to_value(placement)?;
                result["elapsed_ms"] = json!(started.elapsed().as_secs_f64() * 1000.0);
                Ok(result)
            }
            Command::Save {
                render_id,
                output,
                save_options,
                crop_after_post,
                border,
                border_options,
                instagram,
                crop,
                rotate_cw,
                flip,
                fit,
                vignette,
            } => {
                let Rendered {
                    id,
                    source,
                    film,
                    encoding,
                    post,
                    vignette: rendered_vignette,
                    image,
                    ..
                } = self.output.as_mut().context("No preview to save")?;
                let vig = vignette.unwrap_or(*rendered_vignette).clamped();
                let (encoding, encoded) = (*encoding, encoding.encoded);
                ensure!(
                    *id == render_id,
                    "The preview changed; wait for the current render and try again"
                );
                ensure!(
                    source != &output,
                    "Choose a different output path to preserve the source"
                );
                if let Some(crop) = &crop {
                    crop.validate()?;
                }
                save_options.check(&output)?;
                let metadata = spektrafilm_io::read_metadata(source);
                // The render is the unclipped scan; Post, crop, border and resize
                // work on it as the file will hold it. Clipping in place keeps
                // memory flat, and the display clips the same way.
                spektrafilm_core::pipeline::clip_to_display(image, encoded);
                let image = &*image;
                let mut adjusted_before = (crop_after_post && !post.is_identity())
                    .then(|| PostProcess::new(post, encoded, encoding.space.name).applied(image));
                // Crop in the unrotated orientation, then flip and rotate, then add the border.
                let mut cropped = crop.map(|crop| {
                    let src = adjusted_before.as_ref().unwrap_or(image);
                    crop.apply(src)
                });
                let mut adjusted = (!crop_after_post && !post.is_identity()).then(|| {
                    let src = cropped
                        .as_ref()
                        .or(adjusted_before.as_ref())
                        .unwrap_or(image);
                    PostProcess::new(post, encoded, encoding.space.name).applied(src)
                });
                // Apply vignette in place when an owned copy already exists to avoid
                // duplicating a full-resolution float frame (~290 MB at 24 MP).
                let vignetted = if !vig.is_identity() {
                    if let Some(buf) = adjusted
                        .as_mut()
                        .or(cropped.as_mut())
                        .or(adjusted_before.as_mut())
                    {
                        vignette::apply_image(buf, &vig, encoding);
                        None
                    } else {
                        let mut out = image.clone();
                        vignette::apply_image(&mut out, &vig, encoding);
                        Some(out)
                    }
                } else {
                    None
                };
                let image = vignetted
                    .as_ref()
                    .or(adjusted.as_ref())
                    .or(cropped.as_ref())
                    .or(adjusted_before.as_ref())
                    .unwrap_or(image);
                let rotated = (flip || rotate_cw.rem_euclid(4) != 0)
                    .then(|| image.clone().flipped_rotated_cw(flip, rotate_cw));
                let image = rotated.as_ref().unwrap_or(image);
                let bordered = match border {
                    Some(style) => {
                        let bordered =
                            add_border(image, style, &border_options, film, encoding, data)?;
                        Some(if instagram {
                            extend_for_instagram(&bordered, style, &border_options, encoding)
                        } else {
                            bordered
                        })
                    }
                    None => None,
                };
                let image = bordered.as_ref().unwrap_or(image);
                let resized = fit.and_then(|fit| resize::fit(image, fit, encoding));
                let image = resized.as_ref().unwrap_or(image);
                // Saved in the preview's space, the file holds the render's
                // values. Another space gets the preview's colours, clipped to
                // the smaller of the two gamuts (relative colorimetric).
                let space = RgbColourspace::find(&save_options.color_space)
                    .with_context(|| format!("Unknown colour space: {}", save_options.color_space))?;
                let converted = (space.name != encoding.space.name).then(|| {
                    let mut converted = image.clone();
                    convert_output(&mut converted, encoding.space.name, space.name, encoded);
                    converted
                });
                let image = converted.as_ref().unwrap_or(image);
                let save_options = spektrafilm_io::save::SaveOptions { linear: !encoded, ..save_options };
                spektrafilm_io::save::save_image_with_options(image, &output, metadata.as_ref(), &save_options)?;
                Ok(json!({"saved": output}))
            }
            Command::ExportTiled {
                input,
                film,
                paper,
                mut params,
                output,
                save_options,
                crop_after_post,
                border,
                border_options,
                instagram,
                crop,
                rotate_cw,
                flip,
                fit,
                target_tile_pixels,
                max_halo,
                progress,
                cancel_path,
                repairs,
                dodge_burn,
            } => {
                spektrafilm_core::dodge_burn::validate(&dodge_burn).map_err(anyhow::Error::msg)?;
                // Release cached preview working copies & GPU film cache before
                // full-resolution tiled export so low-RAM phones keep headroom.
                self.output = None;
                self.scaled = None;
                self.interactive = None;
                self.prepared_photo = Default::default();
                self.prepared_interactive = Default::default();
                self.thumbnail_source = None;
                self.thumbnail_wb_sources.clear();
                self.negative_frame = None;
                self.negative_reading = None;
                self.edge_guide = None;
                self.edge_brushes.clear();
                self.mask_source = None;
                self.source = None;
                self.beside = None;
                self.metering = None;
                self.lab_meter = None;
                self.refresh_backend();
                let backend = self.backend.get_or_insert_with(spektrafilm_gpu::select_backend);
                backend.release_film_cache();
                let default_pixels = if backend.is_gpu() {
                    spektrafilm_core::tiled_export::DEFAULT_GPU_TILE_PIXELS
                } else {
                    spektrafilm_core::tiled_export::DEFAULT_CPU_TILE_PIXELS
                };
                let target_pixels = target_tile_pixels.unwrap_or(default_pixels).max(65_536);
                let halo_cap = max_halo.unwrap_or(spektrafilm_core::tiled_export::DEFAULT_MAX_TILE_HALO);
                let post = std::mem::take(&mut params.post);
                let vignette = std::mem::take(&mut params.vignette);
                let finish = spektrafilm_core::tiled_export::ExportFinish {
                    post,
                    vignette,
                    crop,
                    crop_after_post,
                    flip,
                    rotate_cw,
                    border,
                    border_options,
                    instagram,
                    fit,
                    save_options,
                };
                let report = spektrafilm_core::tiled_export::export_tiled_to_file_with_progress(
                    &input,
                    &output,
                    &film,
                    &paper,
                    *params,
                    &repairs,
                    DodgeBurn::new(&dodge_burn),
                    finish,
                    data,
                    backend.as_ref(),
                    target_pixels,
                    halo_cap,
                    |stage, done, total| {
                        if progress {
                            on_progress(stage, done, total);
                        }
                    },
                    || cancel_path.as_ref().is_some_and(|p| p.exists()),
                )?;
                Ok(json!({
                    "saved": output,
                    "source_width": report.source_width,
                    "source_height": report.source_height,
                    "output_width": report.output_width,
                    "output_height": report.output_height,
                    "source_kind": report.source_kind,
                    "backend": report.backend,
                    "total_tiles": report.total_tiles,
                    "tile_width": report.tile_width,
                    "tile_height": report.tile_height,
                    "halo": report.halo,
                    "two_pass_usm": report.two_pass_usm,
                    "decode_ms": report.decode_ms,
                    "pass1_ms": report.pass1_ms,
                    "render_ms": report.render_ms,
                    "finish_ms": report.finish_ms,
                    "elapsed_ms": report.elapsed_ms,
                }))
            }
            Command::BorderPreview {
                film,
                format,
                px_per_mm,
                output,
            } => {
                let started = Instant::now();
                ensure!(
                    px_per_mm.is_finite() && (4.0..=150.0).contains(&px_per_mm),
                    "Invalid px_per_mm: {px_per_mm}"
                );
                let format = match format.as_str() {
                    "full" => spektrafilm_io::border::FilmFormat::Full,
                    "half" => spektrafilm_io::border::FilmFormat::Half,
                    _ => bail!("Unknown 35mm format: {format}"),
                };
                let strip = spektrafilm_io::film35::Strip::load(data, &film, format)?;
                let image = strip.preview(px_per_mm);
                if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("Creating directory for {}", output.display()))?;
                }
                let tmp = output.with_extension("png.tmp");
                if let Err(err) = image.save_with_format(&tmp, image::ImageFormat::Png) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err).with_context(|| format!("Writing {}", tmp.display()));
                }
                if let Err(err) = std::fs::rename(&tmp, &output) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err).with_context(|| {
                        format!("Renaming {} to {}", tmp.display(), output.display())
                    });
                }
                Ok(json!({
                    "width": image.width(),
                    "height": image.height(),
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            Command::FilmBorderPreview {
                width,
                height,
                seed,
                output,
            } => {
                let started = Instant::now();
                ensure!(
                    (16..=4096).contains(&width) && (16..=4096).contains(&height),
                    "Invalid film border preview size: {width}x{height}"
                );
                let image = spektrafilm_io::film120::Film120Frame::preview(width, height, seed);
                if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent)
                        .with_context(|| format!("Creating directory for {}", output.display()))?;
                }
                let tmp = output.with_extension("png.tmp");
                if let Err(err) = image.save_with_format(&tmp, image::ImageFormat::Png) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err).with_context(|| format!("Writing {}", tmp.display()));
                }
                if let Err(err) = std::fs::rename(&tmp, &output) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err).with_context(|| {
                        format!("Renaming {} to {}", tmp.display(), output.display())
                    });
                }
                Ok(json!({
                    "width": image.width(),
                    "height": image.height(),
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                }))
            }
            Command::Render {
                input,
                source_generation,
                film,
                paper,
                mut params,
                limit_preview,
                preview_path,
                interactive_scale,
                screen_side,
                crop,
                max_source_pixels,
                retain_output,
                repairs,
                dodge_burn,
            } => {
                let started = Instant::now();
                spektrafilm_core::dodge_burn::validate(&dodge_burn).map_err(anyhow::Error::msg)?;
                ensure!(
                    params.io.upscale_factor.is_finite()
                        && (0.1..=1.0).contains(&params.io.upscale_factor),
                    "Invalid working resolution"
                );
                ensure!(
                    interactive_scale.is_none_or(|s| s.is_finite() && s > 0.0),
                    "Invalid interactive scale"
                );
                // The preview space: the app sends the export's colour space,
                // so the preview judges the export's gamut.
                ensure!(
                    RgbColourspace::find(&params.io.output_color_space).is_some(),
                    "Unknown output colour space: {}",
                    params.io.output_color_space
                );
                params.io.raw_white_balance.validate()?;
                params.settings.serial_grain = false;
                params.prep.validate().map_err(anyhow::Error::msg)?;
                // Applied to the display and on save, so the pipeline runs without them.
                let post = std::mem::take(&mut params.post);
                let vignette = std::mem::take(&mut params.vignette).clamped();
                let wb = params.io.raw_white_balance;
                let lens = params.io.lens_correction;
                let interpretation = params.io.input_interpretation.clone();
                interpretation.validate()?;
                let max_pixels = if limit_preview {
                    max_source_pixels.or_else(default_preview_max_source_pixels).unwrap_or(0)
                } else {
                    0
                };
                self.load_source(&input, source_generation, wb, lens, interpretation, 0, max_pixels, &params)?;
                self.heal(&repairs);
                let flat_answer = self.source.as_ref().unwrap().flat_answer();
                let source_entry = self.source.as_ref().unwrap();
                let (source_width, source_height) = source_entry.full;
                let source_reduced = source_entry.is_reduced();
                let source_first_view = source_entry.first_view;
                let Source { image: source, colour: input_colour, .. } = source_entry;
                // RAW and decoded files are the engine's linear sRGB; manual
                // pass-through keeps the params' input fields, as 0.8 did.
                params.io.apply_input_colour(input_colour);
                if params.camera.auto_exposure && self.metering.is_none() {
                    self.metering = Some(source_entry.metering_preview());
                }
                let source_img_size = (source.width, source.height);
                // The uncapped frame an export develops, and the photograph the
                // crop cuts from it; an invalid or too-large request fails here,
                // before anything is allocated at that size.
                let size = image_size::resolve(&params, (source_width, source_height), crop.as_ref())?;
                image_size::clear(&mut params);
                // The photograph's preview, at most 12 MP if limited; an
                // interactive render is a smaller frame of it that never
                // enlarges the source. A bounded preview source also caps
                // settled previews so we never upscale a 4 MP working copy.
                let photo_dimensions = preview_cap(size.working, limit_preview);
                let screen_scale = screen_side.filter(|_| interactive_scale.is_none()).and_then(|side| screen_scale(photo_dimensions, side));
                let interactive_scale = interactive_scale.or(screen_scale);
                let dimensions = match interactive_scale.filter(|&s| s < 1.0) {
                    Some(s) => interactive_dimensions(photo_dimensions, s, source_img_size),
                    None if source_reduced => interactive_dimensions(photo_dimensions, 1.0, source_img_size),
                    None => photo_dimensions,
                };
                let retain = match retain_output {
                    Some(v) => v,
                    None => !(limit_preview && default_preview_rgba8()),
                };
                // The resolved size, not the crop: panning a crop, or any crop
                // with the same working size, reuses the render.
                let render_key = json!({
                    "input": input, "source_generation": source_generation, "film": film,
                    "paper": paper, "params": params, "limit_preview": limit_preview,
                    "interactive_scale": interactive_scale, "working": size.working,
                    "dimensions": dimensions, "repairs": repairs, "dodge_burn": dodge_burn,
                });
                let reused = self.output.take().filter(|last| last.key == render_key);
                if let Some(last) = reused {
                    let (width, height) = match &preview_path {
                        Some(path) => write_display(&last.image, last.encoding, &post, path)?,
                        None => (last.image.width as usize, last.image.height as usize),
                    };
                    let mut response = last.response.clone();
                    response["width"] = json!(width);
                    response["height"] = json!(height);
                    // Edge rounding moves the crop's pixels with its position.
                    response["photo_crop_width"] = json!(size.photo.0);
                    response["photo_crop_height"] = json!(size.photo.1);
                    response["elapsed_ms"] = json!(started.elapsed().as_secs_f64() * 1000.0);
                    self.output = Some(Rendered {
                        id: request.id,
                        post,
                        vignette,
                        ..last
                    });
                    return Ok(response);
                }
                let key = preview_pipeline_cache_key(&film, &paper, &params);
                let before_build = started.elapsed();
                let (calibrated, cached_pipeline) =
                    self.pipelines.get_or_build(&key, true, || build_pipeline(data, &film, &paper, &params))?;
                let mut pipeline = calibrated.clone().with_params((*params).clone());
                let pipeline_ms = (started.elapsed() - before_build).as_secs_f64() * 1000.0;
                if let Some(metering) = &self.metering {
                    pipeline = pipeline.with_metering_preview(metering.clone());
                }
                // The tone graph's histogram: the photograph's film exposure,
                // from the metering frame (the whole frame, before spatial effects).
                // Prep's exposure is a uniform gain, so it shifts the stops like
                // the camera's; its other controls reshape them, so then the
                // frame goes through Prep and is counted as exposed.
                let histogram = if params.workflow.converts_film() {
                    // A negative: the film density the converter reads,
                    // as the exposure that made it on the film's neutral
                    // axis, on the same stops. Nothing shifts it.
                    let metering = self
                        .metering
                        .get_or_insert_with(|| source_entry.metering_preview());
                    let stops_key = format!(
                        "negative|{}|{source_generation}|{}|{}",
                        input.display(),
                        key,
                        serde_json::to_string(&params.film_render)?,
                    );
                    if self.film_stops.as_ref().is_none_or(|(old, _)| old != &stops_key) {
                        self.film_stops = Some((stops_key, spektrafilm_core::negative::film_stops(&pipeline, metering)));
                    }
                    let counts = spektrafilm_core::tone_curve::film_histogram(&self.film_stops.as_ref().unwrap().1, 0.0, 128);
                    json!({"stops": spektrafilm_core::tone_curve::STOPS, "ev": 0.0, "counts": counts})
                } else {
                    let metering = self
                        .metering
                        .get_or_insert_with(|| source_entry.metering_preview());
                    let ae = if params.camera.auto_exposure { pipeline.metering_film_raw(metering).1 } else { 0.0 };
                    let reshaped = !spektrafilm_core::prep::PrepParams { exposure_ev: 0.0, ..params.prep }.is_identity();
                    let mut stops_key = format!("{}|{source_generation}|{}", input.display(), key);
                    if reshaped {
                        stops_key += &format!("|{:?}|{ae}|{}", params.prep, params.camera.exposure_compensation_ev);
                    }
                    if self.film_stops.as_ref().is_none_or(|(old, _)| old != &stops_key) {
                        let raw = if reshaped {
                            pipeline.metering_film_raw_prepared(metering, ae).map_err(anyhow::Error::msg)?
                        } else {
                            pipeline.metering_film_raw(metering).0
                        };
                        self.film_stops = Some((stops_key, spektrafilm_core::tone_curve::raw_stops(&raw)));
                    }
                    let ev = if reshaped { 0.0 } else { ae + params.camera.exposure_compensation_ev as f64 + params.prep.exposure_ev as f64 };
                    let counts = spektrafilm_core::tone_curve::film_histogram(&self.film_stops.as_ref().unwrap().1, ev, 128);
                    json!({"stops": spektrafilm_core::tone_curve::STOPS, "ev": ev, "counts": counts})
                };
                if params.lab_scan.active {
                    let metering = self
                        .metering
                        .get_or_insert_with(|| source_entry.metering_preview());
                    let ae = if !params.workflow.converts_film() && params.camera.auto_exposure {
                        pipeline.metering_film_raw(metering).1
                    } else {
                        0.0
                    };
                    let meter_key = format!(
                        "lab|{}|{source_generation}|{}|{}|{}|{}|{}",
                        input.display(),
                        film,
                        params.workflow.route,
                        serde_json::to_string(&params.prep)?,
                        serde_json::to_string(&params.camera)?,
                        serde_json::to_string(&params.film_render)?,
                    );
                    if self.lab_meter.as_ref().is_none_or(|(old, _)| old != &meter_key) {
                        let m = std::sync::Arc::new(pipeline.meter_lab_scan(metering, ae));
                        self.lab_meter = Some((meter_key, m));
                    }
                    if let Some((_, m)) = &self.lab_meter {
                        pipeline = pipeline.with_lab_meter(std::sync::Arc::clone(m));
                    }
                }
                pipeline = pipeline.with_dodge_burn(self.prepare_dodge_burn(&dodge_burn, &params));
                self.refresh_backend();
                let source_entry = self.source.as_ref().unwrap();
                let wb_matrix = source_entry.wb_matrix();
                let source = &source_entry.image;
                let input_colour = source_entry.colour.clone();
                let lens_support = source_entry.lens_support.clone();
                // The grain, the glare and the scanner's blurs keep the size
                // they have in the export, however small this frame is.
                pipeline = pipeline.with_pixel_scale(export_scale(dimensions, size.working));
                let is_full_unscaled = dimensions == (source.width, source.height);
                let working = if dimensions == photo_dimensions {
                    pipeline = pipeline.with_prepared_frame(self.prepared_photo.clone()).with_film_cache(0, self.source_loads);
                    if is_full_unscaled {
                        pipeline = pipeline.with_input_wb_matrix(wb_matrix);
                        self.scaled = None;
                        source
                    } else {
                        working_source_with_matrix(
                            source,
                            &mut self.scaled,
                            dimensions,
                            rescale_preview_input_fast_with_matrix,
                            wb_matrix,
                        )
                    }
                } else {
                    pipeline = pipeline.with_prepared_frame(self.prepared_interactive.clone()).with_film_cache(1, self.source_loads);
                    if is_full_unscaled {
                        pipeline = pipeline.with_input_wb_matrix(wb_matrix);
                        self.interactive = None;
                        source
                    } else {
                        working_source_with_matrix(
                            source,
                            &mut self.interactive,
                            dimensions,
                            downsample_area_with_matrix,
                            wb_matrix,
                        )
                    }
                };
                let backend = self
                    .backend
                    .get_or_insert_with(spektrafilm_gpu::select_backend);
                let encoding = Encoding::new(&params.io.output_color_space, params.io.output_cctf_encoding);
                let slide_scan = !pipeline.params.lab_scan.active && pipeline.params.io.scan_film && pipeline.film.is_positive();

                // Preview-only sRGB renders that don't need a retained float
                // scan read back 4 B/px RGBA8 directly from the GPU, skipping
                // the 12 B/px float readback and CPU tone-pack pass.
                let gpu_rgba8 = if !retain
                    && !slide_scan
                    && preview_path.is_some()
                    && dimensions.0 as usize <= DISPLAY_MAX_DIM
                    && dimensions.1 as usize <= DISPLAY_MAX_DIM
                    && pipeline.display_on_gpu(backend.as_ref())
                {
                    let display_post = (!post.is_identity()).then(|| {
                        std::sync::Arc::new(
                            PostProcess::new(&post, encoding.encoded, encoding.space.name).display(),
                        )
                    });
                    let chain_out = spektrafilm_gpu::ChainOutput::Rgba8 {
                        encoded: encoding.encoded,
                        post: display_post,
                    };
                    pipeline
                        .submit_resident(working, None, backend.as_ref(), chain_out, Box::new(|| {}))
                        .and_then(|pending| match pipeline.try_finish_submitted(pending, backend.as_ref()) {
                            Ok(spektrafilm_gpu::ChainResult::Rgba8 { width, height, rgba }) => {
                                Some((width, height, rgba, backend.name().to_owned()))
                            }
                            Ok(_) => None,
                            Err(err) => {
                                eprintln!("WARN GPU RGBA8 preview failed ({err}); falling back to CPU");
                                None
                            }
                        })
                } else {
                    None
                };

                if let Some((width, height, rgba, used_backend)) = gpu_rgba8 {
                    std::fs::write(preview_path.as_ref().unwrap(), &rgba)
                        .context("Writing preview buffer")?;
                    self.output = None;
                    return Ok(json!({
                        "width": width, "height": height, "output_width": width, "output_height": height,
                        "photo_width": photo_dimensions.0, "photo_height": photo_dimensions.1,
                        "working_width": size.working.0, "working_height": size.working.1,
                        "photo_crop_width": size.photo.0, "photo_crop_height": size.photo.1,
                        "source_width": source_width, "source_height": source_height,
                        "export_resolution": false,
                        "raw": spektrafilm_io::is_raw(&input), "backend": used_backend,
                        "input_colour": input_colour,
                        "lens_correction_supported": lens_support.any(),
                        "lens_correction_lens": lens_support.database_lens(),
                        "lens_correction_distortion": lens_support.parts().distortion,
                        "lens_correction_vignetting": lens_support.parts().vignetting,
                        "flat_field": flat_answer,
                        "output_color_space": encoding.space.name,
                        "display_color_space": DisplaySpace::of(encoding).name(),
                        "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                        "film_histogram": histogram,
                        "cached_pipeline": cached_pipeline, "pipeline_ms": pipeline_ms,
                    "screen_frame": screen_scale.is_some(),
                        "gpu_rgba8": true,
                    }));
                }

                let (output, used_backend) = if slide_scan {
                    pipeline.process_with_backend(working.clone(), backend.as_ref())
                } else {
                    pipeline
                        .process_resident_borrowed(working, backend.as_ref())
                        .map(|output| (output, backend.name()))
                        .unwrap_or_else(|| pipeline.process_with_backend(working.clone(), backend.as_ref()))
                };
                let (width, height) = match &preview_path {
                    Some(path) => write_display(&output, encoding, &post, path)?,
                    None => (output.width as usize, output.height as usize),
                };
                // At the uncapped working size the output is byte-identical to
                // a Fast (GPU) export, so the app can save it instead of
                // rendering again. The display proxy's limit doesn't matter:
                // Save uses this float output.
                let export_resolution = !source_reduced && !source_first_view && (output.width, output.height) == size.working;
                let response = json!({
                    "width": width, "height": height, "output_width": output.width, "output_height": output.height,
                    "photo_width": photo_dimensions.0, "photo_height": photo_dimensions.1,
                    "working_width": size.working.0, "working_height": size.working.1,
                    "photo_crop_width": size.photo.0, "photo_crop_height": size.photo.1,
                    "source_width": source_width, "source_height": source_height,
                    "export_resolution": export_resolution,
                    "raw": spektrafilm_io::is_raw(&input), "backend": used_backend,
                    "input_colour": input_colour,
                    "lens_correction_supported": lens_support.any(),
                    "lens_correction_lens": lens_support.database_lens(),
                    "lens_correction_distortion": lens_support.parts().distortion,
                    "lens_correction_vignetting": lens_support.parts().vignetting,
                    "flat_field": flat_answer,
                    "output_color_space": encoding.space.name,
                    "display_color_space": DisplaySpace::of(encoding).name(),
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.0,
                    "film_histogram": histogram,
                    "cached_pipeline": cached_pipeline, "pipeline_ms": pipeline_ms,
                    "screen_frame": screen_scale.is_some(),
                });
                self.output = if retain && !source_first_view {
                    Some(Rendered {
                        id: request.id,
                        key: render_key,
                        response: response.clone(),
                        source: input,
                        film,
                        encoding,
                        post,
                        vignette,
                        image: output,
                    })
                } else {
                    None
                };
                Ok(response)
            }
        }
    }
}

/// References are small, upright, complete camera frames. Decode their ICC/
/// transfer metadata through the same colour-managed loader as other images;
/// the solver receives linear sRGB, never encoded PNG samples mistaken for light.
fn placement_reference(path: &Path, source: &ImageBuf) -> Result<ImageBuf> {
    let metadata = std::fs::metadata(path).context("Reading camera-preview reference")?;
    ensure!(metadata.is_file() && metadata.len() <= 32 * 1024 * 1024,
        "The camera-preview reference must be a PNG smaller than 32 MB");
    let reader = image::ImageReader::open(path)?.with_guessed_format()?;
    ensure!(reader.format() == Some(image::ImageFormat::Png), "The camera-preview reference must be a PNG");
    let (width, height) = reader.into_dimensions()?;
    ensure!((2..=2048).contains(&width) && (2..=2048).contains(&height),
        "The camera-preview reference must be between 2 and 2048 pixels on each side");
    let reference = spektrafilm_io::load_image(path, spektrafilm_io::Formats::Any)?;
    let aspect = reference.width as f64 / reference.height as f64;
    let source_aspect = source.width as f64 / source.height as f64;
    ensure!((aspect / source_aspect - 1.0).abs() <= 0.02,
        "The camera-preview reference must show the whole photograph with matching orientation");
    ensure!(reference.data.iter().all(|v| v.is_finite()), "The camera-preview reference contains invalid pixels");
    Ok(reference)
}

/// What a light frame read for a flat field depends on: the file (its size
/// and last change) and how it is decoded, which is how its scans are. (A
/// RAW's white balance mixes into its colours through the camera matrix, so
/// it changes the map; a preset keeps a negative's, so preset tiles share
/// the light frame read.)
fn light_frame_key(light: &Path, params: &RuntimeParams) -> String {
    let changed = LightFrame::new(light).stamp;
    let io = &params.io;
    format!(
        "{}|{changed:?}|{:?}|{:?}|{}|{}|{}",
        light.display(),
        io.raw_white_balance,
        io.lens_correction,
        serde_json::to_string(&io.input_interpretation).unwrap_or_default(),
        io.input_color_space,
        io.input_cctf_decoding,
    )
}

/// A negative's picture bounds from a request, checked; the default
/// without them.
fn picture_bounds(bounds: Option<[f64; 4]>) -> Result<spektrafilm_core::negative::PictureBounds> {
    bounds.map_or(Ok(Default::default()), |b| spektrafilm_core::negative::PictureBounds::new(b).map_err(anyhow::Error::msg))
}

/// A request line. Params from before `io.input_interpretation` keep the
/// meaning of their input fields; see `infer_input_interpretation`.
fn parse_request(line: &str) -> Result<Request> {
    let mut value: Value = serde_json::from_str(line)?;
    if let Some(params) = value.get_mut("params") {
        spektrafilm_core::params::infer_input_interpretation(params);
    }
    Ok(serde_json::from_value(value)?)
}

/// Writes the preview for the app as raw RGBA, avoiding PNG compression on
/// every slider edit. Save keeps the float output, independent of this proxy.
/// The bytes are in `DisplaySpace::of(encoding)`.
fn write_display(
    image: &ImageBuf,
    encoding: Encoding,
    post: &PostParams,
    path: &Path,
) -> Result<(usize, usize)> {
    let post = (!post.is_identity()).then(|| PostProcess::new(post, encoding.encoded, encoding.space.name));
    let (width, height, bytes) =
        display_rgba_with_post(image, DISPLAY_MAX_DIM, encoding, post.as_ref());
    std::fs::write(path, bytes).context("Writing preview buffer")?;
    Ok((width, height))
}

/// A calibrated pipeline for `film` printed on `paper` (or scanned).
fn build_pipeline(data: &Path, film: &str, paper: &str, params: &RuntimeParams) -> Result<Pipeline> {
    let film_profile = profile::load_profile_by_name(data, film)?;
    // A negative is converted and printed, never scanned as film.
    let scanned = params.io.scan_film && !params.workflow.converts_film();
    let print_profile = profile::load_profile_by_name(data, if scanned { film } else { paper })?;
    let mut params = params.clone();
    params.io.scan_film = scanned;
    Pipeline::new_with_spectral(film_profile, print_profile, params, data).map_err(anyhow::Error::msg)
}

/// The source at `dimensions`. A resampled copy is kept until the source or
/// the size changes, so ordinary edits don't resample the full image again.
#[cfg(test)]
fn working_source<'a>(
    source: &'a ImageBuf,
    scaled: &'a mut Option<((u32, u32), ImageBuf)>,
    dimensions: (u32, u32),
    resample: fn(&ImageBuf, (u32, u32)) -> ImageBuf,
) -> &'a ImageBuf {
    if dimensions == (source.width, source.height) {
        *scaled = None;
        return source;
    }
    if scaled.as_ref().is_none_or(|(size, _)| *size != dimensions) {
        *scaled = None; // release the previous size before allocating
        *scaled = Some((dimensions, resample(source, dimensions)));
    }
    &scaled.as_ref().unwrap().1
}

/// [`working_source`], passing an optional white-balance adjustment matrix to
/// the resampler so the matrix is fused on the fly with zero extra copy.
fn working_source_with_matrix<'a>(
    source: &'a ImageBuf,
    scaled: &'a mut Option<((u32, u32), ImageBuf)>,
    dimensions: (u32, u32),
    resample: fn(&ImageBuf, (u32, u32), Option<[[f64; 3]; 3]>) -> ImageBuf,
    matrix: Option<[[f64; 3]; 3]>,
) -> &'a ImageBuf {
    debug_assert_ne!(dimensions, (source.width, source.height));
    if scaled.as_ref().is_none_or(|(size, _)| *size != dimensions) {
        *scaled = None; // release the previous size before allocating
        *scaled = Some((dimensions, resample(source, dimensions, matrix)));
    }
    &scaled.as_ref().unwrap().1
}

fn process_stats(backend: Option<&str>) -> Value {
    let mut vm_hwm_kib: Option<u64> = None;
    let mut vm_rss_kib: Option<u64> = None;
    let mut vm_peak_kib: Option<u64> = None;
    let mut rss_anon_kib: Option<u64> = None;
    let mut rss_file_kib: Option<u64> = None;
    let mut rss_shmem_kib: Option<u64> = None;
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        let parse_kib = |line: &str| -> Option<u64> {
            line.split_whitespace().nth(1)?.parse::<u64>().ok()
        };
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmHWM:") {
                vm_hwm_kib = parse_kib(&format!("VmHWM: {rest}"));
            } else if let Some(rest) = line.strip_prefix("VmRSS:") {
                vm_rss_kib = parse_kib(&format!("VmRSS: {rest}"));
            } else if let Some(rest) = line.strip_prefix("VmPeak:") {
                vm_peak_kib = parse_kib(&format!("VmPeak: {rest}"));
            } else if let Some(rest) = line.strip_prefix("RssAnon:") {
                rss_anon_kib = parse_kib(&format!("RssAnon: {rest}"));
            } else if let Some(rest) = line.strip_prefix("RssFile:") {
                rss_file_kib = parse_kib(&format!("RssFile: {rest}"));
            } else if let Some(rest) = line.strip_prefix("RssShmem:") {
                rss_shmem_kib = parse_kib(&format!("RssShmem: {rest}"));
            }
        }
    }
    json!({
        "pid": std::process::id(),
        "backend": backend,
        "vm_hwm_kib": vm_hwm_kib,
        "vm_rss_kib": vm_rss_kib,
        "vm_peak_kib": vm_peak_kib,
        "rss_anon_kib": rss_anon_kib,
        "rss_file_kib": rss_file_kib,
        "rss_shmem_kib": rss_shmem_kib,
    })
}

/// Extracts an integer-pixel RGBA8 patch centered at normalized displayed
/// coordinate `(norm_x, norm_y)` honoring `crop`, `rotation` (CW quarter
/// turns), and horizontal `flip` (matching Android `Crop.displayMatrix`).
#[allow(clippy::too_many_arguments)]
fn extract_loupe_patch_from_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    crop: Option<&Crop>,
    rotation: i32,
    flip: bool,
    norm_x: f64,
    norm_y: f64,
    patch_side: u32,
) -> spektrafilm_math::grain_loupe::LoupePatch {
    let side = patch_side.clamp(8, 256);
    let turns = rotation.rem_euclid(4);
    let odd = turns % 2 == 1;
    let angle = crop.map_or(0.0, |c| c.angle);
    let straightened = angle.abs() > 1e-6;
    let (cx0, cy0, cw, ch) = match crop {
        Some(c) if !straightened => c.pixels(width, height),
        Some(c) => {
            let (sw, sh) = c.straightened_size(width, height);
            (0, 0, sw, sh)
        }
        None => (0, 0, width, height),
    };
    let (ow, oh) = if odd { (ch, cw) } else { (cw, ch) };
    let cx_px = ((norm_x.clamp(0.0, 1.0) * ow as f64).floor() as i32).clamp(0, ow as i32 - 1);
    let cy_px = ((norm_y.clamp(0.0, 1.0) * oh as f64).floor() as i32).clamp(0, oh as i32 - 1);
    let half = (side / 2) as i32;
    let x0 = if side >= ow { 0 } else { (cx_px - half).clamp(0, (ow - side) as i32) };
    let y0 = if side >= oh { 0 } else { (cy_px - half).clamp(0, (oh - side) as i32) };

    let (sin_a, cos_a) = (-angle * std::f64::consts::PI / 180.0).sin_cos();
    let half_w = width as f64 * 0.5;
    let half_h = height as f64 * 0.5;
    let crop_ox = crop.map_or(0.0, |c| c.x * width as f64);
    let crop_oy = crop.map_or(0.0, |c| c.y * height as f64);

    let mut out = vec![255u8; (side * side * 4) as usize];
    for py in 0..side {
        let oy = (y0 + py as i32).clamp(0, oh as i32 - 1) as u32;
        for px in 0..side {
            let ox = (x0 + px as i32).clamp(0, ow as i32 - 1) as u32;
            let (mut ux, uy) = match turns {
                0 => (ox as f64, oy as f64),
                1 => (oy as f64, (ch - 1 - ox) as f64),
                2 => ((cw - 1 - ox) as f64, (ch - 1 - oy) as f64),
                _ => ((cw - 1 - oy) as f64, ox as f64),
            };
            if flip {
                ux = (cw - 1) as f64 - ux;
            }
            let (sx, sy) = if straightened {
                let qx = ux + 0.5 + crop_ox - half_w;
                let qy = uy + 0.5 + crop_oy - half_h;
                let rx = qx * cos_a - qy * sin_a + half_w;
                let ry = qx * sin_a + qy * cos_a + half_h;
                (
                    (rx.floor() as i64).clamp(0, width as i64 - 1) as u32,
                    (ry.floor() as i64).clamp(0, height as i64 - 1) as u32,
                )
            } else {
                (
                    (cx0 + ux as u32).min(width - 1),
                    (cy0 + uy as u32).min(height - 1),
                )
            };
            let si = (sy as usize * width as usize + sx as usize) * 4;
            let di = ((py * side + px) * 4) as usize;
            out[di] = rgba[si];
            out[di + 1] = rgba[si + 1];
            out[di + 2] = rgba[si + 2];
            out[di + 3] = 255;
        }
    }
    spektrafilm_math::grain_loupe::LoupePatch {
        width: side,
        height: side,
        rgba: out,
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 3 || args[1] != "--data-dir" {
        bail!("Usage: spektrafilm-native --data-dir PATH");
    }
    let data = PathBuf::from(&args[2]);
    spektrafilm_io::lens::database::use_data_folder(&data);
    let mut session = Session::default();
    let mut stdout = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let id = serde_json::from_str::<Value>(&line)
            .ok()
            .and_then(|v| v["id"].as_u64())
            .unwrap_or(0);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Value> {
            session.handle_with_progress(parse_request(&line)?, &data, &mut |stage, done, total| {
                let update = json!({
                    "id": id,
                    "progress": {"stage": stage, "done": done, "total": total},
                });
                if serde_json::to_writer(&mut stdout, &update).is_ok() {
                    let _ = writeln!(stdout);
                    let _ = stdout.flush();
                }
            })
        }))
        .unwrap_or_else(|_| {
            // A panicked GPU/decoder may have invalidated its cached state.
            session = Session::default();
            Err(anyhow::anyhow!(
                "The image engine failed. Try a different image or settings."
            ))
        });
        let response = match result {
            Ok(result) => json!({"id": id, "result": result}),
            Err(error) => json!({"id": id, "error": format!("{error:#}")}),
        };
        serde_json::to_writer(&mut stdout, &response)?;
        writeln!(stdout)?;
        stdout.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn brightness_reference_is_independent_and_refuses_to_replace_the_photo() {
        let dir = std::env::temp_dir().join(format!("negs-reference-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.png");
        let source = ImageBuf::from_data(4, 2, [0.2, 0.5, 0.8].repeat(8));
        spektrafilm_io::save_image(&source, &input, None).unwrap();
        let before = std::fs::read(&input).unwrap();
        let mut session = Session {
            source_generation: 31,
            output: Some(Rendered { id: 7, key: Value::Null, response: Value::Null,
                source: input.clone(), film: "kodak_gold_200".into(), encoding: Encoding::from(true),
                post: PostParams::default(), vignette: VignetteParams::default(), image: source.clone() }),
            ..Default::default()
        };
        let output = dir.join("reference.png");
        let command = |reference_path| Command::BrightnessReference {
            input: input.clone(), reference_path, expected_width: 4, expected_height: 2,
        };
        let result = session.handle(Request { id: 8, first_view: false, whole_beside: false, command: command(output.clone()) }, Path::new(".")).unwrap();
        assert_eq!((result["usable"].as_bool(), result["width"].as_u64(), result["height"].as_u64()),
            (Some(true), Some(4), Some(2)));
        assert!(session.source.is_none() && !session.pipelines.has_main());
        assert_eq!(session.source_generation, 31);
        let retained = session.output.as_ref().unwrap();
        assert_eq!(retained.id, 7);
        assert_eq!(retained.image.data, source.data);
        let reference = placement_reference(&output, &source).unwrap();
        assert_eq!(reference.width, 4);
        let error = session.handle(Request { id: 9, first_view: false, whole_beside: false, command: command(input.clone()) }, Path::new(".")).unwrap_err();
        assert!(error.to_string().contains("must not replace"));
        assert_eq!(std::fs::read(&input).unwrap(), before);
        let alpha = dir.join("alpha.png");
        image::RgbaImage::from_pixel(4, 2, image::Rgba([128, 128, 128, 255])).save(&alpha).unwrap();
        let unsuitable = session.handle(Request { id: 10, first_view: false, whole_beside: false, command: Command::BrightnessReference {
            input: alpha, reference_path: output, expected_width: 4, expected_height: 2,
        } }, Path::new(".")).unwrap();
        assert_eq!(unsuitable["usable"], false);
        assert_eq!(unsuitable["for_photo"], true);
        assert_eq!(unsuitable["reason"], "Transparent images can’t be matched.");
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn bw_expansion_catalog_keeps_negative_reversal_and_paper_distinct() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let result = catalog(&data).unwrap();
        let profiles = result["profiles"].as_array().unwrap();
        let stock = |id: &str| profiles.iter().find(|p| p["id"] == id).unwrap();
        let film = stock("kodak_trix400_d76_8min");
        let paper = stock("ilford_mgrc_deluxe_grade2");
        assert_eq!(film["paper"], false);
        assert_eq!(film["positive"], false);
        assert_eq!(film["target_print"], paper["id"]);
        assert_eq!(paper["paper"], true);
        assert_eq!(paper["bw"], true);
        assert_eq!(stock("kodak_trix")["positive"], true);
    }
    #[test]
    fn catalog_marks_fotufilm_ports_and_their_sampled_films() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let result = catalog(&data).unwrap();
        let profiles = result["profiles"].as_array().unwrap();
        let provenance = |p: &Value| (p["fotufilm"].as_bool().unwrap(), p["manufacturer_data"].as_bool().unwrap());
        let fotufilm: Vec<_> = profiles.iter().filter(|p| provenance(p).0).collect();
        let sampled: Vec<_> = fotufilm.iter().filter(|p| !provenance(p).1).map(|p| p["id"].as_str().unwrap()).collect();
        assert_eq!(fotufilm.len(), 29);
        assert_eq!(sampled.len(), 8, "{sampled:?}");
        assert!(sampled.contains(&"cinestill_400d") && !sampled.contains(&"fujifilm_superia_200"));
        // Spektrafilm's own profiles are from manufacturer data.
        assert!(profiles.iter().filter(|p| !provenance(p).0).all(|p| provenance(p).1));
    }
    #[test]
    fn catalog_marks_the_negs_built_films() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let result = catalog(&data).unwrap();
        let profiles = result["profiles"].as_array().unwrap();
        let built: Vec<&str> =
            profiles.iter().filter(|p| p["negs_built"].as_bool().unwrap()).map(|p| p["id"].as_str().unwrap()).collect();
        // Exactly the profiles whose metadata version says Negs prepared them.
        let mut expected = Vec::new();
        for entry in std::fs::read_dir(data.join("profiles")).unwrap() {
            let path = entry.unwrap().path();
            let profile: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            if profile["metadata"]["version"].as_str().unwrap_or("").starts_with("negs-") {
                expected.push(path.file_stem().unwrap().to_str().unwrap().to_owned());
            }
        }
        let mut built_sorted: Vec<String> = built.iter().map(|s| s.to_string()).collect();
        built_sorted.sort();
        expected.sort();
        assert_eq!(built_sorted, expected);
        // Neither Fotufilm ports nor spektrafilm's own films, nor the B&W expansion.
        assert!(profiles.iter().filter(|p| p["negs_built"].as_bool().unwrap()).all(|p| !p["fotufilm"].as_bool().unwrap()));
        assert!(!built.contains(&"kodak_portra_400") && !built.contains(&"kodak_trix400_d76_8min"));
    }
    #[test]
    fn presets_import_over_the_current_params_and_export() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let mut session = Session::default();
        let mut current = RuntimeParams::default();
        current.io.photo_long_side_px = Some(2400);
        current.camera.exposure_compensation_ev = 1.0;
        let text = r#"{"simulation": {"film_stock": "kodak_portra_400", "route": "input > film > scan"},
                       "couplers": {"langmuir_donor_k_rgb": [Infinity, 1.0, 1.0]}}"#;
        let imported = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::PresetImport {
            text: text.into(), params: Some(Box::new(current)), film: None, paper: None,
        } }, &data).unwrap();
        // As before the choice of what to save: everything, and no border.
        assert_eq!((&imported["includes"], &imported["border"]), (&Value::Null, &Value::Null));
        assert_eq!(imported["film"], "kodak_portra_400");
        assert_eq!(imported["params"]["io"]["photo_long_side_px"], 2400);
        assert_eq!(imported["params"]["io"]["scan_film"], true);
        assert_eq!(imported["params"]["camera"]["exposure_compensation_ev"], 0.0);
        assert_eq!(imported["params"]["film_render"]["dir_couplers"]["langmuir_donor_k_rgb"][0], Value::Null);
        let params: RuntimeParams = serde_json::from_value(imported["params"].clone()).unwrap();
        let exported = session.handle(Request { id: 2, first_view: false, whole_beside: false, command: Command::PresetExport {
            film: "kodak_portra_400".into(), paper: "kodak_supra_endura".into(), params: Box::new(params), selection: None, border: None,
        } }, &data).unwrap();
        let text = exported["text"].as_str().unwrap();
        assert!(text.contains("Infinity"), "{text}");
        assert!(!text.contains("negs_includes"), "{text}");
        let refused = session.handle(Request { id: 3, first_view: false, whole_beside: false, command: Command::PresetImport {
            text: r#"{"simulation": {"film_stock": "kodak_unknown"}}"#.into(), params: None, film: None, paper: None,
        } }, &data).unwrap_err();
        assert!(refused.to_string().contains("kodak_unknown"), "{refused}");
    }

    /// A choice of settings and a border go into the file, and applying it
    /// to another photograph keeps that one's film and the rest.
    #[test]
    fn a_preset_saves_and_applies_a_choice_of_settings() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let mut session = Session::default();
        let mut ask = |command: Value| {
            let mut command = command;
            command["id"] = json!(1);
            session.handle(serde_json::from_value(command).unwrap(), &data)
        };
        let mut params = RuntimeParams::default();
        params.camera.lens_blur_um = 8.0;
        params.camera.exposure_compensation_ev = 1.0;
        params.prep.contrast = 25.0;
        let exported = ask(json!({"command": "preset_export", "film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": params,
            "selection": {"lab": {"only": ["camera.lens_blur_um"]}, "prep": {"except": []}},
            "border": {"enabled": true, "style": "solid", "color": "#102030"}}))
        .unwrap();
        let text = exported["text"].as_str().unwrap();
        let mut current = RuntimeParams::default();
        current.camera.exposure_compensation_ev = -0.5;
        let imported = ask(json!({"command": "preset_import", "text": text, "params": current,
            "film": "kodak_ektar_100", "paper": "kodak_supra_endura"}))
        .unwrap();
        assert_eq!((imported["film"].as_str(), imported["paper"].as_str()), (Some("kodak_ektar_100"), Some("kodak_supra_endura")));
        assert_eq!(imported["params"]["camera"]["lens_blur_um"], 8.0);
        assert_eq!(imported["params"]["camera"]["exposure_compensation_ev"], -0.5);
        assert_eq!(imported["params"]["prep"]["contrast"], 25.0);
        assert_eq!(imported["prep"], true);
        assert_eq!(imported["includes"]["film"], false);
        assert_eq!(imported["includes"]["lab"], json!({"only": ["camera.lens_blur_um"]}));
        assert_eq!((imported["border"]["style"].as_str(), imported["border"]["color"].as_str()), (Some("white"), Some("#102030")));
        let takes: Vec<&str> = imported["takes"].as_array().unwrap().iter().map(|p| p.as_str().unwrap()).collect();
        assert!(takes.contains(&"camera.lens_blur_um") && takes.contains(&"prep.contrast"), "{takes:?}");
        assert!(!takes.contains(&"camera.exposure_compensation_ev"), "{takes:?}");
        assert!(ask(json!({"command": "preset_export", "film": "kodak_portra_400", "paper": "kodak_portra_endura",
            "params": params, "selection": "lab"}))
        .is_err());
    }

    /// A preset's thumbnail is the thumbnail of what `preset_import` makes of
    /// it over the current params, and it leaves the main render alone.
    #[test]
    fn preset_thumbnails_apply_the_preset_like_preset_import() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-preset-thumbnail-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.png");
        let pixels = (0..48 * 32 * 3).map(|i| ((i * 37) % 255) as spektrafilm_math::Scalar / 255.0).collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(48, 32, pixels), &input, None).unwrap();
        let text = r#"{"simulation": {"film_stock": "kodak_portra_400", "print_paper": "kodak_portra_endura"},
                       "camera": {"exposure_compensation_ev": 1.5}}"#;
        let mut current = RuntimeParams::default();
        current.io.output_color_space = "Display P3".into();
        current.camera.exposure_compensation_ev = -1.0;
        let mut session = Session::default();
        let thumbnail = |session: &mut Session, film: &str, paper: &str, params: RuntimeParams, preset: Option<&str>, name: &str| {
            let preview = dir.join(name);
            let response = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Thumbnail {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: film.into(), paper: paper.into(),
                params: Box::new(params), long_side: 24, preview_path: preview.clone(), crop: None,
                preset: preset.map(str::to_string), reduced_decode: false, decode_only: false, preview_colour_space: false, read_negative: None, auto_negative: None,
            } }, &data).unwrap();
            (response, std::fs::read(preview).unwrap())
        };
        let (response, with_preset) =
            thumbnail(&mut session, "kodak_gold_200", "kodak_supra_endura", current.clone(), Some(text), "preset.rgba");
        assert_eq!((response["width"].as_u64(), response["height"].as_u64()), (Some(24), Some(16)));
        // The photograph's colour space stays; the preset's look comes in.
        assert_eq!(response["display_color_space"], DisplaySpace::Rec2020SrgbTransfer.name());
        let imported = session.handle(Request { id: 2, first_view: false, whole_beside: false, command: Command::PresetImport {
            text: text.into(), params: Some(Box::new(current.clone())), film: None, paper: None,
        } }, &data).unwrap();
        assert_eq!(imported["params"]["camera"]["exposure_compensation_ev"], 1.5);
        let params: RuntimeParams = serde_json::from_value(imported["params"].clone()).unwrap();
        let film = imported["film"].as_str().unwrap();
        let paper = imported["paper"].as_str().unwrap();
        let (_, applied) = thumbnail(&mut session, film, paper, params, None, "applied.rgba");
        assert_eq!(with_preset, applied);
        let (_, plain) = thumbnail(&mut session, "kodak_gold_200", "kodak_supra_endura", current.clone(), None, "plain.rgba");
        assert_ne!(with_preset, plain);

        // A preset without a film develops the photograph's.
        let mut grain = current.clone();
        grain.film_render.grain.amount = 2.0;
        let selection = Selection { lab: Some(spektrafilm_core::preset_selection::Pick::everything()), ..Default::default() };
        let filmless = presets::export("kodak_portra_400", "kodak_portra_endura", &grain, Some(&selection), None, &data).unwrap();
        let (_, with_preset) =
            thumbnail(&mut session, "kodak_ektar_100", "kodak_supra_endura", current.clone(), Some(&filmless), "filmless.rgba");
        let preset = presets::import(&filmless, &data).unwrap();
        let applied = presets::apply_on(&preset, "kodak_ektar_100", "kodak_supra_endura", &current, &data).unwrap();
        assert_eq!(applied.film, "kodak_ektar_100");
        let (_, expected) = thumbnail(&mut session, &applied.film, &applied.paper, applied.params, None, "filmless-applied.rgba");
        assert_eq!(with_preset, expected);

        // On a negative the preset keeps the film it's read as, its base and
        // its balance; on its own paper it's printed as Auto prints it there.
        let mut negative = current;
        negative.workflow.route = spektrafilm_core::params::ROUTE_CONVERT_PRINT.into();
        negative.film_render.base.cyan = 1.05;
        negative.enlarger.print_exposure = 0.9;
        let (_, with_preset) =
            thumbnail(&mut session, "kodak_gold_200", "kodak_supra_endura", negative.clone(), Some(text), "negative-preset.rgba");
        let mut expected = presets::apply(&presets::import(text, &data).unwrap(), &negative);
        assert_eq!((expected.film_render.base.cyan, expected.enlarger.print_exposure), (1.05, 0.9));
        let auto = session.handle(Request { id: 3, first_view: false, whole_beside: false, command: Command::NegativeAuto {
            input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(), paper: "kodak_portra_endura".into(),
            params: Box::new(expected.clone()), bounds: None,
        } }, &data).unwrap();
        expected.enlarger.m_filter_shift = auto["m_filter_shift"].as_f64().unwrap() as f32;
        expected.enlarger.y_filter_shift = auto["y_filter_shift"].as_f64().unwrap() as f32;
        expected.enlarger.print_exposure = auto["print_exposure"].as_f64().unwrap() as f32;
        assert_ne!(expected.enlarger.print_exposure, 0.9);
        let (_, applied) = thumbnail(&mut session, "kodak_gold_200", "kodak_portra_endura", expected, None, "negative-applied.rgba");
        assert_eq!(with_preset, applied);

        // A preset that puts a negative on a lab scanner shows the colour
        // auto balance the app adds when it applies it.
        let lab = r#"{"simulation": {"film_stock": "kodak_portra_400", "print_paper": "kodak_portra_endura"},
                      "lab_scan": {"active": true, "scanner": "frontier"}}"#;
        let (_, with_preset) =
            thumbnail(&mut session, "kodak_gold_200", "kodak_portra_endura", negative.clone(), Some(lab), "lab-preset.rgba");
        let mut expected = presets::apply(&presets::import(lab, &data).unwrap(), &negative);
        assert_eq!(expected.lab_scan.auto, LabAutoBalance::Off);
        expected.lab_scan.auto = LabAutoBalance::Color;
        let (_, applied) = thumbnail(&mut session, "kodak_gold_200", "kodak_portra_endura", expected, None, "lab-applied.rgba");
        assert_eq!(with_preset, applied);
        assert!(session.output.is_none() && !session.pipelines.has_main());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A reduced read is never smaller than the frame a thumbnail develops,
    /// whatever the photograph's shape, and an uncropped one is exactly it.
    #[test]
    fn reduced_reads_cover_the_thumbnail_frame() {
        for full in [(6048, 4024), (4024, 6048), (8000, 2000), (1000, 1000), (300, 200)] {
            for crop in [None, Some((0.5, 0.5)), Some((0.9, 0.2)), Some((0.15, 0.8)), Some((0.01, 0.01))] {
                let crop = crop.map(|(width, height)| Crop { x: 0.0, y: 0.0, width, height, angle: 0.0 });
                for long_side in [16, 512, 1024] {
                    let read = reduced_read_side(long_side, crop.as_ref());
                    let (w, h) = thumbnail_dimensions(full, long_side, crop.as_ref());
                    assert!(read >= w.max(h) || read >= full.0.max(full.1), "{full:?} {crop:?} {long_side}: {read}");
                    assert!(read <= THUMBNAIL_FRAME_MAX);
                    if crop.is_none() && full.0.max(full.1) >= long_side {
                        assert_eq!(read, w.max(h));
                    }
                }
            }
        }
        let small = ImageBuf::new(512, 340);
        assert_eq!(within((512, 341), &small), (512, 340));
    }

    /// A non-RAW file is always read whole: the same thumbnail either way.
    #[test]
    fn a_reduced_read_of_a_non_raw_file_is_the_whole_file() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-reduced-thumbnail-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.png");
        let pixels = (0..48 * 32 * 3).map(|i| ((i * 37) % 255) as spektrafilm_math::Scalar / 255.0).collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(48, 32, pixels), &input, None).unwrap();
        let mut session = Session::default();
        let mut thumbnail = |reduced_decode: bool| {
            let preview = dir.join(format!("{reduced_decode}.rgba"));
            let response = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Thumbnail {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(),
                paper: "kodak_supra_endura".into(), params: Box::default(), long_side: 24,
                preview_path: preview.clone(), crop: None, preset: None, reduced_decode, decode_only: false,
                preview_colour_space: false, read_negative: None, auto_negative: None,
            } }, &data).unwrap();
            (response, std::fs::read(preview).unwrap())
        };
        let (whole, whole_pixels) = thumbnail(false);
        let (reduced, reduced_pixels) = thumbnail(true);
        assert_eq!((reduced["source_width"].as_u64(), reduced["source_height"].as_u64()), (Some(48), Some(32)));
        assert_eq!(reduced["reduced_decode"], false);
        assert_eq!(whole["width"], reduced["width"]);
        assert!(whole_pixels == reduced_pixels);

        // Decoded alone: the size, no preview, and nothing declared.
        let preview = dir.join("decoded.rgba");
        let decoded = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Thumbnail {
            repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 2, film: "kodak_gold_200".into(),
            paper: "kodak_supra_endura".into(), params: Box::default(), long_side: 24,
            preview_path: preview.clone(), crop: None, preset: None, reduced_decode: true, decode_only: true,
            preview_colour_space: true, read_negative: None, auto_negative: None,
        } }, &data).unwrap();
        assert_eq!((decoded["source_width"].as_u64(), decoded["source_height"].as_u64()), (Some(48), Some(32)));
        assert!(decoded["preview_colour_space"].is_null() && decoded.get("width").is_none());
        assert!(!preview.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The match after a decode alone is the one after the whole thumbnail,
    /// and the colour space read beside the decode is `preview_colour_space`'s.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a local camera RAW: set SPEKTRAFILM_RAW_TEST_FILE"]
    fn a_match_after_a_decode_alone_is_the_same() {
        let input = PathBuf::from(std::env::var_os("SPEKTRAFILM_RAW_TEST_FILE").expect("SPEKTRAFILM_RAW_TEST_FILE"));
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-decode-only-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut params = RuntimeParams::default();
        params.io.output_color_space = "Display P3".into();
        let reference = dir.join("reference.png");
        let placed = |decode_only: bool| {
            let mut session = Session::default();
            let decoded = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Thumbnail {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(),
                paper: "kodak_supra_endura".into(), params: Box::new(params.clone()), long_side: 512,
                preview_path: dir.join("thumbnail.rgba"), crop: None, preset: None, reduced_decode: true, decode_only,
                preview_colour_space: decode_only, read_negative: None, auto_negative: None,
            } }, &data).unwrap();
            let (width, height) = (decoded["source_width"].as_u64().unwrap() as u32, decoded["source_height"].as_u64().unwrap() as u32);
            if !reference.exists() {
                session.handle(Request { id: 2, first_view: false, whole_beside: false, command: Command::BrightnessReference {
                    input: input.clone(), reference_path: reference.clone(), expected_width: width, expected_height: height,
                } }, &data).unwrap();
            }
            let placed = session.handle(Request { id: 3, first_view: false, whole_beside: false, command: Command::PlaceExposure {
                input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(), paper: "kodak_supra_endura".into(),
                params: Box::new(params.clone()), reference_path: reference.clone(),
            } }, &data).unwrap();
            (decoded, placed)
        };
        let (_, whole) = placed(false);
        let (decoded, alone) = placed(true);
        assert_eq!(whole["exposure_ev"], alone["exposure_ev"]);
        assert_eq!(whole["highlight_limited"], alone["highlight_limited"]);
        let declared = Session::default().handle(Request { id: 4, first_view: false, whole_beside: false, command: Command::PreviewColourSpace { input: input.clone() } }, &data).unwrap();
        assert_eq!(decoded["preview_colour_space"], declared["colour_space"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Ticket 61: a RAW's quick first view (matched and developed at screen
    /// size) changes nothing after it: the decode, match and develop are
    /// those of a helper that never showed one, also when that decode ran
    /// beside it, and Save has no output of it.
    /// Several files, separated by `:`, one of them best at a high ISO.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires local camera RAWs: set SPEKTRAFILM_TEST_RAWS"]
    fn a_first_view_leaves_the_develop_as_it_was() {
        let files = std::env::var("SPEKTRAFILM_TEST_RAWS").expect("SPEKTRAFILM_TEST_RAWS");
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-first-view-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (input, beside) in files.split(':').filter(|f| !f.is_empty()).flat_map(|f| [(f, false), (f, true)]) {
            let (reference, preview) = (dir.join("reference.png"), dir.join("render.rgba"));
            let _ = std::fs::remove_file(&reference);
            let ask = |session: &mut Session, first_view: bool, mut command: Value| {
                command["whole_beside"] = json!(first_view && beside);
                command["input"] = json!(input);
                command["id"] = json!(5);
                command["first_view"] = json!(first_view);
                if command["command"] != "brightness_reference" {
                    command["source_generation"] = json!(1);
                    command["film"] = json!("kodak_portra_400");
                    command["paper"] = json!("kodak_portra_endura");
                    let mut params = RuntimeParams::default();
                    params.io.lens_correction = spektrafilm_io::LensCorrection::ON;
                    params.prep.exposure_ev = command["ev"].as_f64().unwrap_or(0.0) as f32;
                    command["params"] = serde_json::to_value(params).unwrap();
                }
                session.handle(parse_request(&command.to_string()).unwrap(), &data)
            };
            // A decode alone, the match and a screen-size develop, as the app asks.
            let develop = |session: &mut Session, first_view: bool| -> Result<(Value, f64, Value, Vec<u8>)> {
                let decoded = ask(session, first_view, json!({"command": "thumbnail", "long_side": 16, "preview_path": preview, "decode_only": true}))?;
                if !reference.exists() {
                    ask(session, false, json!({"command": "brightness_reference", "reference_path": reference,
                        "expected_width": decoded["source_width"], "expected_height": decoded["source_height"]}))?;
                }
                let ev = if reference.exists() {
                    ask(session, first_view, json!({"command": "place_exposure", "reference_path": reference}))?["exposure_ev"].as_f64().unwrap()
                } else {
                    0.0
                };
                let mut shown = ask(session, first_view, json!({"command": "render", "limit_preview": false, "preview_path": preview, "screen_side": 2560, "ev": ev}))?;
                for timing in ["elapsed_ms", "pipeline_ms", "cached_pipeline"] {
                    shown.as_object_mut().unwrap().remove(timing);
                }
                Ok((decoded["source_width"].clone(), ev, shown, std::fs::read(&preview).unwrap()))
            };
            let mut plain = Session::default();
            let whole = develop(&mut plain, false).unwrap();

            let mut session = Session::default();
            let view = develop(&mut session, true);
            match &view {
                Ok(view) => {
                    assert!(session.source.as_ref().unwrap().first_view && session.output.is_none(), "nothing to save");
                    assert_eq!((&view.0, &view.2["width"], &view.2["height"]), (&whole.0, &whole.2["width"], &whole.2["height"]));
                    assert!(view.3 != whole.3, "a develop of its own");
                    let apart = view.3.iter().zip(&whole.3).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / whole.3.len() as f64;
                    println!("{input}: match {:+.3} EV, then {:+.3}; {apart:.2} of 255 apart on average", view.1, whole.1);
                    assert!((view.1 - whole.1).abs() < 0.1 && apart < 6.0);
                    // Not even asked for in between does it stand in for the photograph.
                    let error = ask(&mut session, false, json!({"command": "place_exposure", "reference_path": reference})).unwrap_err();
                    assert!(error.to_string().contains("wait for its current preview"));
                }
                Err(error) => println!("{input}: no first view: {error:#}"),
            }
            assert_eq!(session.beside.is_some(), beside);
            let after = develop(&mut session, false).unwrap();
            assert!(session.beside.is_none(), "taken as the photograph's own decode");
            assert!(!session.source.as_ref().unwrap().first_view && session.output.is_some());
            assert_eq!((after.1, &after.2), (whole.1, &whole.2), "{input}");
            assert!(after.3 == whole.3, "{input}: the develop changed");
            // Its whole develop held, that's what a first view shows.
            let again = develop(&mut session, true).unwrap();
            assert!(!session.source.as_ref().unwrap().first_view && again.3 == whole.3);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_first_view_is_only_for_a_decode_a_match_and_a_develop() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let ask = |text: &str| Session::default().handle(parse_request(text).unwrap(), &data).unwrap_err().to_string();
        assert!(ask(r#"{"id": 1, "first_view": true, "command": "catalog"}"#).contains("first view"));
        // Nothing but a RAW has one.
        let params = serde_json::to_value(RuntimeParams::default()).unwrap();
        let render = json!({"id": 1, "first_view": true, "command": "render", "input": "photo.png", "film": "kodak_gold_200",
            "paper": "kodak_supra_endura", "params": params, "limit_preview": false});
        assert_eq!(ask(&render.to_string()), "Only a RAW has a quicker first view");
        assert_eq!(catalog(&data).unwrap()["capabilities"]["first_view"], json!(cfg!(target_os = "macos")));
    }

    /// Ticket 39: the editor solves a new photograph's match on a whole
    /// decode alone, before any render. The match is the one solved after
    /// the settled render, as before, with and without auto exposure.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a local camera RAW: set SPEKTRAFILM_RAW_TEST_FILE"]
    fn the_editors_match_before_the_first_render_is_the_same() {
        let input = PathBuf::from(std::env::var_os("SPEKTRAFILM_RAW_TEST_FILE").expect("SPEKTRAFILM_RAW_TEST_FILE"));
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-match-first-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let reference = dir.join("reference.png");
        for auto_exposure in [true, false] {
            let mut params = RuntimeParams::default();
            params.camera.auto_exposure = auto_exposure;
            let placed = |decode_first: bool| {
                let mut session = Session::default();
                let (width, height) = if decode_first {
                    let decoded = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Thumbnail {
                        repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(),
                        paper: "kodak_supra_endura".into(), params: Box::new(params.clone()), long_side: 16,
                        preview_path: dir.join("decode.rgba"), crop: None, preset: None, reduced_decode: false, decode_only: true,
                        preview_colour_space: true, read_negative: None, auto_negative: None,
                    } }, &data).unwrap();
                    assert_eq!(decoded["raw"].as_bool(), Some(true));
                    (decoded["source_width"].as_u64().unwrap() as u32, decoded["source_height"].as_u64().unwrap() as u32)
                } else {
                    let rendered = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Render {
                        repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(),
                        paper: "kodak_portra_endura".into(), params: Box::new(params.clone()), limit_preview: false,
                        preview_path: Some(dir.join("render.rgba")), interactive_scale: None, crop: None,
                        max_source_pixels: None, screen_side: None, retain_output: None,
                    } }, &data).unwrap();
                    (rendered["source_width"].as_u64().unwrap() as u32, rendered["source_height"].as_u64().unwrap() as u32)
                };
                if !reference.exists() {
                    session.handle(Request { id: 2, first_view: false, whole_beside: false, command: Command::BrightnessReference {
                        input: input.clone(), reference_path: reference.clone(), expected_width: width, expected_height: height,
                    } }, &data).unwrap();
                }
                let placed = session.handle(Request { id: 3, first_view: false, whole_beside: false, command: Command::PlaceExposure {
                    input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(), paper: "kodak_supra_endura".into(),
                    params: Box::new(params.clone()), reference_path: reference.clone(),
                } }, &data).unwrap();
                ((width, height), placed)
            };
            let (size, rendered) = placed(false);
            let (decoded_size, decoded) = placed(true);
            assert_eq!(size, decoded_size);
            assert_eq!(rendered["exposure_ev"], decoded["exposure_ev"], "auto exposure {auto_exposure}");
            assert_eq!(rendered["highlight_limited"], decoded["highlight_limited"]);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A reduced read reports the whole photograph's size, and anything that
    /// needs more of it decodes again; a whole source serves a reduced request.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a local camera RAW: set SPEKTRAFILM_RAW_TEST_FILE"]
    fn a_reduced_read_is_decoded_again_for_more() {
        let input = PathBuf::from(std::env::var_os("SPEKTRAFILM_RAW_TEST_FILE").expect("SPEKTRAFILM_RAW_TEST_FILE"));
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-reduced-raw-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = Session::default();
        let mut thumbnail = |long_side: u32, reduced_decode: bool| {
            session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Thumbnail {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(),
                paper: "kodak_supra_endura".into(), params: Box::default(), long_side,
                preview_path: dir.join("thumbnail.rgba"), crop: None, preset: None, reduced_decode, decode_only: false,
                preview_colour_space: false, read_negative: None, auto_negative: None,
            } }, &data).unwrap()
        };
        let reduced = thumbnail(256, true);
        assert_eq!(reduced["reduced_decode"], true);
        // Smaller than the read: no new decode.
        assert_eq!(thumbnail(128, true)["timing_ms"]["decode"].as_f64().map(|ms| ms < 5.0), Some(true));
        assert_eq!(thumbnail(512, true)["reduced_decode"], true);
        let whole = thumbnail(256, false);
        assert_eq!(whole["reduced_decode"], false);
        assert_eq!(
            (reduced["source_width"].clone(), reduced["source_height"].clone()),
            (whole["source_width"].clone(), whole["source_height"].clone())
        );
        assert_eq!((reduced["width"].clone(), reduced["height"].clone()), (whole["width"].clone(), whole["height"].clone()));
        assert_eq!(thumbnail(256, true)["reduced_decode"], false);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn linear_display_is_encoded_without_mutating_output() {
        let image = ImageBuf::from_data(1, 1, vec![0.0, 0.18, 1.0]);
        assert_eq!(
            display_rgba(&image, DISPLAY_MAX_DIM, false).2,
            vec![0, 118, 255, 255]
        );
        assert_eq!(
            display_rgba(&image, DISPLAY_MAX_DIM, true).2,
            vec![0, 46, 255, 255]
        );
        assert_eq!(image.data[1], 0.18);
    }
    /// Save cuts the crop from the unmirrored render, then flips it left to
    /// right, then turns it.
    #[test]
    fn save_crops_then_flips_then_turns() {
        let dir = std::env::temp_dir().join(format!("negs-flip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 4 × 2, each pixel's red its column and green its row (in eighths).
        let mut source = ImageBuf::new(4, 2);
        for y in 0..2 {
            for x in 0..4 {
                source.set(x, y, [x as f32 / 8.0, y as f32 / 8.0, 0.0]);
            }
        }
        let mut session = Session {
            output: Some(Rendered { id: 1, key: Value::Null, response: Value::Null,
                source: dir.join("input.png"), film: "kodak_gold_200".into(), encoding: Encoding::from(true),
                post: PostParams::default(), vignette: VignetteParams::default(), image: source }),
            ..Default::default()
        };
        // The right three columns, flipped, then a quarter turn clockwise.
        let saved = dir.join("saved.png");
        let crop = Crop { x: 0.25, y: 0.0, width: 0.75, height: 1.0, angle: 0.0 };
        session.handle(Request { id: 2, first_view: false, whole_beside: false, command: Command::Save {
            render_id: 1, output: saved.clone(), save_options: Default::default(), crop_after_post: false, border: None,
            border_options: BorderOptions::default(), instagram: false,
            crop: Some(crop), rotate_cw: 1, flip: true, fit: None, vignette: None,
        } }, Path::new(".")).unwrap();
        let out = image::open(&saved).unwrap().to_rgb8();
        assert_eq!(out.dimensions(), (2, 3));
        let at = |x: u32, y: u32| {
            let p = out.get_pixel(x, y);
            ((p[0] as f32 / 255.0 * 8.0).round() as u32, (p[1] as f32 / 255.0 * 8.0).round() as u32)
        };
        // Flipped, the cut's columns run 3, 2, 1; the quarter turn puts its
        // bottom row on the left and its first column at the top.
        assert_eq!([at(0, 0), at(1, 0)], [(3, 1), (3, 0)]);
        assert_eq!([at(0, 2), at(1, 2)], [(1, 1), (1, 0)]);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn original_keeps_the_render_available_for_save() {
        let dir = std::env::temp_dir().join(format!("negs-original-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.png");
        let preview = dir.join("original.rgba");
        let source = ImageBuf::from_data(2, 1, vec![0.0, 0.5, 1.0, 1.0, 0.5, 0.0]);
        spektrafilm_io::save_image(&source, &input, None).unwrap();
        let mut session = Session {
            output: Some(Rendered { id: 7, key: Value::Null, response: Value::Null,
                source: input.clone(), film: "kodak_gold_200".into(), encoding: Encoding::from(true),
                post: PostParams::default(), vignette: VignetteParams::default(), image: source.clone() }),
            ..Default::default()
        };
        let params = Box::new(RuntimeParams::default());
        let response = session.handle(Request { id: 8, first_view: false, whole_beside: false, command: Command::Original {
            input: input.clone(), params, limit_preview: false, preview_path: preview.clone(), max_source_pixels: None,
        } }, Path::new(".")).unwrap();
        assert_eq!(response["width"], 2);
        assert_eq!(response["height"], 1);
        assert_eq!(std::fs::read(preview).unwrap().len(), 8);
        let retained = session.output.as_ref().unwrap();
        assert_eq!(retained.id, 7);
        assert_eq!(retained.image.data, source.data);
        let saved = dir.join("saved.png");
        session.handle(Request { id: 9, first_view: false, whole_beside: false, command: Command::Save {
            render_id: 7, output: saved.clone(), save_options: Default::default(), crop_after_post: false, border: None,
            border_options: BorderOptions::default(), instagram: false,
            crop: None, rotate_cw: 0, flip: false, fit: None, vignette: None,
        } }, Path::new(".")).unwrap();
        assert_eq!(std::fs::read(input).unwrap(), std::fs::read(saved).unwrap());
        // Another colour space converts the sRGB render and carries its profile.
        let wide = dir.join("wide.png");
        let save_options = spektrafilm_io::save::SaveOptions {
            bit_depth: Some(16), color_space: "Display P3".into(), ..Default::default()
        };
        session.handle(Request { id: 10, first_view: false, whole_beside: false, command: Command::Save {
            render_id: 7, output: wide.clone(), save_options, crop_after_post: false, border: None,
            border_options: BorderOptions::default(), instagram: false,
            crop: None, rotate_cw: 0, flip: false, fit: None, vignette: None,
        } }, Path::new(".")).unwrap();
        let mut decoder = image::ImageReader::open(&wide).unwrap().into_decoder().unwrap();
        let icc = image::ImageDecoder::icc_profile(&mut decoder).unwrap().unwrap();
        let p3 = RgbColourspace::find("Display P3").unwrap();
        assert_eq!(icc, spektrafilm_io::icc::profile(p3, false));
        let pixels = image::DynamicImage::from_decoder(decoder).unwrap().to_rgb16().into_raw();
        // sRGB's (0, 0.5, 1) and (1, 0.5, 0) lie inside Display P3's primaries.
        assert!(pixels[0] > 0 && pixels[2] < 65535, "{pixels:?}");
        assert!(pixels[3] < 65535 && pixels[5] > 0, "{pixels:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }
    /// A Display P3 preview renders in P3 and shows through the Rec. 2020
    /// proxy; saving it as P3 writes the render's own values, and saving it
    /// as sRGB converts them. The original view shares the preview space.
    #[test]
    fn wide_preview_space_renders_and_saves_without_reconverting() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-wide-preview-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("input.png"), dir.join("preview.rgba"));
        let pixels = (0..24 * 16 * 3).map(|i| ((i * 37) % 255) as spektrafilm_math::Scalar / 255.0).collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(24, 16, pixels), &input, None).unwrap();
        let mut session = Session::default();
        let Command::Render { mut params, .. } = render(&input, &preview, None, None, None) else { unreachable!() };
        params.io.output_color_space = "Display P3".into();
        params.settings.serial_grain = false;
        let command = |params: Box<RuntimeParams>| Command::Render {
            repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_portra_400".into(),
            paper: "kodak_portra_endura".into(), params, limit_preview: false,
            preview_path: Some(preview.clone()), interactive_scale: None, crop: None,
            max_source_pixels: None, screen_side: None, retain_output: None,
        };
        let response = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: command(params.clone()) }, &data).unwrap();
        assert_eq!(response["output_color_space"], "Display P3");
        assert_eq!(response["display_color_space"], DisplaySpace::Rec2020SrgbTransfer.name());
        let rendered = session.output.as_ref().unwrap();
        assert_eq!(rendered.encoding, Encoding::new("Display P3", true));
        let mut clipped = rendered.image.clone();
        spektrafilm_core::pipeline::clip_to_display(&mut clipped, true);

        let save = |session: &mut Session, name: &str, space: &str| {
            let output = dir.join(name);
            let save_options = spektrafilm_io::save::SaveOptions {
                bit_depth: Some(16), color_space: space.into(), ..Default::default()
            };
            session.handle(Request { id: 2, first_view: false, whole_beside: false, command: Command::Save {
                render_id: 1, output: output.clone(), save_options, crop_after_post: false, border: None,
                border_options: BorderOptions::default(), instagram: false, crop: None, rotate_cw: 0, flip: false, fit: None, vignette: None,
            } }, &data).unwrap();
            image::open(&output).unwrap().to_rgb16().into_raw()
        };
        let p3 = save(&mut session, "p3.png", "Display P3");
        for (saved, want) in p3.iter().zip(&clipped.data) {
            assert!((f64::from(*saved) / 65535.0 - f64::from(*want)).abs() <= 0.5 / 65535.0 + 1e-6);
        }
        let srgb = save(&mut session, "srgb.png", "sRGB");
        let mut converted = clipped.clone();
        convert_output(&mut converted, "Display P3", "sRGB", true);
        for (saved, want) in srgb.iter().zip(&converted.data) {
            assert!((f64::from(*saved) / 65535.0 - f64::from(*want)).abs() <= 0.5 / 65535.0 + 1e-6);
        }
        assert_ne!(p3, srgb);

        let original = session.handle(Request { id: 3, first_view: false, whole_beside: false, command: Command::Original {
            input: input.clone(), params, limit_preview: false, preview_path: dir.join("original.rgba"),
            max_source_pixels: None,
        } }, &data).unwrap();
        assert_eq!(original["display_color_space"], DisplaySpace::Rec2020SrgbTransfer.name());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn render(input: &Path, preview: &Path, target: Option<u32>, crop: Option<Crop>, interactive_scale: Option<f32>) -> Command {
        let mut params = RuntimeParams::default();
        params.io.photo_long_side_px = target;
        Command::Render {
            repairs: vec![], dodge_burn: vec![], input: input.into(), source_generation: 1, film: "kodak_portra_400".into(),
            paper: "kodak_portra_endura".into(), params: Box::new(params), limit_preview: false,
            preview_path: Some(preview.into()), interactive_scale, crop,
            max_source_pixels: None, screen_side: None, retain_output: None,
        }
    }

    /// Repairs reach the preview, the drag frame, the thumbnail and both
    /// exports; they come off without a trace; and what reads the photograph
    /// itself (metering, the original, a negative's base) never sees them.
    #[test]
    fn repairs_reach_every_render_and_leave_the_photograph_alone() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-heal-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("input.png"), dir.join("preview.rgba"));
        let (w, h) = (360u32, 240u32);
        let mut pixels = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let speck = (x as f64 - 120.0).hypot(y as f64 - 100.0) < 9.0;
                let light = (0.5 + 0.2 * x as f64 / w as f64 + ((x * 7 + y * 13) % 5) as f64 * 0.004) * if speck { 0.3 } else { 1.0 };
                pixels.extend([light * 0.8, light * 0.9, light].map(|v| v as spektrafilm_math::Scalar));
            }
        }
        spektrafilm_io::save_image(&ImageBuf::from_data(w, h, pixels), &input, None).unwrap();
        let mut session = Session::default();
        let mut id = 0;
        let mut ask = |session: &mut Session, command: Command| {
            id += 1;
            (id, session.handle(Request { id, first_view: false, whole_beside: false, command }, &data).unwrap())
        };
        let points = vec![[120.0 / 360.0, 100.0 / 240.0]];
        let (_, found) = ask(&mut session, Command::HealSources {
            input: input.clone(), source_generation: 1, params: Box::default(), repairs: vec![],
            points: points.clone(), radius: 12.0 / 360.0,
        });
        let source: [f64; 2] = serde_json::from_value(found["sources"][0]["source"].clone()).unwrap();
        let healing = vec![Repair { points, radius: 12.0 / 360.0, source }];
        let shoot = |repairs: &[Repair], scale: Option<f32>| {
            let Command::Render { mut params, .. } = render(&input, &preview, None, None, None) else { unreachable!() };
            params.film_render.grain.active = false;
            params.print_render.glare.active = false;
            let Command::Render { input, source_generation, film, paper, limit_preview, preview_path, crop, max_source_pixels, retain_output, .. } =
                render(&input, &preview, None, None, None) else { unreachable!() };
            Command::Render { input, source_generation, film, paper, params, limit_preview, preview_path, interactive_scale: scale,
                crop, max_source_pixels, screen_side: None, retain_output, repairs: repairs.to_vec(), dodge_burn: vec![] }
        };
        // The speck against the light beside it, in a preview.
        let depth = |width: usize| {
            let rgba = std::fs::read(&preview).unwrap();
            let at = |x: usize, y: usize| f64::from(rgba[(y * width / 360 * width + x * width / 360) * 4 + 1]);
            at(120, 100) - (at(95, 100) + at(145, 100)) / 2.0
        };
        let (_, dusty) = ask(&mut session, shoot(&[], None));
        let dusty_pixels = std::fs::read(&preview).unwrap();
        assert!(depth(360) < -40.0);
        let (_, drag) = ask(&mut session, shoot(&healing, Some(0.5)));
        assert_eq!(drag["width"], 180);
        assert!(depth(180).abs() < 4.0, "{}", depth(180));
        let (healed_id, healed) = ask(&mut session, shoot(&healing, None));
        assert!(depth(360).abs() < 4.0, "{}", depth(360));
        assert_eq!(dusty["film_histogram"], healed["film_histogram"], "metered without its repairs");
        let healed_pixels = std::fs::read(&preview).unwrap();

        // Both exports hold the preview's picture.
        let (saved, tiled) = (dir.join("saved.png"), dir.join("tiled.png"));
        ask(&mut session, serde_json::from_value(json!({"command": "save", "render_id": healed_id, "output": saved})).unwrap());
        let Command::Render { params, repairs, .. } = shoot(&healing, None) else { unreachable!() };
        ask(&mut Session::default(), serde_json::from_value(json!({"command": "export_tiled", "input": input, "film": "kodak_portra_400",
            "paper": "kodak_portra_endura", "params": params, "output": tiled, "repairs": repairs, "target_tile_pixels": 65536})).unwrap());
        let read = |path: &Path| image::open(path).unwrap().to_rgb8().into_raw();
        let (saved, tiled) = (read(&saved), read(&tiled));
        let worst = saved.iter().zip(&tiled).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "tiled differs by {worst}");

        // The original shows the photograph as it was taken, healed or not.
        let original = |session: &mut Session| {
            let path = dir.join("original.rgba");
            session.handle(Request { id: 900, first_view: false, whole_beside: false, command: Command::Original {
                input: input.clone(), params: Box::default(), limit_preview: true, preview_path: path.clone(), max_source_pixels: None,
            } }, &data).unwrap();
            std::fs::read(path).unwrap()
        };
        assert_eq!(original(&mut session), original(&mut Session::default()));
        // ... and looking leaves the repairs where they were.
        ask(&mut session, shoot(&healing, None));
        assert_eq!(std::fs::read(&preview).unwrap(), healed_pixels);

        // A thumbnail, and one that needs its own decode, heal too.
        let thumbnail = |session: &mut Session, repairs: &[Repair]| {
            let path = dir.join("thumbnail.rgba");
            session.handle(Request { id: 901, first_view: false, whole_beside: false, command: Command::Thumbnail {
                input: input.clone(), source_generation: 1, film: "kodak_portra_400".into(), paper: "kodak_portra_endura".into(),
                params: Box::default(), long_side: 180, preview_path: path.clone(), crop: None, preset: None, reduced_decode: false,
                decode_only: false, preview_colour_space: false, read_negative: None, auto_negative: None, repairs: repairs.to_vec(),
                dodge_burn: vec![],
            } }, &data).unwrap();
            std::fs::read(path).unwrap()
        };
        assert_ne!(thumbnail(&mut session, &healing), thumbnail(&mut session, &[]));

        // Off again, as if they had never been.
        ask(&mut session, shoot(&[], None));
        assert_eq!(std::fs::read(&preview).unwrap(), dusty_pixels);

        // A negative's base and print are read without them.
        let base = |repairs: &[Repair]| {
            let mut session = Session::default();
            let Command::Render { mut params, .. } = shoot(&[], None) else { unreachable!() };
            params.workflow.route = spektrafilm_core::params::ROUTE_CONVERT_PRINT.into();
            let mut command = shoot(repairs, None);
            if let Command::Render { params: p, .. } = &mut command {
                *p = params.clone();
            }
            session.handle(Request { id: 1, first_view: false, whole_beside: false, command }, &data).unwrap();
            let picture = std::fs::read(&preview).unwrap();
            let mut answer = session.handle(Request { id: 2, first_view: false, whole_beside: false, command: Command::NegativeBase {
                input: input.clone(), source_generation: 1, film: "kodak_portra_400".into(), paper: "kodak_portra_endura".into(),
                params, point: None,
            } }, &data).unwrap();
            answer["elapsed_ms"] = Value::Null;
            (picture, answer)
        };
        let ((plain, read_plain), (repaired, read_repaired)) = (base(&[]), base(&healing));
        assert_ne!(plain, repaired);
        assert_eq!(read_plain, read_repaired);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Dodging and burning reach the preview, the drag frame, the thumbnail
    /// and both exports, which agree; metering never sees them; and a stroke
    /// keeps the film side the GPU holds.
    #[test]
    fn dodging_and_burning_reach_every_render() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-dodge-burn-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("input.png"), dir.join("preview.rgba"));
        let (w, h) = (360u32, 240u32);
        let pixels = (0..w * h)
            .flat_map(|i| {
                let light = 0.1 + 0.5 * f64::from(i % w) / f64::from(w);
                [light * 0.8, light * 0.9, light].map(|v| v as spektrafilm_math::Scalar)
            })
            .collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(w, h, pixels), &input, None).unwrap();
        let burn: Vec<Adjustment> = serde_json::from_value(json!([{"stops": 1.5, "shape": {"kind": "brush",
            "strokes": [{"points": [[0.2, 0.3], [0.6, 0.5]], "radius": 0.08, "softness": 0.85}]}}])).unwrap();
        let shoot = |dodge_burn: &[Adjustment], scale: Option<f32>| {
            let Command::Render { mut params, input, source_generation, film, paper, limit_preview, preview_path, crop, max_source_pixels, retain_output, .. } =
                render(&input, &preview, None, None, None) else { unreachable!() };
            params.film_render.grain.active = false;
            params.print_render.glare.active = false;
            Command::Render { input, source_generation, film, paper, params, limit_preview, preview_path, interactive_scale: scale,
                crop, max_source_pixels, screen_side: None, retain_output, repairs: vec![], dodge_burn: dodge_burn.to_vec() }
        };
        let mut session = Session::default();
        let mut id = 0;
        let mut ask = |session: &mut Session, command: Command| {
            id += 1;
            (id, session.handle(Request { id, first_view: false, whole_beside: false, command }, &data).unwrap())
        };
        // Green at a place under the stroke and one far from it.
        let at = |width: usize, x: usize, y: usize| {
            let rgba = std::fs::read(&preview).unwrap();
            i32::from(rgba[(y * width / 360 * width + x * width / 360) * 4 + 1])
        };
        let (_, plain) = ask(&mut session, shoot(&[], None));
        let (plain_under, plain_far) = (at(360, 144, 96), at(360, 300, 200));
        let (_, burned) = ask(&mut session, shoot(&burn, None));
        let burned_under = at(360, 144, 96);
        assert!(burned_under < plain_under - 20, "{burned_under} against {plain_under}");
        assert_eq!(at(360, 300, 200), plain_far);
        assert_eq!(plain["film_histogram"], burned["film_histogram"], "metered without them");
        ask(&mut session, shoot(&burn, Some(0.5)));
        assert!((at(180, 144, 96) - burned_under).abs() < 40);
        let (burned_id, _) = ask(&mut session, shoot(&burn, None));

        // Both exports hold the preview's picture.
        let (saved, tiled) = (dir.join("saved.png"), dir.join("tiled.png"));
        ask(&mut session, serde_json::from_value(json!({"command": "save", "render_id": burned_id, "output": saved})).unwrap());
        let Command::Render { params, .. } = shoot(&burn, None) else { unreachable!() };
        ask(&mut Session::default(), serde_json::from_value(json!({"command": "export_tiled", "input": input, "film": "kodak_portra_400",
            "paper": "kodak_portra_endura", "params": params, "output": tiled, "dodge_burn": burn, "target_tile_pixels": 65536})).unwrap());
        let read = |path: &Path| image::open(path).unwrap().to_rgb8().into_raw();
        let (saved, tiled) = (read(&saved), read(&tiled));
        let worst = saved.iter().zip(&tiled).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "tiled differs by {worst}");

        let thumbnail = |session: &mut Session, dodge_burn: &[Adjustment]| {
            let path = dir.join("thumbnail.rgba");
            session.handle(Request { id: 901, first_view: false, whole_beside: false, command: Command::Thumbnail {
                input: input.clone(), source_generation: 1, film: "kodak_portra_400".into(), paper: "kodak_portra_endura".into(),
                params: Box::default(), long_side: 180, preview_path: path.clone(), crop: None, preset: None, reduced_decode: false,
                decode_only: false, preview_colour_space: false, read_negative: None, auto_negative: None, repairs: vec![],
                dodge_burn: dodge_burn.to_vec(),
            } }, &data).unwrap();
            std::fs::read(path).unwrap()
        };
        assert_ne!(thumbnail(&mut session, &burn), thumbnail(&mut session, &[]));

        // Off again, as if never there.
        ask(&mut session, shoot(&[], None));
        assert_eq!((at(360, 144, 96), at(360, 300, 200)), (plain_under, plain_far));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn edge_following_reaches_every_render_and_caches_coefficients() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-edge-burn-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("input.png"), dir.join("preview.rgba"));
        let (w, h) = (360u32, 240u32);
        // Bright blue sky on top half, dark roof on bottom half.
        let pixels = (0..w * h)
            .flat_map(|i| {
                let y = i / w;
                let rgb = if y < h / 2 { [0.16, 0.36, 0.76] } else { [0.025, 0.022, 0.02] };
                rgb.map(|v| v as spektrafilm_math::Scalar)
            })
            .collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(w, h, pixels), &input, None).unwrap();
        let make_burn = |stops: f64| -> Vec<Adjustment> {
            serde_json::from_value(json!([{
                "stops": stops,
                "edges": true,
                "shape": {
                    "kind": "brush",
                    "strokes": [{"points": [[0.1, 0.38], [0.9, 0.38]], "radius": 0.25, "softness": 0.7}]
                }
            }]))
            .unwrap()
        };
        let burn = make_burn(1.5);
        let shoot = |dodge_burn: &[Adjustment], scale: Option<f32>| {
            let Command::Render { mut params, input, source_generation, film, paper, limit_preview, preview_path, crop, max_source_pixels, retain_output, .. } =
                render(&input, &preview, None, None, None) else { unreachable!() };
            params.film_render.grain.active = false;
            params.print_render.glare.active = false;
            params.prep.highlights = -40.0;
            params.prep.shadows = 30.0;
            Command::Render { input, source_generation, film, paper, params, limit_preview, preview_path, interactive_scale: scale,
                crop, max_source_pixels, screen_side: None, retain_output, repairs: vec![], dodge_burn: dodge_burn.to_vec() }
        };
        let mut session = Session::default();
        let mut id = 0;
        let mut ask = |session: &mut Session, command: Command| {
            id += 1;
            (id, session.handle(Request { id, first_view: false, whole_beside: false, command }, &data).unwrap())
        };
        let at = |width: usize, x: usize, y: usize| {
            let rgba = std::fs::read(&preview).unwrap();
            i32::from(rgba[(y * width / 360 * width + x * width / 360) * 4 + 1])
        };

        let (_, _) = ask(&mut session, shoot(&[], None));
        let (plain_sky, plain_roof) = (at(360, 180, 90), at(360, 180, 145));
        assert!(session.edge_guide.is_none(), "guide not built without edges: true");

        let (_, _) = ask(&mut session, shoot(&burn, None));
        let (burned_sky, burned_roof) = (at(360, 180, 90), at(360, 180, 145));
        assert!(burned_sky < plain_sky - 25, "sky burned: {burned_sky} vs {plain_sky}");
        assert!((burned_roof - plain_roof).abs() <= 2, "roof untouched: {burned_roof} vs {plain_roof}");
        assert!(session.edge_guide.is_some());
        assert_eq!(session.edge_brushes.len(), 1);

        // Changing stops alone must reuse cached coefficients (no extra cache entry).
        ask(&mut session, shoot(&make_burn(0.8), None));
        assert_eq!(session.edge_brushes.len(), 1);

        // Interactive scale reuses the same guide & coefficients.
        ask(&mut session, shoot(&burn, Some(0.5)));
        assert!((at(180, 180, 90) - burned_sky).abs() <= 3);
        assert!((at(180, 180, 145) - plain_roof).abs() <= 3);

        // Saved whole render matches tiled export (even with Prep active!).
        let (burned_id, _) = ask(&mut session, shoot(&burn, None));
        let (saved, tiled) = (dir.join("saved.png"), dir.join("tiled.png"));
        ask(&mut session, serde_json::from_value(json!({"command": "save", "render_id": burned_id, "output": saved})).unwrap());
        let Command::Render { params, .. } = shoot(&burn, None) else { unreachable!() };
        ask(&mut Session::default(), serde_json::from_value(json!({
            "command": "export_tiled", "input": input, "film": "kodak_portra_400",
            "paper": "kodak_portra_endura", "params": params, "output": tiled,
            "dodge_burn": burn, "target_tile_pixels": 65536
        })).unwrap());
        let read = |path: &Path| image::open(path).unwrap().to_rgb8().into_raw();
        let (saved, tiled) = (read(&saved), read(&tiled));
        let worst = saved.iter().zip(&tiled).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 1, "tiled edge-following export differs from whole by {worst}");

        // Thumbnail route also applies edge-following mask.
        let thumb = |session: &mut Session, dodge_burn: &[Adjustment]| {
            let path = dir.join("thumb_edge.rgba");
            session
                .handle(
                    Request {
                        id: 950,
                        first_view: false, whole_beside: false,
                        command: Command::Thumbnail {
                            input: input.clone(),
                            source_generation: 1,
                            film: "kodak_portra_400".into(),
                            paper: "kodak_portra_endura".into(),
                            params: Box::default(),
                            long_side: 180,
                            preview_path: path.clone(),
                            crop: None,
                            preset: None,
                            reduced_decode: false,
                            decode_only: false,
                            preview_colour_space: false,
                            read_negative: None,
                            auto_negative: None,
                            repairs: vec![],
                            dodge_burn: dodge_burn.to_vec(),
                        },
                    },
                    &data,
                )
                .unwrap();
            std::fs::read(path).unwrap()
        };
        assert_ne!(thumb(&mut session, &burn), thumb(&mut session, &[]));

        // `dodge_burn_mask` returns the real edge-following stops map and reuses cached coefficients.
        let mask_path = dir.join("mask.f32");
        let (_, mask_resp) = ask(
            &mut session,
            Command::DodgeBurnMask {
                input: input.clone(),
                source_generation: 1,
                params: Box::default(),
                repairs: vec![],
                dodge_burn: burn.clone(),
                long_side: 180,
                output_path: mask_path.clone(),
            },
        );
        let (mw, mh) = (mask_resp["width"].as_u64().unwrap() as usize, mask_resp["height"].as_u64().unwrap() as usize);
        assert_eq!((mw, mh), (180, 120));
        assert_eq!(mask_resp["empty"].as_bool(), Some(false));
        let raw = std::fs::read(&mask_path).unwrap();
        let stops: Vec<f32> = raw.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        assert_eq!(stops.len(), mw * mh);
        let sky_stops = stops[45 * mw + 90];
        let roof_stops = stops[72 * mw + 90];
        assert!(sky_stops > 1.2, "mask sky stops: {sky_stops}");
        assert!(roof_stops < 0.05, "mask roof stops: {roof_stops}");
        assert_eq!(session.edge_brushes.len(), 1);

        let _ = std::fs::remove_dir_all(dir);
    }

    /// The app renders a film change at canvas size first (ticket 28): the
    /// export-size render that follows matches one made without that step,
    /// in the kept output and in the display buffer.
    #[test]
    fn a_quick_frame_before_a_film_change_leaves_its_settled_render_unchanged() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-quick-frame-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("input.png"), dir.join("preview.rgba"));
        let pixels = (0..96 * 64 * 3).map(|i| ((i * 37) % 255) as spektrafilm_math::Scalar / 255.0).collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(96, 64, pixels), &input, None).unwrap();
        let with_film = |film: &str, interactive_scale: Option<f32>| {
            let Command::Render { mut params, .. } = render(&input, &preview, None, None, None) else { unreachable!() };
            params.settings.serial_grain = false;
            Command::Render {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: film.into(), paper: "kodak_portra_endura".into(),
                params, limit_preview: false, preview_path: Some(preview.clone()), interactive_scale, crop: None,
                max_source_pixels: None, screen_side: None, retain_output: None,
            }
        };
        let settled = |quick_first: bool| {
            let mut session = Session::default();
            session.handle(Request { id: 1, first_view: false, whole_beside: false, command: with_film("kodak_portra_400", None) }, &data).unwrap();
            if quick_first {
                let quick = session.handle(Request { id: 2, first_view: false, whole_beside: false, command: with_film("kodak_gold_200", Some(0.5)) }, &data).unwrap();
                assert_eq!(quick["output_width"].as_u64(), Some(48));
                assert_eq!(quick["export_resolution"].as_bool(), Some(false));
            }
            let response = session.handle(Request { id: 3, first_view: false, whole_beside: false, command: with_film("kodak_gold_200", None) }, &data).unwrap();
            assert_eq!(response["export_resolution"].as_bool(), Some(true));
            (session.output.unwrap().image.data, std::fs::read(&preview).unwrap())
        };
        let (direct, direct_display) = settled(false);
        let (after_quick, after_quick_display) = settled(true);
        assert!(direct == after_quick, "the settled render differs after a quick frame");
        assert!(direct_display == after_quick_display, "the display buffer differs after a quick frame");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Ticket 39: a photograph's first frame comes after a decode alone (the
    /// whole photograph) and a quick frame. Its settled render matches the
    /// one a fresh helper renders straight away, in the kept output and the
    /// display buffer, and the decode reports the size and RAW-ness the
    /// render does.
    #[test]
    fn a_first_frame_after_a_decode_alone_and_a_quick_frame_is_unchanged() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-decode-first-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("input.png"), dir.join("preview.rgba"));
        let pixels = (0..96 * 64 * 3).map(|i| ((i * 53) % 255) as spektrafilm_math::Scalar / 255.0).collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(96, 64, pixels), &input, None).unwrap();
        let command = |interactive_scale: Option<f32>| {
            let Command::Render { mut params, .. } = render(&input, &preview, None, None, None) else { unreachable!() };
            params.settings.serial_grain = false;
            Command::Render {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(), paper: "kodak_portra_endura".into(),
                params, limit_preview: false, preview_path: Some(preview.clone()), interactive_scale, crop: None,
                max_source_pixels: None, screen_side: None, retain_output: None,
            }
        };
        let settled = |decode_first: bool| {
            let mut session = Session::default();
            if decode_first {
                let Command::Render { params, .. } = command(None) else { unreachable!() };
                let decoded = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Thumbnail {
                    repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(),
                    paper: "kodak_portra_endura".into(), params, long_side: 16,
                    preview_path: dir.join("decode.rgba"), crop: None, preset: None, reduced_decode: false, decode_only: true,
                    preview_colour_space: false, read_negative: None, auto_negative: None,
                } }, &data).unwrap();
                assert_eq!((decoded["source_width"].as_u64(), decoded["source_height"].as_u64()), (Some(96), Some(64)));
                assert_eq!(decoded["raw"].as_bool(), Some(false));
                assert!(session.thumbnail_source.is_none(), "a decode alone shrinks nothing");
                session.handle(Request { id: 2, first_view: false, whole_beside: false, command: command(Some(0.5)) }, &data).unwrap();
            }
            let response = session.handle(Request { id: 3, first_view: false, whole_beside: false, command: command(None) }, &data).unwrap();
            assert_eq!(response["export_resolution"].as_bool(), Some(true));
            assert_eq!(response["raw"].as_bool(), Some(false));
            (session.output.unwrap().image.data, std::fs::read(&preview).unwrap(), response["film_histogram"].clone())
        };
        let (direct, direct_display, direct_histogram) = settled(false);
        let (after, after_display, after_histogram) = settled(true);
        assert!(direct == after, "the settled render differs after a decode alone");
        assert!(direct_display == after_display, "the display buffer differs after a decode alone");
        assert_eq!(direct_histogram, after_histogram);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A screen frame is the interactive frame at its scale, and only for a
    /// photograph large enough; a smaller one is developed whole, and says so.
    #[test]
    fn a_screen_frame_is_smaller_only_for_a_large_photograph() {
        assert_eq!(screen_scale((6048, 4032), 2560), Some(2560.0 / 6048.0));
        assert_eq!(screen_scale((4032, 6048), 2560), Some(2560.0 / 6048.0));
        assert_eq!(screen_scale((3072, 2048), 2560), None, "over half its pixels");
        assert_eq!(screen_scale((2400, 1600), 1000), None, "quick enough whole");
        assert_eq!(screen_scale((6048, 4032), 0), None);

        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-screen-frame-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("input.png"), dir.join("preview.rgba"));
        let pixels = (0..96 * 64 * 3).map(|i| ((i * 53) % 255) as spektrafilm_math::Scalar / 255.0).collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(96, 64, pixels), &input, None).unwrap();
        let mut session = Session::default();
        let mut command = render(&input, &preview, None, None, None);
        let whole = session.handle(Request { id: 1, first_view: false, whole_beside: false, command }, &data).unwrap();
        let whole_display = std::fs::read(&preview).unwrap();
        command = render(&input, &preview, None, None, None);
        if let Command::Render { screen_side, .. } = &mut command {
            *screen_side = Some(48);
        }
        let asked = session.handle(Request { id: 2, first_view: false, whole_beside: false, command }, &data).unwrap();
        assert_eq!((whole["screen_frame"].as_bool(), asked["screen_frame"].as_bool()), (Some(false), Some(false)));
        assert_eq!((asked["width"].as_u64(), asked["export_resolution"].as_bool()), (Some(96), Some(true)));
        assert!(whole_display == std::fs::read(&preview).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn image_size_renders_report_sizes_reuse_pans_and_keep_drags_within_the_source() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-image-size-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("input.png"), dir.join("preview.rgba"));
        let pixels = (0..40 * 30 * 3).map(|i| ((i * 37) % 255) as spektrafilm_math::Scalar / 255.0).collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(40, 30, pixels), &input, None).unwrap();
        let mut session = Session::default();
        let mut send = |id, command| session.handle(Request { id, first_view: false, whole_beside: false, command }, &data);

        // A centred half-extent crop at 60 px develops the whole frame at 120 × 90.
        let centre = Crop { x: 0.25, y: 0.25, width: 0.5, height: 0.5, angle: 0.0 };
        let full = send(1, render(&input, &preview, Some(60), Some(centre), None)).unwrap();
        assert_eq!((full["working_width"].as_u64(), full["working_height"].as_u64()), (Some(120), Some(90)));
        assert_eq!((full["photo_crop_width"].as_u64(), full["photo_crop_height"].as_u64()), (Some(60), Some(45)));
        assert_eq!((full["output_width"].as_u64(), full["source_width"].as_u64()), (Some(120), Some(40)));
        assert_eq!(full["export_resolution"], true);
        drop(send);
        let image = session.output.as_ref().unwrap().image.data.as_ptr();

        // Panning the crop reuses the simulation and reports its own pixels.
        let mut send = |id, command| session.handle(Request { id, first_view: false, whole_beside: false, command }, &data);
        let panned = Crop { x: 0.2, y: 0.3, ..centre };
        let reused = send(2, render(&input, &preview, Some(60), Some(panned), None)).unwrap();
        assert_eq!(reused["photo_crop_width"].as_u64(), Some(60));
        assert_eq!(reused["output_width"].as_u64(), Some(120));
        drop(send);
        let retained = session.output.as_ref().unwrap();
        assert_eq!((retained.id, retained.image.data.as_ptr()), (2, image));

        // Zoomed past fit on a 3x enlargement, a drag frame stays inside the
        // source and is never saved as an export.
        let mut send = |id, command| session.handle(Request { id, first_view: false, whole_beside: false, command }, &data);
        let drag = send(3, render(&input, &preview, Some(120), None, Some(0.6))).unwrap();
        assert_eq!((drag["output_width"].as_u64(), drag["output_height"].as_u64()), (Some(40), Some(30)));
        assert_eq!(drag["export_resolution"], false);
        assert_eq!(drag["working_width"].as_u64(), Some(120));

        // Too large a request fails before allocation and keeps the last render.
        let speck = Crop { x: 0.5, y: 0.5, width: 0.002, height: 0.002, angle: 0.0 };
        let error = send(4, render(&input, &preview, Some(65_535), Some(speck), None)).unwrap_err().to_string();
        assert!(error.contains("MP limit"), "{error}");
        let mixed = {
            let Command::Render { mut params, .. } = render(&input, &preview, Some(60), None, None) else { unreachable!() };
            params.io.upscale_factor = 0.5;
            Command::Render { repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_portra_400".into(),
                paper: "kodak_portra_endura".into(), params, limit_preview: false, preview_path: Some(preview.clone()),
                interactive_scale: None, crop: None, max_source_pixels: None, screen_side: None, retain_output: None }
        };
        assert!(send(5, mixed).unwrap_err().to_string().contains("factor must be 1"));
        // Original never enlarges, whatever the target.
        let original = send(6, Command::Original { input: input.clone(), params: {
            let mut params = RuntimeParams::default(); params.io.photo_long_side_px = Some(400); Box::new(params)
        }, limit_preview: false, preview_path: preview.clone(), max_source_pixels: None }).unwrap();
        assert_eq!((original["width"].as_u64(), original["height"].as_u64()), (Some(40), Some(30)));
        drop(send);
        assert_eq!(session.output.as_ref().unwrap().id, 3);
        assert_ne!(session.output.as_ref().unwrap().image.data.as_ptr(), image);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn working_source_is_resampled_once_per_size() {
        let source = ImageBuf::from_data(4, 2, vec![0.5; 24]);
        let mut scaled = None;
        let first = working_source(&source, &mut scaled, (2, 1), rescale_preview_input_fast)
            .data
            .as_ptr();
        assert_eq!(
            working_source(&source, &mut scaled, (2, 1), rescale_preview_input_fast)
                .data
                .as_ptr(),
            first
        );
        assert_eq!(
            working_source(&source, &mut scaled, (1, 1), rescale_preview_input_fast).width,
            1
        );
        let full = working_source(&source, &mut scaled, (4, 2), rescale_preview_input_fast);
        assert_eq!(full.data.as_ptr(), source.data.as_ptr());
        assert!(scaled.is_none());
    }
    #[test]
    fn save_reads_the_apps_border_options() {
        use spektrafilm_io::border::Rgb;
        // As `saveCommand` in the app's EditorModel writes it.
        let request: Request = serde_json::from_str(
            r##"{"id": 1, "command": "save", "render_id": 1, "output": "out.png", "rotate_cw": 0,
                "border": "white", "instagram": true,
                "border_options": {"width": 0.05, "line": 0.004, "color": "#1f2a44", "line_color": "#000000"}}"##,
        )
        .unwrap();
        let Command::Save {
            border,
            border_options,
            instagram,
            save_options,
            crop_after_post,
            ..
        } = request.command
        else {
            panic!("not a save")
        };
        assert_eq!(border, Some(BorderStyle::Solid));
        assert!(instagram);
        assert_eq!(save_options.jpeg_quality, 95);
        assert!(save_options.copy_metadata);
        assert_eq!(save_options.bit_depth, None);
        assert_eq!(save_options.color_space, "sRGB");
        assert!(!crop_after_post, "existing clients retain their original Post/crop order");
        assert_eq!(
            border_options,
            BorderOptions {
                width: Some(0.05),
                color: Rgb([0x1f, 0x2a, 0x44]),
                ..Default::default()
            }
        );
    }

    #[test]
    fn export_tiled_accepts_solid_and_white_border_styles() {
        for style in ["solid", "white"] {
            let payload = format!(
                r##"{{"id": 1, "command": "export_tiled", "input": "in.dng", "film": "kodak_portra_400",
                    "paper": "kodak_portra_endura", "params": {{}}, "output": "out.jpg", "rotate_cw": 0,
                    "border": "{style}", "instagram": true,
                    "border_options": {{"width": 0.03, "line": 0.004, "color": "#ffffff", "line_color": "#000000"}}}}"##
            );
            let request: Request = serde_json::from_str(&payload).unwrap();
            let Command::ExportTiled { border, instagram, .. } = request.command else {
                panic!("not an export_tiled")
            };
            assert_eq!(border, Some(BorderStyle::Solid));
            assert!(instagram);
        }
    }

    #[test]
    fn stale_preview_cannot_be_saved() {
        let mut session = Session {
            output: Some(Rendered {
                id: 2,
                key: Value::Null,
                response: Value::Null,
                source: "source.png".into(),
                film: "kodak_gold_200".into(),
                encoding: Encoding::from(true),
                post: PostParams::default(),
                vignette: VignetteParams::default(),
                image: ImageBuf::from_data(1, 1, vec![0.0; 3]),
            }),
            ..Default::default()
        };
        let request = Request {
            id: 3,
            first_view: false, whole_beside: false,
            command: Command::Save {
                render_id: 1,
                output: "unused.png".into(),
                save_options: Default::default(),
                crop_after_post: false,
                border: None,
                border_options: BorderOptions::default(),
                instagram: false,
                crop: None,
                rotate_cw: 0,
                flip: false,
                fit: None,
                vignette: None,
            },
        };
        assert!(
            session
                .handle(request, Path::new("."))
                .unwrap_err()
                .to_string()
                .contains("preview changed")
        );
    }

    #[test]
    fn a_negative_meters_its_own_print_exposure_and_shows_its_film_density() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-negative-meter-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, preview) = (dir.join("negative.tif"), dir.join("preview.rgba"));
        let mut params = RuntimeParams::default();
        params.workflow.route = spektrafilm_core::params::ROUTE_CONVERT_PRINT.into();
        // The file is linear sRGB, as it's read.
        params.io.input_color_space = "sRGB".into();
        params.io.input_cctf_decoding = false;
        let film = profile::load_profile_by_name(&data, "kodak_portra_400").unwrap();
        let paper = profile::load_profile_by_name(&data, "kodak_portra_endura").unwrap();
        let mut filming = params.clone();
        filming.film_render.grain.active = false;
        let pipeline = Pipeline::new_with_spectral(film, paper, filming, &data).unwrap();
        // A grey a stop over mid-grey on Portra 400, scanned, after a strip
        // of clear film: a negative whose exposure is known.
        let grey = (0.184 * 2.0) as spektrafilm_math::Scalar;
        let filmed = pipeline.film_scene(ImageBuf::from_data(2, 2, vec![grey; 12]));
        let cmy: [f64; 3] = std::array::from_fn(|c| filmed.data[c] as f64);
        let converter = pipeline.film_converter();
        let (w, h) = (64u32, 40u32);
        let (clear, picture) = (converter.forward([0.0; 3]), converter.forward(cmy));
        let pixels = (0..w * h).flat_map(|i| if i % w < 8 { clear } else { picture }).map(|v| v as spektrafilm_math::Scalar).collect();
        let options = spektrafilm_io::save::SaveOptions { linear: true, ..Default::default() };
        spektrafilm_io::save::save_image_with_options(&ImageBuf::from_data(w, h, pixels), &input, None, &options).unwrap();

        let mut session = Session::default();
        let mut request = |id, command| session.handle(Request { id, first_view: false, whole_beside: false, command }, &data);
        let meter = |bounds| Command::NegativeMeter {
            input: input.clone(), source_generation: 1, film: "kodak_portra_400".into(),
            paper: "kodak_portra_endura".into(), params: Box::new(params.clone()), bounds,
        };
        let over = request(1, meter(None)).unwrap();
        let exposure = over["print_exposure"].as_f64().unwrap();
        assert!(exposure > 1.3, "a negative a stop over prints longer: {over}");
        assert_eq!(request(2, meter(Some([0.3, 0.1, 0.9, 0.9]))).unwrap()["print_exposure"].as_f64(), Some(exposure));
        assert!(request(3, meter(Some([0.0, 0.0, 0.1, 1.0]))).unwrap_err().to_string().contains("no picture"));
        assert!(request(4, meter(Some([0.5, 0.0, 0.4, 1.0]))).is_err());

        let response = request(5, Command::Render {
            repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_portra_400".into(),
            paper: "kodak_portra_endura".into(), params: Box::new(params.clone()), limit_preview: false,
            preview_path: Some(preview.clone()), interactive_scale: None, crop: None,
            max_source_pixels: None, screen_side: None, retain_output: None,
        })
        .unwrap();
        let histogram = &response["film_histogram"];
        assert_eq!(histogram["ev"].as_f64(), Some(0.0));
        let (lo, hi) = spektrafilm_core::tone_curve::STOPS;
        let over_bin = ((1.0 - lo) * 128.0 / (hi - lo)) as usize;
        for channel in histogram["counts"].as_array().unwrap() {
            let counts: Vec<u64> = channel.as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
            assert_eq!(counts.iter().sum::<u64>(), ((w - 8) * h) as u64, "the clear film isn't counted");
            let peak = (0..counts.len()).max_by_key(|&i| counts[i]).unwrap();
            assert!(peak.abs_diff(over_bin) <= 1, "the film reads a stop over: bin {peak}, want {over_bin}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `negative_check` says whether a photograph printed as a scene looks
    /// like a colour negative, as `negative_base` would once it's read as
    /// one, from the source its render decoded: no second decode.
    #[test]
    fn negative_check_reads_the_rendered_source() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-negative-check-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (w, h) = (64u32, 40u32);
        let write = |name: &str, pixel: &dyn Fn(u32, u32) -> [f64; 3]| {
            let input = dir.join(name);
            let pixels = (0..w * h).flat_map(|i| pixel(i % w, i / w));
            let image = ImageBuf::from_data(w, h, pixels.map(|v| v as spektrafilm_math::Scalar).collect());
            let options = spektrafilm_io::save::SaveOptions { linear: true, ..Default::default() };
            spektrafilm_io::save::save_image_with_options(&image, &input, None, &options).unwrap();
            input
        };
        let negative = write("negative.tif", &|x, y| {
            if x < 8 { [0.706, 0.237, 0.144] } else { [0.25 + 0.002 * x as f64, 0.06 + 0.001 * y as f64, 0.05] }
        });
        let scene = write("scene.tif", &|x, y| if y < 15 { [0.15, 0.35, 0.8] } else if y < 28 { [0.9, 0.9, 0.85] } else { [0.08, 0.3 + 0.002 * x as f64, 0.05] });
        let mut params = RuntimeParams::default();
        params.io.input_color_space = "sRGB".into();
        params.io.input_cctf_decoding = false;
        params.film_render.grain.active = false;
        assert!(!params.workflow.converts_film());

        let mut session = Session::default();
        let check = |session: &mut Session, input: &Path, generation: u64| {
            let preview = dir.join("preview.rgba");
            session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::Render {
                repairs: vec![], dodge_burn: vec![], input: input.to_path_buf(), source_generation: generation, film: "kodak_portra_400".into(),
                paper: "kodak_portra_endura".into(), params: Box::new(params.clone()), limit_preview: false,
                preview_path: Some(preview), interactive_scale: None, crop: None,
                max_source_pixels: None, screen_side: None, retain_output: None,
            } }, &data).unwrap();
            let loads = session.source_loads;
            let answer = session.handle(Request { id: 2, first_view: false, whole_beside: false, command: Command::NegativeCheck {
                input: input.to_path_buf(), source_generation: generation, film: "kodak_portra_400".into(),
                params: Box::new(params.clone()),
            } }, &data).unwrap();
            assert_eq!(session.source_loads, loads, "the rendered source is read again");
            answer["looks_negative"].as_bool().unwrap()
        };
        assert!(check(&mut session, &negative, 1), "the negative");
        assert!(!check(&mut session, &scene, 2), "the scene");
        // As negative_base says, read as a negative.
        let mut read = params.clone();
        read.workflow.route = spektrafilm_core::params::ROUTE_CONVERT_PRINT.into();
        let found = session.handle(Request { id: 3, first_view: false, whole_beside: false, command: Command::NegativeBase {
            input: negative.clone(), source_generation: 3, film: "kodak_portra_400".into(), paper: "kodak_portra_endura".into(),
            params: Box::new(read), point: None,
        } }, &data).unwrap();
        assert_eq!(found["looks_negative"].as_bool(), Some(true));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A read-as tile finds the base and prints the frame as Auto does for
    /// its film, as choosing that film does: the same picture as a tile of
    /// the detection's answer, which is Auto's own.
    #[test]
    fn a_read_as_tile_reads_the_negative_for_its_film() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-read-as-tile-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("negative.tif");
        let (w, h) = (64u32, 40u32);
        let pixels = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            if x < 8 { [0.706, 0.237, 0.144] } else { [0.25 + 0.002 * x as f64, 0.06 + 0.001 * y as f64, 0.05] }
        });
        let image = ImageBuf::from_data(w, h, pixels.map(|v| v as spektrafilm_math::Scalar).collect());
        let options = spektrafilm_io::save::SaveOptions { linear: true, ..Default::default() };
        spektrafilm_io::save::save_image_with_options(&image, &input, None, &options).unwrap();
        let mut params = RuntimeParams::default();
        params.workflow.route = spektrafilm_core::params::ROUTE_CONVERT_PRINT.into();
        params.io.input_color_space = "sRGB".into();
        params.io.input_cctf_decoding = false;
        params.film_render.grain.active = false;

        let mut session = Session::default();
        let film = "kodak_gold_200";
        let found = session.handle(Request { id: 1, first_view: false, whole_beside: false, command: Command::NegativeBase {
            input: input.clone(), source_generation: 1, film: film.into(), paper: "kodak_portra_endura".into(),
            params: Box::new(params.clone()), point: None,
        } }, &data).unwrap();
        let mut chosen = params.clone();
        chosen.film_render.base = serde_json::from_value(found["base"].clone()).unwrap();
        chosen.film_render.convert.exposure_compensation_ev = found["exposure_ev"].as_f64().unwrap();
        chosen.enlarger.m_filter_shift = found["m_filter_shift"].as_f64().unwrap() as f32;
        chosen.enlarger.y_filter_shift = found["y_filter_shift"].as_f64().unwrap() as f32;
        chosen.enlarger.print_exposure = found["print_exposure"].as_f64().unwrap() as f32;
        chosen.film_render.convert.cast_fit = serde_json::from_value(found["cast_fit"].clone()).unwrap();
        // Prep's Auto, in the picture found, changes nothing after it.
        let side = |k: &str| found["picture"][k].as_f64();
        let picture = side("x0").map(|x0| [x0, side("y0").unwrap(), side("x1").unwrap(), side("y1").unwrap()]);
        let pressed = session.handle(Request { id: 10, first_view: false, whole_beside: false, command: Command::NegativeAuto {
            input: input.clone(), source_generation: 1, film: film.into(), paper: "kodak_portra_endura".into(),
            params: Box::new(chosen.clone()), bounds: picture,
        } }, &data).unwrap();
        for key in ["m_filter_shift", "y_filter_shift", "print_exposure"] {
            assert_eq!(pressed[key], found[key], "{key}");
        }
        let mut tile = |id, params: &RuntimeParams, read_negative, name: &str| {
            let preview = dir.join(name);
            session.handle(Request { id, first_view: false, whole_beside: false, command: Command::Thumbnail {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: film.into(), paper: "kodak_portra_endura".into(),
                params: Box::new(params.clone()), long_side: 32, preview_path: preview.clone(), crop: None, preset: None,
                reduced_decode: false, decode_only: false, preview_colour_space: false, read_negative, auto_negative: None,
            } }, &data).unwrap();
            std::fs::read(preview).unwrap()
        };
        let read = tile(2, &params, Some(ReadNegative { point: None }), "read.rgba");
        assert!(read == tile(3, &chosen, None, "chosen.rgba"), "the tile shows the film as choosing it reads it");
        assert!(read != tile(4, &params, None, "stale.rgba"), "not on the other film's base");

        // A paper's tile prints the frame as Auto prints it on that paper,
        // as choosing the paper does.
        let bounds = [0.15, 0.05, 0.95, 0.95];
        let mut paper_tile = |id, params: &RuntimeParams, auto_negative, name: &str| {
            let preview = dir.join(name);
            session.handle(Request { id, first_view: false, whole_beside: false, command: Command::Thumbnail {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: film.into(), paper: "kodak_endura_premier".into(),
                params: Box::new(params.clone()), long_side: 32, preview_path: preview.clone(), crop: None, preset: None,
                reduced_decode: false, decode_only: false, preview_colour_space: false, read_negative: None, auto_negative,
            } }, &data).unwrap();
            std::fs::read(preview).unwrap()
        };
        let printed = paper_tile(5, &chosen, Some(AutoNegative { bounds: Some(bounds) }), "auto.rgba");
        let stale = paper_tile(6, &chosen, None, "carried.rgba");
        let auto = session.handle(Request { id: 7, first_view: false, whole_beside: false, command: Command::NegativeAuto {
            input: input.clone(), source_generation: 1, film: film.into(), paper: "kodak_endura_premier".into(),
            params: Box::new(chosen.clone()), bounds: Some(bounds),
        } }, &data).unwrap();
        let mut auto_printed = chosen.clone();
        auto_printed.enlarger.m_filter_shift = auto["m_filter_shift"].as_f64().unwrap() as f32;
        auto_printed.enlarger.y_filter_shift = auto["y_filter_shift"].as_f64().unwrap() as f32;
        auto_printed.enlarger.print_exposure = auto["print_exposure"].as_f64().unwrap() as f32;
        let mut paper_tile = |id, params: &RuntimeParams, name: &str| {
            let preview = dir.join(name);
            session.handle(Request { id, first_view: false, whole_beside: false, command: Command::Thumbnail {
                repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: film.into(), paper: "kodak_endura_premier".into(),
                params: Box::new(params.clone()), long_side: 32, preview_path: preview.clone(), crop: None, preset: None,
                reduced_decode: false, decode_only: false, preview_colour_space: false, read_negative: None, auto_negative: None,
            } }, &data).unwrap();
            std::fs::read(preview).unwrap()
        };
        assert!(printed == paper_tile(8, &auto_printed, "auto-applied.rgba"), "the tile shows the paper as choosing it prints");
        assert!(printed != stale, "not with the old paper's filtration");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A film's tile on a negative divided by a flat field (the film printed
    /// as a scene, so not divided) decodes a copy of its own: the main
    /// render keeps its flattened source. A light frame replaced at the
    /// same path is read again.
    #[test]
    fn a_flat_field_source_stays_through_film_tiles_and_follows_its_light_frame() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-flat-source-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (input, light, preview) = (dir.join("negative.tif"), dir.join("light.tif"), dir.join("preview.rgba"));
        let (w, h) = (48u32, 32u32);
        let save = |path: &Path, f: &dyn Fn(u32, u32) -> f64| {
            let pixels = (0..w * h).flat_map(|i| {
                let v = f(i % w, i / w);
                [v * 0.7, v * 0.25, v * 0.15]
            });
            let image = ImageBuf::from_data(w, h, pixels.map(|v| v as spektrafilm_math::Scalar).collect());
            let options = spektrafilm_io::save::SaveOptions { linear: true, ..Default::default() };
            spektrafilm_io::save::save_image_with_options(&image, path, None, &options).unwrap();
        };
        save(&input, &|x, _| 0.4 + 0.4 * x as f64 / w as f64);
        save(&light, &|x, _| 1.0 - 0.3 * (x as f64 / w as f64 - 0.5).abs());
        let mut params = RuntimeParams::default();
        params.workflow.route = spektrafilm_core::params::ROUTE_CONVERT_PRINT.into();
        params.io.input_color_space = "sRGB".into();
        params.io.input_cctf_decoding = false;
        params.film_render.convert.flat_field = light.to_string_lossy().into_owned();
        let mut scene = params.clone();
        scene.workflow = Default::default();
        scene.film_render.convert = Default::default();

        let mut session = Session::default();
        let request = |session: &mut Session, id, command| session.handle(Request { id, first_view: false, whole_beside: false, command }, &data).unwrap();
        let render = |params: &RuntimeParams| Command::Render {
            repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_portra_400".into(),
            paper: "kodak_portra_endura".into(), params: Box::new(params.clone()), limit_preview: false,
            preview_path: Some(preview.clone()), interactive_scale: None, crop: None,
            max_source_pixels: None, screen_side: None, retain_output: None,
        };
        let tile = |params: &RuntimeParams| Command::Thumbnail {
            repairs: vec![], dodge_burn: vec![], input: input.clone(), source_generation: 1, film: "kodak_gold_200".into(),
            paper: "kodak_portra_endura".into(), params: Box::new(params.clone()), long_side: 32,
            preview_path: dir.join("tile.rgba"), crop: None, preset: None, reduced_decode: false, decode_only: false,
            preview_colour_space: false, read_negative: None, auto_negative: None,
        };
        assert_eq!(request(&mut session, 1, render(&params))["flat_field"]["used"], true);
        request(&mut session, 2, tile(&scene));
        request(&mut session, 3, tile(&params));
        request(&mut session, 4, render(&params));
        assert_eq!(session.source_loads, 1, "the film's tile didn't replace the flattened source");
        let (scene_tile, negative_tile) = (session.thumbnail_wb_sources.len(), session.thumbnail_source.is_some());
        assert_eq!((scene_tile, negative_tile), (1, true));

        // The same path, another light frame (another size on disk too).
        std::thread::sleep(std::time::Duration::from_millis(20));
        let pixels = (0..w * h * 3).map(|_| 0.9 as spektrafilm_math::Scalar).collect();
        let options = spektrafilm_io::save::SaveOptions { linear: false, ..Default::default() };
        spektrafilm_io::save::save_image_with_options(&ImageBuf::from_data(w, h, pixels), &light, None, &options).unwrap();
        request(&mut session, 5, render(&params));
        assert_eq!(session.source_loads, 2, "a new light frame is read again");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn bounded_preview_optional_path_and_gpu_rgba8_work_together() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-android-phase1-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.png");
        let (w, h) = (120u32, 80u32);
        let pixels = (0..w as usize * h as usize * 3)
            .map(|i| ((i * 37) % 255) as spektrafilm_math::Scalar / 255.0)
            .collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(w, h, pixels), &input, None).unwrap();

        let mut params = RuntimeParams::default();
        params.film_render.grain.active = false;
        params.post.contrast = 15.0;

        let mut session = Session::default();
        let preview_rgba8 = dir.join("preview_rgba8.rgba");
        let preview_f32 = dir.join("preview_f32.rgba");

        // 1. Bounded preview with retain_output=false (Android preview path):
        //    source is capped to ~2400 px (60x40), true source_width/height stay 120x80.
        let r_bounded = session.handle(Request {
            id: 1,
            first_view: false, whole_beside: false,
            command: Command::Render {
                repairs: vec![], dodge_burn: vec![], input: input.clone(),
                source_generation: 1,
                film: "kodak_portra_400".into(),
                paper: "kodak_portra_endura".into(),
                params: Box::new(params.clone()),
                limit_preview: true,
                preview_path: Some(preview_rgba8.clone()),
                interactive_scale: None,
                crop: None,
                max_source_pixels: Some(2400),
                screen_side: None, retain_output: Some(false),
            },
        }, &data).unwrap();
        assert_eq!((r_bounded["source_width"].as_u64(), r_bounded["source_height"].as_u64()), (Some(120), Some(80)));
        assert_eq!((r_bounded["width"].as_u64(), r_bounded["height"].as_u64()), (Some(60), Some(40)));
        assert_eq!(r_bounded["export_resolution"], false);
        assert!(session.output.is_none(), "retain_output=false must not keep f32 scan");
        assert_eq!(session.source.as_ref().unwrap().image.width, 60);
        let rgba8_bytes = std::fs::read(&preview_rgba8).unwrap();
        assert_eq!(rgba8_bytes.len(), 60 * 40 * 4);

        // Compare GPU RGBA8 bytes against f32 write_display at the same size.
        let r_f32 = session.handle(Request {
            id: 2,
            first_view: false, whole_beside: false,
            command: Command::Render {
                repairs: vec![], dodge_burn: vec![], input: input.clone(),
                source_generation: 1,
                film: "kodak_portra_400".into(),
                paper: "kodak_portra_endura".into(),
                params: Box::new(params.clone()),
                limit_preview: true,
                preview_path: Some(preview_f32.clone()),
                interactive_scale: None,
                crop: None,
                max_source_pixels: Some(2400),
                screen_side: None, retain_output: Some(true),
            },
        }, &data).unwrap();
        assert_eq!((r_f32["width"].as_u64(), r_f32["height"].as_u64()), (Some(60), Some(40)));
        assert_eq!(session.source_loads, 1, "bounded source reused");
        let f32_bytes = std::fs::read(&preview_f32).unwrap();
        let max_diff = rgba8_bytes.iter().zip(&f32_bytes).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
        assert!(max_diff <= 1, "GPU RGBA8 preview diverged from CPU display_rgba by {max_diff}");

        // 2. Full-resolution export with preview_path: None reloads full source
        //    and skips writing any preview file, while still allowing Save.
        let r_export = session.handle(Request {
            id: 3,
            first_view: false, whole_beside: false,
            command: Command::Render {
                repairs: vec![], dodge_burn: vec![], input: input.clone(),
                source_generation: 1,
                film: "kodak_portra_400".into(),
                paper: "kodak_portra_endura".into(),
                params: Box::new(params),
                limit_preview: false,
                preview_path: None,
                interactive_scale: None,
                crop: None,
                max_source_pixels: Some(2400), // ignored when limit_preview == false
                screen_side: None, retain_output: None,
            },
        }, &data).unwrap();
        assert_eq!(session.source_loads, 2, "limit_preview=false must reload full-resolution source");
        assert_eq!((r_export["output_width"].as_u64(), r_export["output_height"].as_u64()), (Some(120), Some(80)));
        assert_eq!(r_export["export_resolution"], true);
        let saved = dir.join("export.jpg");
        session.handle(Request {
            id: 4,
            first_view: false, whole_beside: false,
            command: Command::Save {
                render_id: 3,
                output: saved.clone(),
                save_options: Default::default(),
                crop_after_post: true,
                border: None,
                border_options: BorderOptions::default(),
                instagram: false,
                crop: None,
                rotate_cw: 0,
                flip: false,
                fit: None,
                vignette: None,
            },
        }, &data).unwrap();
        let img = image::open(&saved).unwrap();
        assert_eq!((img.width(), img.height()), (120, 80));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn border_preview_renders_35mm_png_and_validates_inputs() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-border-preview-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let output = dir.join("nested/portra400_full.png");

        let cat = catalog(&data).unwrap();
        assert_eq!(cat["capabilities"]["border_preview"], true);
        assert_eq!(cat["capabilities"]["export_tiled_progress"], true);

        let mut session = Session::default();
        let response = session
            .handle(
                Request {
                    id: 1,
                    first_view: false, whole_beside: false,
                    command: Command::BorderPreview {
                        film: "kodak_portra_400".into(),
                        format: "full".into(),
                        px_per_mm: 10.0,
                        output: output.clone(),
                    },
                },
                &data,
            )
            .unwrap();
        assert_eq!((response["width"].as_u64(), response["height"].as_u64()), (Some(380), Some(350)));
        assert!(response["elapsed_ms"].as_f64().is_some());
        assert!(!output.with_extension("png.tmp").exists());
        let img = image::open(&output).unwrap();
        assert_eq!((img.width(), img.height()), (380, 350));
        assert!(img.color().has_alpha());

        let bad_fmt = session.handle(
            Request {
                id: 2,
                first_view: false, whole_beside: false,
                command: Command::BorderPreview {
                    film: "kodak_portra_400".into(),
                    format: "panorama".into(),
                    px_per_mm: 10.0,
                    output: dir.join("bad.png"),
                },
            },
            &data,
        );
        assert!(bad_fmt.unwrap_err().to_string().contains("Unknown 35mm format"));

        let bad_scale = session.handle(
            Request {
                id: 3,
                first_view: false, whole_beside: false,
                command: Command::BorderPreview {
                    film: "kodak_portra_400".into(),
                    format: "full".into(),
                    px_per_mm: 2.0,
                    output: dir.join("bad_scale.png"),
                },
            },
            &data,
        );
        assert!(bad_scale.unwrap_err().to_string().contains("Invalid px_per_mm"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn film_border_preview_renders_procedural_png_and_validates_inputs() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-film-border-preview-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let output = dir.join("nested/film_120.png");

        let cat = catalog(&data).unwrap();
        assert_eq!(cat["capabilities"]["film_border_preview"], true);

        let mut session = Session::default();
        let response = session
            .handle(
                Request {
                    id: 1,
                    first_view: false, whole_beside: false,
                    command: Command::FilmBorderPreview {
                        width: 600,
                        height: 400,
                        seed: spektrafilm_io::film120::seed_from_str("DSC_0001.NEF"),
                        output: output.clone(),
                    },
                },
                &data,
            )
            .unwrap();
        assert_eq!((response["width"].as_u64(), response["height"].as_u64()), (Some(600), Some(400)));
        let img = image::open(&output).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (600, 400));
        assert_eq!(img.get_pixel(300, 200)[3], 0);
        assert_eq!(img.get_pixel(0, 0)[3], 255);

        let bad = session.handle(
            Request {
                id: 2,
                first_view: false, whole_beside: false,
                command: Command::FilmBorderPreview {
                    width: 4,
                    height: 400,
                    seed: 0,
                    output: dir.join("bad.png"),
                },
            },
            &data,
        );
        assert!(bad.unwrap_err().to_string().contains("Invalid film border preview size"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn export_tiled_streams_progress_and_honours_cancel_path() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let dir = std::env::temp_dir().join(format!("negs-tiled-progress-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("input.png");
        let (w, h) = (64u32, 48u32);
        let pixels = (0..w as usize * h as usize * 3)
            .map(|i| ((i * 37) % 255) as spektrafilm_math::Scalar / 255.0)
            .collect();
        spektrafilm_io::save_image(&ImageBuf::from_data(w, h, pixels), &input, None).unwrap();

        let mut params = RuntimeParams::default();
        params.film_render.grain.active = false;

        let mut session = Session::default();
        let output = dir.join("out.jpg");
        let mut events: Vec<(String, usize, usize)> = Vec::new();
        let result = session
            .handle_with_progress(
                Request {
                    id: 1,
                    first_view: false, whole_beside: false,
                    command: Command::ExportTiled {
                        repairs: vec![], dodge_burn: vec![], input: input.clone(),
                        film: "kodak_portra_400".into(),
                        paper: "kodak_portra_endura".into(),
                        params: Box::new(params.clone()),
                        output: output.clone(),
                        save_options: Default::default(),
                        crop_after_post: true,
                        border: None,
                        border_options: BorderOptions::default(),
                        instagram: false,
                        crop: None,
                        rotate_cw: 0,
                        flip: false,
                        fit: None,
                        target_tile_pixels: None,
                        max_halo: None,
                        progress: true,
                        cancel_path: None,
                    },
                },
                &data,
                &mut |stage, done, total| events.push((stage.to_owned(), done, total)),
            )
            .unwrap();
        assert_eq!((result["output_width"].as_u64(), result["output_height"].as_u64()), (Some(64), Some(48)));
        assert!(output.exists());
        assert_eq!(events.first().map(|(s, d, t)| (s.as_str(), *d, *t)), Some(("decode", 0, 0)));
        assert_eq!(events.last().map(|(s, d, t)| (s.as_str(), *d, *t)), Some(("finish", 1, 1)));
        assert!(events.iter().any(|(s, d, t)| s == "tiles" && *d == *t && *t == 1));

        // When progress == false, callback must not be invoked.
        let output_silent = dir.join("silent.jpg");
        let mut silent_events = 0usize;
        session
            .handle_with_progress(
                Request {
                    id: 2,
                    first_view: false, whole_beside: false,
                    command: Command::ExportTiled {
                        repairs: vec![], dodge_burn: vec![], input: input.clone(),
                        film: "kodak_portra_400".into(),
                        paper: "kodak_portra_endura".into(),
                        params: Box::new(params.clone()),
                        output: output_silent.clone(),
                        save_options: Default::default(),
                        crop_after_post: true,
                        border: None,
                        border_options: BorderOptions::default(),
                        instagram: false,
                        crop: None,
                        rotate_cw: 0,
                        flip: false,
                        fit: None,
                        target_tile_pixels: None,
                        max_halo: None,
                        progress: false,
                        cancel_path: None,
                    },
                },
                &data,
                &mut |_, _, _| silent_events += 1,
            )
            .unwrap();
        assert_eq!(silent_events, 0);

        // Pre-existing cancel sentinel aborts export cleanly without writing output.
        let cancel_file = dir.join("cancel.flag");
        std::fs::write(&cancel_file, b"1").unwrap();
        let output_cancelled = dir.join("cancelled.jpg");
        let err = session
            .handle_with_progress(
                Request {
                    id: 3,
                    first_view: false, whole_beside: false,
                    command: Command::ExportTiled {
                        repairs: vec![], dodge_burn: vec![], input,
                        film: "kodak_portra_400".into(),
                        paper: "kodak_portra_endura".into(),
                        params: Box::new(params),
                        output: output_cancelled.clone(),
                        save_options: Default::default(),
                        crop_after_post: true,
                        border: None,
                        border_options: BorderOptions::default(),
                        instagram: false,
                        crop: None,
                        rotate_cw: 0,
                        flip: false,
                        fit: None,
                        target_tile_pixels: None,
                        max_halo: None,
                        progress: true,
                        cancel_path: Some(cancel_file),
                    },
                },
                &data,
                &mut |_, _, _| {},
            )
            .unwrap_err();
        assert!(err.to_string().contains("Export cancelled"), "{err}");
        assert!(!output_cancelled.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Order-independence & bit-identity test for Item 1 (white balance without
    /// re-decoding): stepping across As Shot, Daylight, Tungsten, Custom
    /// temperatures/tints, lens correction on/off, Prep, drag/full scale, and
    /// switching to another photo and back in a single Session must produce
    /// frames and histograms bit-identical to a fresh Session for each step.
    #[test]
    fn white_balance_reuse_is_order_independent_and_bit_identical() {
        use spektrafilm_io::{LensCorrection, RawWhiteBalance, RawWhiteBalanceMode};
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let data = repo.join("data");
        let photo_a = repo.join("web/sample/DSC_6028.dng");
        let photo_b = repo.join("web/sample/DSC_6008.dng");
        if !photo_a.is_file() || !photo_b.is_file() {
            return;
        }

        let dir = std::env::temp_dir().join(format!("negs-wb-order-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let make_params = |wb: RawWhiteBalance, lens: bool, prep_highlights: f32| {
            let mut p = RuntimeParams::default();
            p.io.raw_white_balance = wb;
            p.io.lens_correction = if lens { LensCorrection::ON } else { LensCorrection::default() };
            p.camera.auto_exposure = true;
            p.prep.highlights = prep_highlights;
            p
        };

        let wb_as_shot = RawWhiteBalance::default();
        let wb_daylight = RawWhiteBalance { mode: RawWhiteBalanceMode::Daylight, temperature: 5500.0, tint: 1.0 };
        let wb_tungsten = RawWhiteBalance { mode: RawWhiteBalanceMode::Tungsten, temperature: 5500.0, tint: 1.0 };
        let wb_3000 = RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 3000.0, tint: 0.85 };
        let wb_8000 = RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 8000.0, tint: 1.3 };

        // Deterministic sequence exercising every cache transition & photo switch.
        let steps: Vec<(&Path, RawWhiteBalance, bool, Option<f32>, f32)> = vec![
            (&photo_a, wb_as_shot, false, Some(0.5), 0.0),
            (&photo_a, wb_3000, false, Some(0.5), 0.0),
            (&photo_a, wb_8000, false, Some(0.5), 0.0),
            (&photo_a, wb_daylight, false, None, 0.0),
            (&photo_a, wb_tungsten, false, None, -30.0),
            (&photo_a, wb_3000, true, Some(0.5), 0.0),
            (&photo_a, wb_8000, true, None, 0.0),
            (&photo_a, wb_3000, false, None, -30.0),
            (&photo_a, wb_as_shot, false, None, 0.0),
            (&photo_b, wb_3000, false, Some(0.5), 0.0),
            (&photo_b, wb_8000, false, None, 0.0),
            (&photo_a, wb_8000, false, Some(0.5), 0.0),
            (&photo_a, wb_3000, false, None, 0.0),
            (&photo_a, wb_daylight, false, Some(0.5), 0.0),
        ];

        let mut reused_session = Session::default();
        for (i, &(photo, wb, lens, scale, prep_hl)) in steps.iter().enumerate() {
            let params = make_params(wb, lens, prep_hl);
            let out_reused = dir.join(format!("reused_{i}.rgba"));
            let out_fresh = dir.join(format!("fresh_{i}.rgba"));
            let req = |id, preview_path| Request {
                id,
                first_view: false, whole_beside: false,
                command: Command::Render {
                    input: photo.to_path_buf(),
                    source_generation: 0,
                    film: "kodak_portra_400".into(),
                    paper: "kodak_portra_endura".into(),
                    params: Box::new(params.clone()),
                    limit_preview: false,
                    preview_path: Some(preview_path),
                    interactive_scale: scale,
                    crop: None,
                    max_source_pixels: None,
                    screen_side: None, retain_output: Some(true),
                    repairs: vec![],
                    dodge_burn: vec![],
                },
            };
            let ans_reused = reused_session.handle(req((i + 1) as u64, out_reused.clone()), &data).unwrap();
            let mut fresh_session = Session::default();
            let ans_fresh = fresh_session.handle(req(1, out_fresh.clone()), &data).unwrap();
            let bytes_reused = std::fs::read(&out_reused).unwrap();
            let bytes_fresh = std::fs::read(&out_fresh).unwrap();
            assert_eq!(
                bytes_reused, bytes_fresh,
                "step {i} ({}, wb={wb:?}, lens={lens}, scale={scale:?}, prep_hl={prep_hl}): pixel mismatch vs fresh session",
                photo.display()
            );
            assert_eq!(
                ans_reused["film_histogram"], ans_fresh["film_histogram"],
                "step {i}: histogram mismatch vs fresh session"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Special-case workflows for Item 1: flat-field negatives, Heal repairs
    /// (add/remove/HealSources), negative conversion (`converts_film`), slide
    /// scan (`scan_film: true`), `gpu_rgba8` (`retain_output: Some(false)`),
    /// `Original`, `Thumbnail` (reduced & preset `own_decode`), and `Save`
    /// across WB changes — every output must be bit-identical to a fresh Session.
    #[test]
    fn white_balance_special_workflows_are_bit_identical() {
        use spektrafilm_io::{RawWhiteBalance, RawWhiteBalanceMode};
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let data = repo.join("data");
        let photo = repo.join("web/sample/DSC_6028.dng");
        let light = repo.join("web/sample/DSC_6008.dng");
        if !photo.is_file() || !light.is_file() {
            return;
        }

        let dir = std::env::temp_dir().join(format!("negs-wb-special-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let wb_as_shot = RawWhiteBalance::default();
        let wb_3000 = RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 3000.0, tint: 0.85 };
        let wb_8000 = RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 8000.0, tint: 1.3 };
        let wb_daylight = RawWhiteBalance { mode: RawWhiteBalanceMode::Daylight, temperature: 5500.0, tint: 1.0 };

        let repair = Repair {
            points: vec![[0.45, 0.50]],
            radius: 0.03,
            source: [0.12, -0.08],
        };

        let mut reused = Session::default();
        let mut req_id = 0u64;
        let check_render = |reused: &mut Session, req_id: &mut u64, label: &str, film: &str, paper: &str, params: RuntimeParams, scale: Option<f32>, retain: bool, repairs: Vec<Repair>| {
            *req_id += 1;
            let out_r = dir.join(format!("{label}_reused.rgba"));
            let out_f = dir.join(format!("{label}_fresh.rgba"));
            let mk = |id, path| Request {
                id,
                first_view: false, whole_beside: false,
                command: Command::Render {
                    input: photo.clone(),
                    source_generation: 0,
                    film: film.into(),
                    paper: paper.into(),
                    params: Box::new(params.clone()),
                    limit_preview: false,
                    preview_path: Some(path),
                    interactive_scale: scale,
                    crop: None,
                    max_source_pixels: None,
                    screen_side: None, retain_output: Some(retain),
                    repairs: repairs.clone(),
                    dodge_burn: vec![],
                },
            };
            let ans_r = reused.handle(mk(*req_id, out_r.clone()), &data).unwrap();
            let mut fresh = Session::default();
            let ans_f = fresh.handle(mk(1, out_f.clone()), &data).unwrap();
            assert_eq!(std::fs::read(&out_r).unwrap(), std::fs::read(&out_f).unwrap(), "{label}: pixel mismatch");
            assert_eq!(ans_r["film_histogram"], ans_f["film_histogram"], "{label}: histogram mismatch");
        };

        // 1. Heal repairs added, WB changed, repair removed, WB changed again.
        let p_wb = |wb| {
            let mut p = RuntimeParams::default();
            p.io.raw_white_balance = wb;
            p.camera.auto_exposure = true;
            p
        };
        check_render(&mut reused, &mut req_id, "heal_clean_3000", "kodak_portra_400", "kodak_portra_endura", p_wb(wb_3000), None, true, vec![]);
        check_render(&mut reused, &mut req_id, "heal_add_3000", "kodak_portra_400", "kodak_portra_endura", p_wb(wb_3000), None, true, vec![repair.clone()]);
        check_render(&mut reused, &mut req_id, "heal_wb_8000", "kodak_portra_400", "kodak_portra_endura", p_wb(wb_8000), None, true, vec![repair.clone()]);
        check_render(&mut reused, &mut req_id, "heal_rm_8000", "kodak_portra_400", "kodak_portra_endura", p_wb(wb_8000), None, true, vec![]);
        check_render(&mut reused, &mut req_id, "heal_clean_3000b", "kodak_portra_400", "kodak_portra_endura", p_wb(wb_3000), Some(0.5), true, vec![]);

        // HealSources on a D65Unadjusted source, then WB change.
        req_id += 1;
        let hs_r = reused.handle(Request {
            id: req_id,
            first_view: false, whole_beside: false,
            command: Command::HealSources {
                input: photo.clone(),
                source_generation: 0,
                params: Box::new(p_wb(wb_3000)),
                repairs: vec![],
                points: vec![[0.5, 0.5]],
                radius: 0.03,
            },
        }, &data).unwrap();
        let mut fresh = Session::default();
        let hs_f = fresh.handle(Request {
            id: 1,
            first_view: false, whole_beside: false,
            command: Command::HealSources {
                input: photo.clone(),
                source_generation: 0,
                params: Box::new(p_wb(wb_3000)),
                repairs: vec![],
                points: vec![[0.5, 0.5]],
                radius: 0.03,
            },
        }, &data).unwrap();
        assert_eq!(hs_r["sources"], hs_f["sources"], "HealSources mismatch");
        check_render(&mut reused, &mut req_id, "after_heal_sources_8000", "kodak_portra_400", "kodak_portra_endura", p_wb(wb_8000), None, true, vec![]);

        // 2. Slide scan (`scan_film: true`) + gpu_rgba8 (`retain: false`) across WB changes.
        for (tag, wb) in [("3000", wb_3000), ("8000", wb_8000), ("day", wb_daylight)] {
            let mut p = p_wb(wb);
            p.io.scan_film = true;
            check_render(&mut reused, &mut req_id, &format!("slide_{tag}"), "fujifilm_velvia_100", "fujifilm_velvia_100", p, None, true, vec![]);
            check_render(&mut reused, &mut req_id, &format!("rgba8_{tag}"), "kodak_portra_400", "kodak_portra_endura", p_wb(wb), None, false, vec![]);
        }

        // 3. Original view on a D65Unadjusted source.
        check_render(&mut reused, &mut req_id, "pre_orig_3000", "kodak_portra_400", "kodak_portra_endura", p_wb(wb_3000), Some(0.5), true, vec![]);
        for (tag, wb) in [("3000", wb_3000), ("8000", wb_8000)] {
            check_render(&mut reused, &mut req_id, &format!("orig_prep_{tag}"), "kodak_portra_400", "kodak_portra_endura", p_wb(wb), None, true, vec![]);
            let orig_r = dir.join(format!("orig_{tag}_r.rgba"));
            let orig_f = dir.join(format!("orig_{tag}_f.rgba"));
            req_id += 1;
            let mk_orig = |id, path| Request {
                id,
                first_view: false, whole_beside: false,
                command: Command::Original {
                    input: photo.clone(),
                    params: Box::new(p_wb(wb)),
                    limit_preview: true,
                    preview_path: path,
                    max_source_pixels: None,
                },
            };
            reused.handle(mk_orig(req_id, orig_r.clone()), &data).unwrap();
            let mut fresh = Session::default();
            fresh.handle(mk_orig(1, orig_f.clone()), &data).unwrap();
            assert_eq!(std::fs::read(&orig_r).unwrap(), std::fs::read(&orig_f).unwrap(), "Original {tag} mismatch");
        }

        // 4. Negative workflow (`converts_film`) with and without flat field across WBs.
        let p_neg = |wb, flat: Option<&Path>| {
            let mut p = p_wb(wb);
            p.workflow.route = spektrafilm_core::params::ROUTE_CONVERT_PRINT.into();
            p.film_render.convert.flat_field = flat.map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            p
        };
        for (tag, wb, flat) in [
            ("neg_noflat_3000", wb_3000, None),
            ("neg_noflat_8000", wb_8000, None),
            ("neg_flat_3000", wb_3000, Some(light.as_path())),
            ("neg_flat_8000", wb_8000, Some(light.as_path())),
            ("neg_flat_asshot", wb_as_shot, Some(light.as_path())),
            ("neg_noflat_8000b", wb_8000, None),
        ] {
            check_render(&mut reused, &mut req_id, tag, "kodak_portra_400", "kodak_portra_endura", p_neg(wb, flat), None, true, vec![]);
        }

        // 5. Reduced thumbnail -> WB change at reduced size -> upgrade to full-res render.
        // Start from a fresh session so both sides begin with `reduced_decode: true`.
        let mut thumb_session = Session::default();
        let thumb_r = dir.join("thumb_r.rgba");
        let thumb_f = dir.join("thumb_f.rgba");
        for (tag, wb) in [("3000", wb_3000), ("8000", wb_8000)] {
            req_id += 1;
            let mk_thumb = |id, path| Request {
                id,
                first_view: false, whole_beside: false,
                command: Command::Thumbnail {
                    input: photo.clone(),
                    source_generation: 0,
                    film: "kodak_portra_400".into(),
                    paper: "kodak_portra_endura".into(),
                    params: Box::new(p_wb(wb)),
                    long_side: 256,
                    preview_path: path,
                    crop: None,
                    preset: None,
                    reduced_decode: true,
                    decode_only: false,
                    preview_colour_space: false,
                    read_negative: None,
                    auto_negative: None,
                    repairs: vec![],
                    dodge_burn: vec![],
                },
            };
            thumb_session.handle(mk_thumb(req_id, thumb_r.clone()), &data).unwrap();
            let mut fresh = Session::default();
            fresh.handle(mk_thumb(1, thumb_f.clone()), &data).unwrap();
            assert_eq!(std::fs::read(&thumb_r).unwrap(), std::fs::read(&thumb_f).unwrap(), "Thumbnail {tag} mismatch");
        }
        check_render(&mut thumb_session, &mut req_id, "after_reduced_thumb_8000", "kodak_portra_400", "kodak_portra_endura", p_wb(wb_8000), None, true, vec![]);

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn grain_loupe_rpc_returns_stats_and_respects_rotation_and_flip() {
        let dir = std::env::temp_dir().join(format!("negs-loupe-rpc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let preview = dir.join("preview.rgba");
        let output = dir.join("loupe.rgba");
        let (w, h) = (64u32, 64u32);
        let mut rgba = vec![255u8; (w * h * 4) as usize];
        let mut rng = 12345u32;
        for y in 0..h {
            for x in 0..w {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                let n = ((rng >> 24) as i32 - 128) / 4;
                let base = if x < 32 { 100 } else { 140 };
                let v = (base + n).clamp(0, 255) as u8;
                let i = ((y * w + x) * 4) as usize;
                rgba[i] = v;
                rgba[i + 1] = v;
                rgba[i + 2] = v;
                rgba[i + 3] = 255;
            }
        }
        std::fs::write(&preview, &rgba).unwrap();

        let mut session = Session::default();
        let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let res = session
            .handle(
                Request {
                    id: 1,
                    first_view: false,
                    whole_beside: false,
                    command: Command::GrainLoupe {
                        preview_path: preview.clone(),
                        width: w,
                        height: h,
                        x: 0.25,
                        y: 0.5,
                        zoom: 4,
                        mode: "residual".into(),
                        out_size: 96,
                        film_format_mm: 36.0,
                        crop: None,
                        rotation: 0,
                        flip: true,
                        output_path: output.clone(),
                    },
                },
                &data,
            )
            .unwrap();
        assert_eq!(res["width"].as_u64(), Some(96));
        assert_eq!(res["height"].as_u64(), Some(96));
        assert!(res["luma_rms_pct"].as_f64().unwrap() > 1.0);
        assert!(res["rg_corr"].as_f64().unwrap() > 0.99);
        let bytes = std::fs::read(&output).unwrap();
        assert_eq!(bytes.len(), 96 * 96 * 4);

        // Verify flip: rendered mode at x=0.25 with flip=true reads the brighter right half (base 140).
        session
            .handle(
                Request {
                    id: 2,
                    first_view: false,
                    whole_beside: false,
                    command: Command::GrainLoupe {
                        preview_path: preview,
                        width: w,
                        height: h,
                        x: 0.1,
                        y: 0.5,
                        zoom: 8,
                        mode: "rendered".into(),
                        out_size: 64,
                        film_format_mm: 36.0,
                        crop: None,
                        rotation: 0,
                        flip: true,
                        output_path: output.clone(),
                    },
                },
                &data,
            )
            .unwrap();
        let flipped_bytes = std::fs::read(&output).unwrap();
        let mean_r: f64 = flipped_bytes.chunks_exact(4).map(|p| p[0] as f64).sum::<f64>() / (64.0 * 64.0);
        assert!(mean_r > 125.0, "expected flipped right half (~140), got {mean_r}");

        std::fs::remove_dir_all(dir).unwrap();
    }
}
