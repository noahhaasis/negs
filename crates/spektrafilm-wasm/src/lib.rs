//! Browser entry points for the spektrafilm engine.
//!
//! The page registers the data files a render reads (see
//! [`spektrafilm_core::data_fs`]), loads a photograph's bytes and renders it
//! to sRGB RGBA8. A render that read an unregistered file reports the paths
//! in [`Rendered::missing`]; the page fetches them and renders again.
#![cfg(target_arch = "wasm32")]

mod export;

use spektrafilm_core::{data_fs, params::RuntimeParams, pipeline::Pipeline, preview, profile};
use spektrafilm_gpu::{
    ChainOutput, ChainResult, ComputeBackend,
    cpu_backend::CpuBackend,
    wgpu_backend::{BorderView, View, WgpuBackend},
};
use spektrafilm_io::encoding::Encoding;
use spektrafilm_math::image::ImageBuf;
use std::{
    cell::RefCell,
    path::Path,
    rc::Rc,
    sync::atomic::{AtomicU32, Ordering},
};
use wasm_bindgen::prelude::*;

/// Start rayon's Web Workers: `await initThreadPool(navigator.hardwareConcurrency)`
/// before the first render, which must then run off the main thread.
#[cfg(feature = "threads")]
pub use wasm_bindgen_rayon::init_thread_pool;

/// Wakes rayon's workers after the page terminated them, so they end: Safari
/// doesn't end a worker that waits in `memory.atomic.wait`, as idle ones do,
/// and their shared memory stayed taken until the tab closed.
#[cfg(feature = "threads")]
#[wasm_bindgen(js_name = wakeThreadPool)]
pub fn wake_thread_pool() {
    rayon::spawn_broadcast(|_| {});
}

/// Where the engine looks for its data; the page registers files under it.
const DATA_DIR: &str = "/data";

#[wasm_bindgen(start)]
fn start() {
    std::panic::set_hook(Box::new(|info| {
        console_error_panic_hook::hook(info);
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("panic");
        let location = info.location().map(|l| format!(" at {}:{}", l.file(), l.line())).unwrap_or_default();
        report_panic(INSTANCE.load(Ordering::Relaxed), &format!("{message}{location}"));
    }));
}

/// The page's name for this engine, which its panic reports carry: with
/// threads, the memory and so this are shared with rayon's workers.
static INSTANCE: AtomicU32 = AtomicU32::new(0);

#[wasm_bindgen(js_name = setInstance)]
pub fn set_instance(instance: u32) {
    INSTANCE.store(instance, Ordering::Relaxed);
}

// A panic aborts its thread. On a rayon worker that leaves the engine's
// thread waiting forever, so tell the page directly, which then replaces the
// engine.
#[wasm_bindgen(inline_js = "export function report_panic(instance, message) {
    try { new BroadcastChannel('negs-engine-panic').postMessage({ instance, message }); } catch {}
}")]
extern "C" {
    fn report_panic(instance: u32, message: &str);
}

/// Make a data file readable, at its path relative to the data directory
/// (`profiles/kodak_portra_400.json`).
#[wasm_bindgen(js_name = registerData)]
pub fn register_data(path: &str, bytes: Vec<u8>) {
    data_fs::register(Path::new(DATA_DIR).join(path), bytes);
}

/// The lens database (`data/lensfun/lensfun.json`), for RAWs whose camera
/// recorded no lens corrections. Without it only the recorded ones are made.
#[wasm_bindgen(js_name = useLensDatabase)]
pub fn use_lens_database(json: &[u8]) -> Result<(), JsError> {
    spektrafilm_io::lens::database::use_bytes(json).map_err(js_error)
}

/// The stock catalog of these profiles, as the native helper's `catalog`
/// gives it (without its protocol fields), as JSON. Their profiles must be
/// registered; `web/make-catalog.mjs` runs it at build time.
#[wasm_bindgen]
pub fn catalog(stocks: Vec<String>) -> Result<String, JsError> {
    let catalog = spektrafilm_core::catalog::catalog(Path::new(DATA_DIR), stocks).map_err(|e| JsError::new(&e.to_string()))?;
    Ok(catalog.to_string())
}

/// The enlarger M/Y filter shifts that print a mid-grey neutral with these
/// settings, as the native helper's `balance_print`
/// ([`spektrafilm_core::print_balance`]); image-independent, on the CPU.
#[wasm_bindgen(js_name = balancePrint)]
pub fn balance_print(film: &str, paper: &str, params_json: &str) -> Result<Balanced, JsError> {
    let started = web_time::Instant::now();
    let params = parse_params(params_json).map_err(js_error)?;
    let data = Path::new(DATA_DIR);
    data_fs::take_missing();
    let solved = (|| -> Result<(f64, f64), String> {
        spektrafilm_core::print_balance::solve_neutral_filter_shifts(
            profile::load_profile_by_name(data, film).map_err(|e| e.to_string())?,
            profile::load_profile_by_name(data, paper).map_err(|e| e.to_string())?,
            &params,
            data,
            spektrafilm_core::print_balance::MIDGRAY,
        )
    })();
    // A missing neutral-filter database falls back silently, so check even
    // when it solved.
    let missing = missing();
    if !missing.is_empty() {
        return Ok(Balanced { m_filter_shift: 0.0, y_filter_shift: 0.0, elapsed_ms: 0.0, missing });
    }
    let (m, y) = solved.map_err(|e| JsError::new(&e))?;
    Ok(Balanced {
        m_filter_shift: m,
        y_filter_shift: y,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        missing,
    })
}

#[wasm_bindgen(getter_with_clone)]
pub struct Balanced {
    #[wasm_bindgen(js_name = mFilterShift)]
    pub m_filter_shift: f64,
    #[wasm_bindgen(js_name = yFilterShift)]
    pub y_filter_shift: f64,
    #[wasm_bindgen(js_name = elapsedMs)]
    pub elapsed_ms: f64,
    /// Data files the solver read but nobody registered, as
    /// [`Rendered::missing`]: register them and solve again.
    pub missing: Vec<String>,
}

/// A preset file's settings applied to the edit's params (`current`, as
/// JSON), as desktop applies one: [`spektrafilm_core::presets::import`] and
/// [`spektrafilm_core::presets::apply_on`]. A file that holds everything
/// keeps the [`presets::KEPT`] values the edit's, except the Prep sliders and
/// CAT16 when it carries them; one that says what it includes changes only
/// that. `film` and `paper` are the edit's, which a preset that leaves one
/// out keeps: pass them. The result also has the file's `includes`, its
/// `border` and the params paths it overwrites (`takes`). The stocks'
/// profiles must be registered; until they are, `missing` names them (and
/// `error` says the stock is unknown, which is the reason should they not
/// exist).
///
/// [`presets::KEPT`]: spektrafilm_core::presets::KEPT
#[wasm_bindgen(js_name = importPreset)]
pub fn import_preset(
    text: &str,
    current_json: &str,
    film: Option<String>,
    paper: Option<String>,
) -> Result<PresetResult, JsError> {
    let current = parse_params(current_json).map_err(js_error)?;
    let data = Path::new(DATA_DIR);
    data_fs::take_missing();
    let imported = spektrafilm_core::presets::import(text, data).and_then(|preset| {
        let film = film.as_deref().unwrap_or(&preset.film);
        let paper = paper.as_deref().unwrap_or(&preset.paper);
        let applied = spektrafilm_core::presets::apply_on(&preset, film, paper, &current, data)?;
        Ok((preset, applied))
    });
    let missing = missing();
    Ok(match imported {
        Ok((preset, applied)) => {
            let takes = spektrafilm_core::presets::taken(&preset, current.workflow.converts_film());
            let params = serde_json::to_string(&applied.params).map_err(|e| JsError::new(&e.to_string()))?;
            PresetResult {
                film: applied.film,
                paper: applied.paper,
                text: params,
                includes: preset.includes.as_ref().map(|includes| includes.to_json().to_string()),
                border: preset.includes.and_then(|includes| includes.border).map(|border| border.to_string()),
                takes,
                missing,
                ..Default::default()
            }
        }
        Err(error) => PresetResult { error, missing, ..Default::default() },
    })
}

/// The edit as a preset file Python spektrafilm and desktop Negs load
/// ([`spektrafilm_core::presets::export`]), in `text`: all its settings, or
/// those `selection_json` names (`spektrafilm_core::preset_selection`), with
/// the border of `border_json` when there is one. `missing` and `error` as
/// for [`import_preset`].
#[wasm_bindgen(js_name = exportPreset)]
pub fn export_preset(
    film: &str,
    paper: &str,
    params_json: &str,
    selection_json: Option<String>,
    border_json: Option<String>,
) -> Result<PresetResult, JsError> {
    let params = parse_params(params_json).map_err(js_error)?;
    let json = |text: Option<String>| -> Result<Option<serde_json::Value>, JsError> {
        text.map(|text| serde_json::from_str(&text).map_err(|e| JsError::new(&e.to_string()))).transpose()
    };
    let selection = json(selection_json)?;
    if selection.as_ref().is_some_and(|s| !s.is_object()) {
        return Err(JsError::new("A preset's selection must be an object"));
    }
    let selection = selection.as_ref().map(spektrafilm_core::preset_selection::Selection::from_json);
    let border = json(border_json)?;
    data_fs::take_missing();
    let exported = spektrafilm_core::presets::export(film, paper, &params, selection.as_ref(), border.as_ref(), Path::new(DATA_DIR));
    let missing = missing();
    Ok(match exported {
        Ok(text) => PresetResult { text, missing, ..Default::default() },
        Err(error) => PresetResult { error, missing, ..Default::default() },
    })
}

/// The edit's film/paper look as a `size`³ CUBE file, as desktop's Export
/// LUT ([`spektrafilm_core::lut_export::cube`]), in `text`; image-
/// independent, on the CPU. `missing` and `error` as for [`import_preset`]:
/// a missing data file can fall back silently, so register the `missing`
/// files and export again even when it succeeded.
#[wasm_bindgen(js_name = exportLut)]
pub fn export_lut(film: &str, paper: &str, params_json: &str, size: u32) -> Result<PresetResult, JsError> {
    let params = parse_params(params_json).map_err(js_error)?;
    data_fs::take_missing();
    let exported = spektrafilm_core::lut_export::cube(Path::new(DATA_DIR), film, paper, params, size);
    let missing = missing();
    Ok(match exported {
        Ok(text) => PresetResult { text, missing, ..Default::default() },
        Err(error) => PresetResult { error, missing, ..Default::default() },
    })
}

#[wasm_bindgen(getter_with_clone)]
#[derive(Default)]
pub struct PresetResult {
    pub film: String,
    pub paper: String,
    /// The applied params as JSON (import), the preset file (export) or the
    /// CUBE file (LUT export).
    pub text: String,
    /// Why it failed, for the user; empty if it didn't.
    pub error: String,
    pub missing: Vec<String>,
    /// An imported preset's `negs_includes` as JSON; unset for a file that
    /// holds everything.
    pub includes: Option<String>,
    /// Its border as JSON, if it has one.
    pub border: Option<String>,
    /// The params paths it overwrites.
    pub takes: Vec<String>,
}

/// Applies post-crop vignette to an 8-bit sRGB RGBA buffer (used by web exports and thumbnails).
#[wasm_bindgen(js_name = applyVignette)]
pub fn apply_vignette(mut rgba: Vec<u8>, width: u32, height: u32, vignette: Vec<f32>) -> Vec<u8> {
    if vignette.len() == 4 {
        let params = spektrafilm_io::vignette::VignetteParams {
            amount: vignette[0],
            midpoint: vignette[1],
            roundness: vignette[2],
            feather: vignette[3],
        };
        if !params.is_identity() {
            spektrafilm_io::vignette::apply_rgba8_srgb(&mut rgba, width, height, &params);
        }
    }
    rgba
}

/// A presentation border around an exported frame's sRGB RGBA8 bytes, as
/// the CLI adds one (`spektrafilm-io::border`): `style` (`solid`, `keyline`,
/// `film` or `35mm`) with `options` (a `BorderOptions` object), and with
/// `instagram` the 3:4 extension; `film` picks the 35mm edge print. The
/// bytes are bordered as encoded sRGB values (byte / 255) and rounded back.
/// Textures it reads but nobody registered come back in `missing`, as for
/// renders.
#[wasm_bindgen(js_name = addBorder)]
pub fn add_border(
    rgba: &[u8],
    width: u32,
    height: u32,
    style: &str,
    options_json: &str,
    instagram: bool,
    film: &str,
) -> Result<Bordered, JsError> {
    use spektrafilm_io::border;
    let started = web_time::Instant::now();
    let style: border::BorderStyle = style.parse().map_err(js_error)?;
    let options: border::BorderOptions = serde_json::from_str(options_json).map_err(|e| JsError::new(&e.to_string()))?;
    let encoding = Encoding::new("sRGB", true);
    let pixels = (width as usize) * (height as usize);
    if rgba.len() != pixels * 4 {
        return Err(JsError::new("the bytes aren't width × height RGBA"));
    }
    let data = rgba
        .chunks_exact(4)
        .flat_map(|p| [p[0], p[1], p[2]])
        .map(|v| spektrafilm_math::precision::from_f32(v as f32 / 255.0))
        .collect();
    let image = ImageBuf::from_data(width, height, data);
    data_fs::take_missing();
    let bordered = border::add_border_with(&image, style, &options, film, encoding, &load_data_image);
    let missing = missing();
    if !missing.is_empty() {
        return Ok(Bordered { width: 0, height: 0, rgba: Vec::new(), elapsed_ms: 0.0, missing });
    }
    let mut bordered = bordered.map_err(js_error)?;
    drop(image);
    if instagram {
        bordered = border::extend_for_instagram(&bordered, style, &options, encoding);
    }
    let mut out = Vec::with_capacity(bordered.data.len() / 3 * 4);
    for p in bordered.data.chunks_exact(3) {
        for &v in p {
            out.push((spektrafilm_math::precision::to_f32(v).clamp(0.0, 1.0) * 255.0).round() as u8);
        }
        out.push(255);
    }
    Ok(Bordered {
        width: bordered.width,
        height: bordered.height,
        rgba: out,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        missing,
    })
}

#[wasm_bindgen(getter_with_clone)]
pub struct Bordered {
    pub width: u32,
    pub height: u32,
    /// sRGB RGBA8, empty when `missing` isn't.
    pub rgba: Vec<u8>,
    #[wasm_bindgen(js_name = elapsedMs)]
    pub elapsed_ms: f64,
    pub missing: Vec<String>,
}

/// A registered image in the data directory, decoded.
fn load_data_image(path: &str) -> anyhow::Result<image::DynamicImage> {
    let bytes = data_fs::read(&Path::new(DATA_DIR).join(path)).map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
    Ok(image::load_from_memory(&bytes)?)
}

/// The module's memory, which only grows: its high-water mark. wasm32 caps
/// it at 4 GiB.
#[wasm_bindgen(js_name = memoryBytes)]
pub fn memory_bytes() -> f64 {
    (core::arch::wasm32::memory_size(0) * 65536) as f64
}

#[wasm_bindgen(getter_with_clone)]
pub struct Rendered {
    pub width: u32,
    pub height: u32,
    /// sRGB RGBA8, empty when `missing` isn't or the frame was presented.
    pub rgba: Vec<u8>,
    /// Unclipped scan RGB, only for the diagnostic `renderRaw` entry point.
    /// Normal rendering never allocates or reads back this extra buffer.
    pub scan: Vec<f32>,
    /// Drawn on the engine's canvas (`Engine.setCanvas`) instead.
    pub presented: bool,
    /// Data files the render read but nobody registered, relative to the data
    /// directory. Register them and render again: the result may have used
    /// fallbacks in their place.
    pub missing: Vec<String>,
    pub backend: String,
    #[wasm_bindgen(js_name = elapsedMs)]
    pub elapsed_ms: f64,
    /// Where the time went, `stage ms` pairs.
    pub stages: String,
}

#[wasm_bindgen]
pub struct Engine {
    state: Rc<RefCell<State>>,
}

struct State {
    /// WebGPU, or the CPU engine.
    backend: Rc<dyn ComputeBackend>,
    /// The backend when it's WebGPU.
    gpu: Option<Rc<WgpuBackend>>,
    /// Whether the GPU has a canvas to present on.
    canvas: bool,
    source: Option<Keyed>,
    /// The source resampled for the last two render sizes: an interactive
    /// frame and a settled one, as a slider moves and stops.
    scaled: Vec<(Scaled, Keyed)>,
    /// The last image key handed out.
    keys: u64,
    /// Prep's output for the settled and the interactive frame
    /// (`Pipeline::with_prepared_frame`), so edits after Prep skip it: each
    /// slot only sees its kind's one resample of `source` per size, and is
    /// emptied with the source.
    prepared: [spektrafilm_core::prep::PreparedFrame; 2],
    /// The full source's auto-exposure metering frame, so every render size
    /// meters alike, as the desktop apps do; made on first use.
    metering: Option<ImageBuf>,
    /// The last metered auto-exposure EV, by everything metering reads: a
    /// slider that doesn't change those skips the spectral pass.
    autoexposure: Option<(String, f64)>,
    input_colour: Option<spektrafilm_io::InputColour>,
    lens_support: spektrafilm_io::lens::Support,
    /// The spectral pipeline of the last render, by `preview_pipeline_cache_key`.
    pipeline: Option<(String, Pipeline)>,
    /// The source reduced for the stock previews ([`Engine::thumbnail`]).
    thumbnail_source: Option<Rc<ImageBuf>>,
    /// Their calibrated pipelines, most recent last, by the same key: a
    /// stock's outlives edits that don't change it (exposure, grain…), and
    /// the render takes one when a tile's stock is chosen.
    thumbnail_pipelines: Vec<(String, Pipeline)>,
    /// Their metered auto-exposure EVs, by [`metered_key`], most recent
    /// last: metering is a CPU spectral pass, most of a tile's time.
    thumbnail_autoexposure: Vec<(String, f64)>,
    /// The frame on the canvas, when the GPU made it from a scan it still
    /// may hold: everything it was rendered from but the Post settings
    /// ([`look_key`]), and its size. A change to Post alone then makes it
    /// again from that scan ([`WgpuBackend::repost`]).
    shown: Option<(String, (u32, u32))>,
}

#[wasm_bindgen]
impl Engine {
    /// The CPU engine, single-threaded unless the module was built with
    /// threads.
    #[wasm_bindgen(js_name = newCpu)]
    pub fn new_cpu() -> Engine {
        Self::with_backend(Rc::new(CpuBackend), None)
    }

    /// The WebGPU engine. Fails without WebGPU.
    #[wasm_bindgen(js_name = newGpu)]
    pub async fn new_gpu() -> Result<Engine, JsError> {
        let gpu = Rc::new(WgpuBackend::new_async().await.ok_or_else(|| JsError::new("no WebGPU adapter"))?);
        Ok(Self::with_backend(gpu.clone(), Some(gpu)))
    }

    fn with_backend(backend: Rc<dyn ComputeBackend>, gpu: Option<Rc<WgpuBackend>>) -> Engine {
        let state = State {
            backend,
            gpu,
            canvas: false,
            source: None,
            scaled: Vec::new(),
            keys: 0,
            prepared: Default::default(),
            metering: None,
            autoexposure: None,
            input_colour: None,
            lens_support: Default::default(),
            pipeline: None,
            thumbnail_source: None,
            thumbnail_pipelines: Vec::new(),
            thumbnail_autoexposure: Vec::new(),
            shown: None,
        };
        Engine { state: Rc::new(RefCell::new(state)) }
    }

    /// Present renders asked to on `canvas` (the WebGPU engine only), which
    /// then reads nothing back: an `OffscreenCanvas` from the page's
    /// `transferControlToOffscreen`.
    #[wasm_bindgen(js_name = setCanvas)]
    pub fn set_canvas(&self, canvas: web_sys::OffscreenCanvas) -> Result<(), JsError> {
        let mut state = self.state.borrow_mut();
        let gpu = state.gpu.clone().ok_or_else(|| JsError::new("only the WebGPU engine presents"))?;
        gpu.set_canvas(wgpu::SurfaceTarget::OffscreenCanvas(canvas)).map_err(|e| JsError::new(&e))?;
        state.canvas = true;
        Ok(())
    }

    pub fn backend(&self) -> String {
        self.state.borrow().backend.name().to_owned()
    }

    /// Show the photograph on the canvas where the page puts it, from now
    /// on and at once, from the frame on it: a display pass, without the
    /// film chain. `width` × `height` is the canvas in device pixels, `rect`
    /// the finished photograph's left, top, width and height on it, and
    /// `background` the RGB around it, 0 to 1. `original` draws the
    /// original ([`Engine::original`]) in the developed frame's place, when
    /// there is one. `border` is a [`BorderView`]'s 36 numbers, as
    /// `web/border.js` lays it out, or empty for none. `transform` is the
    /// inverse normalized affine map and output extent from `web/crop.js`
    /// (12 numbers), or empty for identity. Resolves to the milliseconds until the GPU had drawn it, or -1 with no frame to draw
    /// yet.
    pub fn show(
        &self,
        width: u32,
        height: u32,
        rect: Vec<f32>,
        background: Vec<f32>,
        original: bool,
        border: Vec<f32>,
        transform: Vec<f32>,
        vignette: Vec<f32>,
    ) -> js_sys::Promise {
        let gpu = {
            let state = self.state.borrow();
            state.gpu.clone().filter(|_| state.canvas)
        };
        let (Some(gpu), &[x, y, w, h], &[r, g, b]) = (gpu, &rect[..], &background[..]) else {
            return js_sys::Promise::resolve(&JsValue::from(-1.0));
        };
        let started = web_time::Instant::now();
        let border = match border.len() {
            36 => {
                let v = |i: usize| [border[4 * i], border[4 * i + 1], border[4 * i + 2], border[4 * i + 3]];
                BorderView {
                    photo: v(0),
                    canvas: v(1),
                    frame: v(2),
                    line: v(3),
                    fill: v(4),
                    mat: v(5),
                    line_color: v(6),
                    texture: v(7),
                    texture_fit: v(8),
                }
            }
            _ => BorderView::default(),
        };
        // Inverse normalized affine rows, output/source extents, clipping
        // and whether leveling requires filtered sampling (web/crop.js).
        let transform = transform.try_into().unwrap_or([1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0]);
        let vignette = vignette.try_into().unwrap_or([0.0, 50.0, 0.0, 50.0]);
        let view = View { width, height, rect: [x, y, w, h], background: [r, g, b], original, border, transform, vignette };
        let (drawn_tx, drawn_rx) = futures_channel::oneshot::channel();
        let drawing = gpu.show(
            view,
            Box::new(move || {
                let _ = drawn_tx.send(());
            }),
        );
        wasm_bindgen_futures::future_to_promise(async move {
            if !drawing {
                return Ok(JsValue::from(-1.0));
            }
            drawn_rx.await.map_err(|_| JsValue::from("GPU drawing was cancelled"))?;
            Ok(JsValue::from(started.elapsed().as_secs_f64() * 1000.0))
        })
    }

    /// Decode the registered PNG at `path` in the data directory
    /// (`borders/35mm/full/kodak_portra_400.png`) and keep it as the border's
    /// texture on the canvas, for views whose border has one; an empty path
    /// clears it. Resolves to its `[width, height]`, or empty without a canvas.
    #[wasm_bindgen(js_name = borderTexture)]
    pub fn border_texture(&self, path: &str) -> Result<Vec<u32>, JsError> {
        let gpu = {
            let state = self.state.borrow();
            state.gpu.clone().filter(|_| state.canvas)
        };
        let Some(gpu) = gpu else {
            return Ok(Vec::new());
        };
        if path.is_empty() {
            gpu.set_border_texture(None);
            return Ok(Vec::new());
        }
        let image = load_data_image(path).map_err(js_error)?.to_rgba8();
        let (width, height) = image.dimensions();
        if !gpu.set_border_texture(Some((width, height, image.as_raw()))) {
            return Ok(Vec::new());
        }
        Ok(vec![width, height])
    }

    /// Procedurally render a 120 film border mask of `width` × `height` for
    /// `seed`, upload it to the WebGPU canvas when active, and return its RGBA
    /// bytes when `return_bytes` is true (for the 2D canvas fallback).
    #[wasm_bindgen(js_name = filmBorderTexture)]
    pub fn film_border_texture(
        &self,
        width: u32,
        height: u32,
        seed: u32,
        return_bytes: bool,
    ) -> Result<Vec<u8>, JsError> {
        if !(16..=4096).contains(&width) || !(16..=4096).contains(&height) {
            return Err(JsError::new(&format!("invalid film border size: {width}x{height}")));
        }
        let image = spektrafilm_io::film120::Film120Frame::preview(width, height, seed);
        let gpu = {
            let state = self.state.borrow();
            state.gpu.clone().filter(|_| state.canvas)
        };
        if let Some(gpu) = gpu {
            gpu.set_border_texture(Some((width, height, image.as_raw())));
        }
        Ok(if return_bytes { image.into_raw() } else { Vec::new() })
    }

    /// The frame on the canvas and where it's drawn, in the canvas's device
    /// pixels: `[width, height, left, top, drawn width, drawn height]`, or
    /// empty.
    #[wasm_bindgen(js_name = shownRect)]
    pub fn shown_rect(&self) -> Vec<f32> {
        let gpu = self.state.borrow().gpu.clone();
        gpu.and_then(|gpu| gpu.shown()).map_or(Vec::new(), |shown| shown.to_vec())
    }

    /// Limit the WebGPU engine's diffusion FFT grid to `bytes` (0: none),
    /// past which it makes the glow from a smaller copy of the frame
    /// ([`WgpuBackend::set_diffusion_grid_budget`]).
    #[wasm_bindgen(js_name = setDiffusionGridBudget)]
    pub fn set_diffusion_grid_budget(&self, bytes: f64) {
        if let Some(gpu) = &self.state.borrow().gpu {
            gpu.set_diffusion_grid_budget(bytes as u64);
        }
    }

    /// The largest frame the WebGPU engine renders and shows: `[longest
    /// side, pixels]`; empty for the CPU engine.
    pub fn limits(&self) -> Vec<f64> {
        let gpu = self.state.borrow().gpu.clone();
        gpu.map_or(Vec::new(), |gpu| {
            let (side, pixels) = gpu.image_limits();
            vec![side as f64, pixels as f64]
        })
    }

    /// Decode a PNG, JPEG or TIFF (with its embedded profile) or a camera
    /// RAW (with rawler, developed at `white_balance`), keeping it at most
    /// `max_dim` pixels on the longer side and `max_pixels` in all (0: no
    /// limit), resolving to its `[width, height]` as kept and as decoded. A
    /// device short of memory keeps a smaller working copy so; exports load
    /// it again in full. `white_balance` is a `RawWhiteBalance` JSON object
    /// (`io.raw_white_balance`); omitted or empty means As Shot. It applies
    /// to RAWs only, as spektrafilm-io's loaders apply it; an invalid active
    /// Custom value fails a RAW's load. [`Engine::input_colour`] then says
    /// what the photograph was read as. `lens_correction` corrects a RAW's
    /// lens, off when omitted; [`Engine::lens`] then says what can.
    pub fn load(
        &self,
        bytes: &[u8],
        max_dim: u32,
        max_pixels: f64,
        white_balance: Option<String>,
        lens_correction: Option<bool>,
    ) -> Result<Vec<u32>, JsError> {
        let wb = parse_white_balance(white_balance.as_deref())?;
        // The last photograph goes first, so its memory holds the new one's
        // decode: wasm's memory never shrinks, so its peak is what stays.
        // A failed load leaves none.
        self.forget();
        let Photo { image, colour, full, lens, .. } = decode_photo(bytes, max_dim, max_pixels, None, wb, crate::lens_correction(lens_correction))?;
        let size = vec![image.width, image.height, full.0, full.1];
        self.keep(image, colour);
        self.state.borrow_mut().lens_support = lens;
        Ok(size)
    }

    /// What can correct the lens of the photograph [`Engine::load`] decoded:
    /// none, "" for the corrections its camera recorded, or the name of the
    /// lens the database's are for.
    #[wasm_bindgen(getter)]
    pub fn lens(&self) -> Option<String> {
        lens_name(&self.state.borrow().lens_support)
    }

    /// Keep a photograph [`decode`] made elsewhere: its `width` × `height`
    /// RGB pixels and its [`Decoded::colour`]. Its decode's memory then
    /// stays with the module that made it, which can end.
    #[wasm_bindgen(js_name = loadDecoded)]
    pub fn load_decoded(&self, pixels: Vec<f32>, width: u32, height: u32, colour: &str) -> Result<(), JsError> {
        self.forget();
        if pixels.len() != width as usize * height as usize * 3 {
            return Err(JsError::new("decoded pixels don't match their size"));
        }
        let colour = serde_json::from_str(colour).map_err(|e| js_error(e.into()))?;
        self.keep(ImageBuf::from_data(width, height, pixels), colour);
        Ok(())
    }

    /// What the loaded photograph was read as (spektrafilm-io's
    /// `InputColour`, as JSON: `source` is `"raw"` for a camera RAW), or
    /// none without one.
    #[wasm_bindgen(js_name = inputColour)]
    pub fn input_colour(&self) -> Option<String> {
        let state = self.state.borrow();
        state.input_colour.as_ref().and_then(|c| serde_json::to_string(c).ok())
    }

    fn keep(&self, image: ImageBuf, colour: spektrafilm_io::InputColour) {
        let mut state = self.state.borrow_mut();
        state.prepared.iter().for_each(|frame| frame.clear());
        state.source = Some(state.keyed(image));
        state.input_colour = Some(colour);
    }

    /// Release GPU render buffers before a short-lived worker decodes the
    /// next RAW. Keep the loaded source and display for failed-load recovery.
    #[wasm_bindgen(js_name = releaseRenderBuffers)]
    pub fn release_render_buffers(&self) {
        if let Some(gpu) = &self.state.borrow().gpu {
            gpu.release_render_buffers();
        }
    }

    /// The last metered auto-exposure EV for these film/metering settings, if
    /// already computed by the editing engine, so a full-resolution export
    /// worker can reuse it without re-metering.
    #[wasm_bindgen(js_name = autoexposureEv)]
    pub fn autoexposure_ev(&self, film: &str, params_json: &str) -> Result<Option<f64>, JsError> {
        let mut params = parse_params(params_json).map_err(js_error)?;
        let state = self.state.borrow();
        if let Some(colour) = &state.input_colour {
            params.io.apply_input_colour(colour);
        }
        if !params.camera.auto_exposure {
            return Ok(Some(0.0));
        }
        let metered = metered_key(film, &params);
        if let Some((key, ev)) = &state.autoexposure {
            if *key == metered {
                return Ok(Some(*ev));
            }
        }
        Ok(None)
    }

    /// Drop the loaded photograph and everything made from it. Before a
    /// [`Engine::load`], whose bytes the call copies into the module's memory
    /// first: then they and the decode have the photograph's room too.
    pub fn forget(&self) {
        let mut state = self.state.borrow_mut();
        if let Some(gpu) = &state.gpu {
            gpu.forget_photograph();
        }
        state.source = None;
        state.scaled.clear();
        state.prepared.iter().for_each(|frame| frame.clear());
        state.metering = None;
        state.autoexposure = None;
        state.shown = None;
        state.input_colour = None;
        state.lens_support = Default::default();
        state.thumbnail_source = None;
        state.thumbnail_autoexposure.clear();
    }

    /// The loaded photograph before any film, as the native helper's
    /// `original` shows it (the decoded source: rawler's develop for a RAW),
    /// at most `max_dim` pixels on the longer side, resampled as a settled
    /// frame of that size is. `params_json` says how to show it (the input
    /// interpretation, the output colour space). `present` keeps it on the
    /// canvas, if there is one, for views with `original` to draw
    /// ([`Engine::show`]); otherwise the [`Rendered`] carries its bytes.
    pub fn original(&self, params_json: &str, max_dim: u32, present: bool) -> Result<Rendered, JsError> {
        let started = web_time::Instant::now();
        let mut params = parse_params(params_json).map_err(js_error)?;
        let mut stages = Stages::new(started);
        let mut state = self.state.borrow_mut();
        let (source, key) = state.source_at(max_dim, false).ok_or_else(|| JsError::new("no image loaded"))?;
        stages.mark("resample");
        let colour = state.input_colour.clone().ok_or_else(|| JsError::new("no image loaded"))?;
        params.io.apply_input_colour(&colour);
        let (encoding, converted) = preview::original_encoding(&params, &colour, &source);
        let gpu = state.gpu.clone().filter(|_| present && state.canvas);
        // An sRGB original is the input the film chain has on the GPU, made
        // into bytes there as a presented frame's scan is; others are made
        // here.
        if let Some(gpu) = &gpu
            && converted.is_none()
            && encoding.space.name == "sRGB"
            && gpu.set_original_from_input(key, &source, encoding.encoded)
        {
            stages.mark("gpu");
            let (width, height) = (source.width, source.height);
            return Ok(Rendered::original(width, height, Vec::new(), true, &state, started, stages));
        }
        let (width, height, mut rgba) = preview::display_rgba(converted.as_ref().unwrap_or(&source), usize::MAX, encoding);
        let (width, height) = (width as u32, height as u32);
        stages.mark("display");
        let presented = gpu.is_some_and(|gpu| gpu.set_original(width, height, &rgba));
        if presented {
            rgba = Vec::new();
            stages.mark("upload");
        }
        Ok(Rendered::original(width, height, rgba, presented, &state, started, stages))
    }

    /// Develop the loaded photograph on `film`, printed on `paper` (ignored
    /// when the params scan the film), resolving to a [`Rendered`] at most
    /// `max_dim` pixels on the longer side. `params_json` is a RuntimeParams
    /// object; empty means the defaults. An `interactive` frame, drawn while
    /// a slider moves, reduces the source with a cheaper filter, as the
    /// desktop apps do. `present` draws it on the canvas, if there is one.
    /// `export_side` is the longer side an export of this edit would have:
    /// lengths set in the export's pixels (the grain's, the glare's and the
    /// scanner's blurs) shrink with a smaller frame. Omitted, they don't.
    pub fn render(
        &self,
        film: String,
        paper: String,
        params_json: String,
        max_dim: u32,
        interactive: bool,
        present: bool,
        export_side: Option<u32>,
    ) -> js_sys::Promise {
        let state = self.state.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            render(&state, &film, &paper, &params_json, max_dim, interactive, present, false, export_side)
                .await
                .map(JsValue::from)
                .map_err(JsValue::from)
        })
    }

    /// Diagnostic counterpart of `render`: returns the unclipped scan before
    /// display quantisation, for the native golden harness's numeric gates.
    /// Uses the same pipeline and resident GPU chain, not a CPU substitute.
    #[wasm_bindgen(js_name = renderRaw)]
    pub fn render_raw(&self, film: String, paper: String, params_json: String, max_dim: u32) -> js_sys::Promise {
        let state = self.state.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            render(&state, &film, &paper, &params_json, max_dim, false, false, true, None)
                .await
                .map(JsValue::from)
                .map_err(JsValue::from)
        })
    }
    /// Prep › Match camera/original brightness: the `prep.exposure_ev` that
    /// makes the loaded photograph on `film` and `paper` with `params_json` as
    /// bright as `reference` (`width` × `height` linear sRGB, from
    /// [`camera_reference`] for a RAW or [`file_reference`] for a JPEG, PNG or
    /// TIFF), as the helper's `place_exposure` solves it, on a ≤ 256 px proxy:
    /// its trials on the GPU, awaiting each readback, or the CPU engine's.
    /// Resolves to JSON: the engine's `PlacementAnalysis` and `elapsed_ms`.
    /// Fails with the engine's reason ([`brightness_failure`] words it).
    #[wasm_bindgen(js_name = placeExposure)]
    pub fn place_exposure(&self, film: String, paper: String, params_json: String, reference: Vec<f32>, width: u32, height: u32) -> js_sys::Promise {
        let state = self.state.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            place_exposure(&state, &film, &paper, &params_json, reference, width, height)
                .await
                .map(JsValue::from)
                .map_err(JsValue::from)
        })
    }
}

/// [`Engine::place_exposure`].
async fn place_exposure(state: &RefCell<State>, film: &str, paper: &str, params_json: &str, reference: Vec<f32>, width: u32, height: u32) -> Result<String, JsError> {
    let started = web_time::Instant::now();
    let mut params = parse_params(params_json).map_err(js_error)?;
    params.prep.validate().map_err(|e| JsError::new(&e))?;
    params.vignette = Default::default();
    if width < 2 || height < 2 || reference.len() != width as usize * height as usize * 3 {
        return Err(JsError::new("The camera-preview reference doesn't match its size"));
    }
    let reference = ImageBuf::from_data(width, height, reference);
    let (pipeline, source, backend) = {
        let mut state = state.borrow_mut();
        let source = state.source.clone().ok_or_else(|| JsError::new("no image loaded"))?.0;
        if let Some(colour) = &state.input_colour {
            params.io.apply_input_colour(colour);
        }
        spektrafilm_core::image_size::clear(&mut params);
        let key = preview::preview_pipeline_cache_key(film, paper, &params);
        // The render's calibrated pipeline when it's this one, else one
        // of its own, as the helper does; the render's stays.
        let pipeline = match &state.pipeline {
            Some((cached, pipeline)) if *cached == key => pipeline.clone().with_params(params.clone()),
            _ => {
                data_fs::take_missing();
                let built = calibrate(film, paper, &params);
                if !missing().is_empty() {
                    return Err(JsError::new("Render the photograph with these stocks before matching"));
                }
                built.map_err(|e| JsError::new(&e))?
            }
        };
        let metering = state
            .metering
            .get_or_insert_with(|| spektrafilm_core::stages::filming::metering_preview(&source))
            .clone();
        (pipeline.with_metering_preview(metering), source, state.backend.clone())
    };
    let mut renderer = Trials(backend);
    let placement = spektrafilm_core::exposure_placement::place_exposure_with(&pipeline, &source, &reference, &mut renderer)
        .await
        .map_err(|e| JsError::new(&e))?;
    let mut result = serde_json::to_value(placement).map_err(|e| js_error(e.into()))?;
    result["elapsed_ms"] = serde_json::json!(started.elapsed().as_secs_f64() * 1000.0);
    Ok(result.to_string())
}

/// The placement's trial renders: on the GPU's resident chain, as the
/// helper's GPU backend renders them, awaiting each readback; on the CPU
/// for the CPU engine or what the chain doesn't cover.
struct Trials(Rc<dyn ComputeBackend>);
impl spektrafilm_core::exposure_placement::Renderer for Trials {
    fn render<'a>(&'a mut self, pipeline: &'a Pipeline, image: ImageBuf) -> spektrafilm_core::exposure_placement::Rendering<'a, ImageBuf> {
        Box::pin(async move {
            let backend = self.0.as_ref();
            if backend.is_gpu() {
                let (mapped_tx, mapped_rx) = futures_channel::oneshot::channel();
                let on_mapped = Box::new(move || {
                    let _ = mapped_tx.send(());
                });
                if let Some(pending) = pipeline.submit_resident(&image, None, backend, ChainOutput::Scan, on_mapped) {
                    mapped_rx.await.map_err(|_| "GPU readback was cancelled".to_string())?;
                    if let ChainResult::Scan(output) = pipeline.finish_submitted(pending, backend) {
                        return Ok(output);
                    }
                    return Err("The GPU gave no scan".into());
                }
            }
            Ok(pipeline.process(image, &CpuBackend))
        })
    }
}

/// Everything an auto-exposure metering reads but the photograph: the film
/// side of the calibration and the settings metering uses. Not the paper:
/// the film's raw exposure never sees it (the EV of four films came out
/// bit-identical on nine papers), so a paper change doesn't meter again.
fn metered_key(film: &str, params: &RuntimeParams) -> String {
    let io = &params.io;
    let calibration = preview::preview_pipeline_cache_key(film, "", params);
    serde_json::json!([calibration, params.camera.auto_exposure_method, io.input_color_space, io.input_cctf_decoding, params.settings])
        .to_string()
}

/// The calibrated spectral pipeline for these stocks, from the registered
/// data; read [`missing`] after it.
fn calibrate(film: &str, paper: &str, params: &RuntimeParams) -> Result<Pipeline, String> {
    let data = Path::new(DATA_DIR);
    let film_profile = profile::load_profile_by_name(data, film).map_err(|e| e.to_string())?;
    let print = if params.io.scan_film { film } else { paper };
    let print_profile = profile::load_profile_by_name(data, print).map_err(|e| e.to_string())?;
    Pipeline::new_with_spectral(film_profile, print_profile, params.clone(), data)
}

#[wasm_bindgen]
impl Engine {
    /// A film or paper preview (web/stocks.js): the loaded photograph with
    /// these stocks and params, the whole frame within `long_side` pixels
    /// (16–1280; the page crops it), as display bytes, as the helper's
    /// `thumbnail` makes one. It never presents, and leaves the render's
    /// pipeline, uploads and prepared frames as they are. It keeps the
    /// source reduced to the last size, and up to `pipelines` calibrated
    /// pipelines (at least one).
    pub fn thumbnail(&self, film: String, paper: String, params_json: String, long_side: u32, pipelines: u32) -> js_sys::Promise {
        let state = self.state.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            thumbnail(&state, &film, &paper, &params_json, long_side, pipelines.max(1) as usize)
                .await
                .map(JsValue::from)
                .map_err(JsValue::from)
        })
    }

    /// Frees what the previews keep (they were turned off).
    #[wasm_bindgen(js_name = releaseThumbnails)]
    pub fn release_thumbnails(&self) {
        let mut state = self.state.borrow_mut();
        state.thumbnail_source = None;
        state.thumbnail_pipelines = Vec::new();
        state.thumbnail_autoexposure = Vec::new();
    }
}

/// [`Engine::thumbnail`].
async fn thumbnail(state: &RefCell<State>, film: &str, paper: &str, params_json: &str, long_side: u32, pipelines: usize) -> Result<Rendered, JsError> {
    let started = web_time::Instant::now();
    let mut stages = Stages::new(started);
    if !(16..=1280).contains(&long_side) {
        return Err(JsError::new("Invalid thumbnail size"));
    }
    let mut params = parse_params(params_json).map_err(js_error)?;
    params.prep.validate().map_err(|e| JsError::new(&e))?;
    params.vignette = Default::default();
    // Not the helper's `serial_grain = false`: the CPU grain then spawns
    // threads, which this target can't.
    spektrafilm_core::image_size::clear(&mut params);
    let (pipeline, source, backend) = {
        let mut state = state.borrow_mut();
        let size = state.size_at(long_side).ok_or_else(|| JsError::new("no image loaded"))?;
        let source = match state.thumbnail_source.clone() {
            Some(image) if (image.width, image.height) == size => image,
            _ => {
                state.thumbnail_source = None;
                let full = &state.source.as_ref().unwrap().0;
                let image = Rc::new(if size == (full.width, full.height) {
                    (**full).clone()
                } else {
                    preview::downsample_area(full, size)
                });
                state.thumbnail_source = Some(image.clone());
                stages.mark("resample");
                image
            }
        };
        if let Some(colour) = &state.input_colour {
            params.io.apply_input_colour(colour);
        }
        let key = preview::preview_pipeline_cache_key(film, paper, &params);
        let calibrated = match state.thumbnail_pipelines.iter().position(|(k, _)| *k == key) {
            Some(index) => state.thumbnail_pipelines.remove(index).1,
            None => match &state.pipeline {
                Some((cached, pipeline)) if *cached == key => pipeline.clone(),
                _ => {
                    data_fs::take_missing();
                    let built = calibrate(film, paper, &params);
                    let missing = missing();
                    if !missing.is_empty() {
                        return Ok(Rendered::missing(missing));
                    }
                    let built = built.map_err(|e| JsError::new(&e))?;
                    stages.mark("pipeline");
                    built
                }
            },
        };
        let mut pipeline = calibrated.clone().with_params(params.clone());
        while state.thumbnail_pipelines.len() >= pipelines {
            state.thumbnail_pipelines.remove(0);
        }
        if params.camera.auto_exposure {
            let full = state.source.as_ref().unwrap().0.clone();
            let metering = state.metering.get_or_insert_with(|| spektrafilm_core::stages::filming::metering_preview(&full)).clone();
            pipeline = pipeline.with_metering_preview(metering.clone());
            // The render's EV when it metered these stocks, else this
            // stock's last.
            let metered = metered_key(film, &params);
            let ev = match state.autoexposure.as_ref().filter(|(k, _)| *k == metered) {
                Some((_, ev)) => *ev,
                None => match state.thumbnail_autoexposure.iter().position(|(k, _)| *k == metered) {
                    Some(index) => state.thumbnail_autoexposure.remove(index).1,
                    None => {
                        let ev = pipeline.frame_autoexposure_ev(&metering);
                        stages.mark("meter");
                        ev
                    }
                },
            };
            while state.thumbnail_autoexposure.len() >= pipelines {
                state.thumbnail_autoexposure.remove(0);
            }
            state.thumbnail_autoexposure.push((metered, ev));
            pipeline = pipeline.with_autoexposure_ev(ev);
        }
        state.thumbnail_pipelines.push((key, calibrated));
        (pipeline, source, state.backend.clone())
    };
    stages.mark("prepare");
    let (mapped_tx, mapped_rx) = futures_channel::oneshot::channel();
    let on_mapped = Box::new(move || {
        let _ = mapped_tx.send(());
    });
    let encoded = params.io.output_cctf_encoding;
    let output = if pipeline.display_on_gpu(backend.as_ref()) {
        ChainOutput::Rgba8 { encoded, post: pipeline.display_post().map(std::sync::Arc::new) }
    } else {
        ChainOutput::Scan
    };
    let submitted = if backend.is_gpu() {
        pipeline.submit_resident(&source, None, backend.as_ref(), output, on_mapped)
    } else {
        None
    };
    let (result, used_backend) = match submitted {
        Some(pending) => {
            mapped_rx.await.map_err(|_| JsError::new("GPU readback was cancelled"))?;
            stages.mark("gpu");
            (pipeline.finish_submitted(pending, backend.as_ref()), backend.name().to_owned())
        }
        None => {
            let (output, used) = pipeline
                .try_process_with_backend((*source).clone(), &CpuBackend)
                .map_err(|e| JsError::new(&e.to_string()))?;
            stages.mark("cpu");
            (ChainResult::Scan(output), used.to_owned())
        }
    };
    let missing = missing();
    if !missing.is_empty() {
        return Ok(Rendered::missing(missing));
    }
    let (width, height, rgba) = match result {
        ChainResult::Scan(output) => {
            let encoding = Encoding::new(&params.io.output_color_space, encoded);
            let (width, height, rgba) = preview::display_rgba(&output, usize::MAX, encoding);
            (width as u32, height as u32, rgba)
        }
        ChainResult::Rgba8 { width, height, rgba } => (width, height, rgba),
        ChainResult::Presented { .. } | ChainResult::GrainUsmSums(_) => {
            return Err(JsError::new("Unexpected GPU result for preview"));
        }
    };
    stages.mark("display");
    Ok(Rendered {
        width,
        height,
        rgba,
        scan: Vec::new(),
        presented: false,
        missing,
        backend: used_backend,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        stages: stages.text,
    })
}

/// A camera-brightness reference: linear sRGB pixels, at most 512 px.
#[wasm_bindgen]
pub struct Reference {
    pixels: Vec<f32>,
    pub width: u32,
    pub height: u32,
}

#[wasm_bindgen]
impl Reference {
    /// The pixels, once (they move out).
    #[wasm_bindgen(js_name = takePixels)]
    pub fn take_pixels(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.pixels)
    }
}

/// The reference for Match camera brightness from a RAW's `bytes`: its
/// embedded camera preview (`spektrafilm_io::brightness`), for a
/// photograph of `width` × `height` as decoded and oriented. Fails with the
/// note to show; one starting `UNUSABLE: ` holds for the photograph.
#[wasm_bindgen(js_name = cameraReference)]
pub fn camera_reference(bytes: &[u8], width: u32, height: u32) -> Result<Reference, JsError> {
    use spektrafilm_io::brightness;
    match brightness::camera_preview(bytes, (width, height)).and_then(brightness::linear) {
        Ok(image) => Ok(Reference { pixels: image.data, width: image.width, height: image.height }),
        Err(e) => {
            let (note, photograph) = brightness::failure(&e);
            Err(JsError::new(&if photograph { format!("UNUSABLE: {note}") } else { note }))
        }
    }
}

/// The reference for Match original brightness from a JPEG, PNG or TIFF's
/// `bytes`: its own pixels as an opaque, small linear-sRGB reference,
/// matching `spektrafilm_io::brightness::file_reference` + `linear`. Fails
/// with the note to show; one starting `UNUSABLE: ` holds for the photograph.
#[wasm_bindgen(js_name = fileReference)]
pub fn file_reference(bytes: &[u8], width: u32, height: u32) -> Result<Reference, JsError> {
    use spektrafilm_io::brightness;
    match file_reference_rgb(bytes, (width, height)).and_then(brightness::linear) {
        Ok(image) => Ok(Reference { pixels: image.data, width: image.width, height: image.height }),
        Err(e) => {
            let (note, photograph) = brightness::failure(&e);
            Err(JsError::new(&if photograph { format!("UNUSABLE: {note}") } else { note }))
        }
    }
}

/// Convert pre-decoded HEIF RGB bytes (8-bit or little-endian u16 scaled from
/// `bit_depth`) plus ICC and `nclx` metadata through `spektrafilm_io::colour`.
pub(crate) fn convert_predecoded(
    pixels: &[u8],
    bit_depth: u8,
    width: u32,
    height: u32,
    icc: Option<Vec<u8>>,
    nclx: Option<Vec<u8>>,
) -> anyhow::Result<(spektrafilm_math::image::ImageBuf, spektrafilm_io::InputColour)> {
    use image::{DynamicImage, ImageBuffer, Rgb};
    let nclx_arr: Option<[u8; 4]> = nclx.and_then(|v| v.as_slice().try_into().ok());
    let info = spektrafilm_io::colour::FileColour {
        icc,
        heif_nclx: nclx_arr,
        ..Default::default()
    };
    let img = if bit_depth > 8 {
        let raw_u16: Vec<u16> = pixels
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let scaled = spektrafilm_io::heic::scale_bits_to_u16(&raw_u16, bit_depth);
        let buf = ImageBuffer::<Rgb<u16>, _>::from_raw(width, height, scaled)
            .ok_or_else(|| anyhow::anyhow!("invalid pre-decoded RGB16 dimensions"))?;
        DynamicImage::ImageRgb16(buf)
    } else {
        let buf = ImageBuffer::<Rgb<u8>, _>::from_raw(width, height, pixels.to_vec())
            .ok_or_else(|| anyhow::anyhow!("invalid pre-decoded RGB8 dimensions"))?;
        DynamicImage::ImageRgb8(buf)
    };
    spektrafilm_io::colour::convert(img, &info, &Default::default(), false)
}

/// The reference for Match original brightness from pre-decoded HEIF pixels.
#[wasm_bindgen(js_name = fileReferencePredecoded)]
pub fn file_reference_predecoded(
    pixels: &[u8],
    bit_depth: u8,
    width: u32,
    height: u32,
    icc: Option<Vec<u8>>,
    nclx: Option<Vec<u8>>,
    expected_width: u32,
    expected_height: u32,
) -> Result<Reference, JsError> {
    use spektrafilm_io::brightness::{self, LONG_SIDE, same_shape};
    use spektrafilm_math::precision::{srgb_encode, to_f64};
    if width < 2 || height < 2 || expected_width == 0 || expected_height == 0 {
        return Err(JsError::new("UNUSABLE: The photograph couldn’t be read for matching."));
    }
    if !same_shape(width as f64 / height as f64, expected_width as f64 / expected_height as f64) {
        return Err(JsError::new("UNUSABLE: The photograph’s orientation couldn’t be matched."));
    }
    let (mut linear, _) = convert_predecoded(pixels, bit_depth, width, height, icc, nclx)
        .map_err(|_| JsError::new("UNUSABLE: The photograph couldn’t be read for matching."))?;
    if linear.width.max(linear.height) > LONG_SIDE {
        let scale = LONG_SIDE as f64 / linear.width.max(linear.height) as f64;
        let tw = ((linear.width as f64 * scale).round() as u32).max(1);
        let th = ((linear.height as f64 * scale).round() as u32).max(1);
        linear = spektrafilm_io::bounded::downsample_reference(&linear, (tw, th));
    }
    let srgb_bytes: Vec<u8> = linear
        .data
        .iter()
        .map(|&v| (to_f64(srgb_encode(v)).clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect();
    let rgb = image::RgbImage::from_raw(linear.width, linear.height, srgb_bytes)
        .ok_or_else(|| JsError::new("invalid brightness reference dimensions"))?;
    let lin_ref = brightness::linear(rgb).map_err(js_error)?;
    Ok(Reference { pixels: lin_ref.data, width: lin_ref.width, height: lin_ref.height })
}

/// A JPEG, PNG or TIFF's own pixels from memory as an opaque, small
/// encoded-sRGB reference, matching `spektrafilm_io::brightness::file_reference`.
/// Rejects unsupported formats, alpha, floating-point samples and mismatched
/// orientation before decoding the full image buffer where possible.
fn file_reference_rgb(bytes: &[u8], expected: (u32, u32)) -> anyhow::Result<image::RgbImage> {
    use image::{ColorType, ImageDecoder, ImageFormat};
    use spektrafilm_io::brightness::{LONG_SIDE, Unusable, same_shape, unusable};
    const UNREADABLE: &str = "The photograph couldn’t be read for matching.";
    if spektrafilm_io::raw::is_dng(bytes) {
        return unusable(UNREADABLE);
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| Unusable(UNREADABLE.into()))?;
    reader.no_limits();
    let format = reader.format().ok_or_else(|| Unusable(UNREADABLE.into()))?;
    if !matches!(format, ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Tiff) {
        return unusable(UNREADABLE);
    }
    let mut decoder = reader.into_decoder().map_err(|_| Unusable(UNREADABLE.into()))?;
    let color = decoder.color_type();
    if color.has_alpha() {
        return unusable("Transparent images can’t be matched.");
    }
    if matches!(color, ColorType::Rgb32F | ColorType::Rgba32F) {
        return unusable("Floating-point images can’t be matched.");
    }
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let (raw_w, raw_h) = decoder.dimensions();
    let (width, height) = if (5..=8).contains(&orientation.to_exif()) { (raw_h, raw_w) } else { (raw_w, raw_h) };
    if width < 2 || height < 2 || expected.0 == 0 || expected.1 == 0 {
        return unusable(UNREADABLE);
    }
    if !same_shape(width as f64 / height as f64, expected.0 as f64 / expected.1 as f64) {
        return unusable("The photograph’s orientation couldn’t be matched.");
    }
    let mut info = file_colour(bytes, &mut decoder, format);
    let mut decoded = image::DynamicImage::from_decoder(decoder).map_err(|_| Unusable(UNREADABLE.into()))?;
    decoded.apply_orientation(orientation);
    info.float = matches!(decoded, image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_));
    info.gray = !decoded.color().has_color();
    if decoded.color().has_alpha() {
        return unusable("Transparent images can’t be matched.");
    }
    if info.float {
        return unusable("Floating-point images can’t be matched.");
    }
    let (width, height) = (decoded.width(), decoded.height());
    if width < 2 || height < 2 {
        return unusable(UNREADABLE);
    }
    if !same_shape(width as f64 / height as f64, expected.0 as f64 / expected.1 as f64) {
        return unusable("The photograph’s orientation couldn’t be matched.");
    }
    // Keep profile conversion bounded to the small reference, retaining the
    // original sample depth. Like camera-preview reduction this resamples
    // stored display values, before converting their colour encoding.
    if width.max(height) > LONG_SIDE {
        decoded = decoded.resize(LONG_SIDE, LONG_SIDE, image::imageops::FilterType::Triangle);
    }
    let (linear, _) = spektrafilm_io::colour::convert(decoded, &info, &Default::default(), format == ImageFormat::Png)
        .map_err(|_| Unusable(UNREADABLE.into()))?;
    use spektrafilm_math::precision::{srgb_encode, to_f64};
    let pixels = linear.data.iter().map(|&value| {
        (to_f64(srgb_encode(value)).clamp(0.0, 1.0) * 255.0).round() as u8
    }).collect();
    image::RgbImage::from_raw(linear.width, linear.height, pixels)
        .ok_or_else(|| anyhow::anyhow!("The brightness reference has invalid dimensions"))
}

/// The note for a failed [`Engine::place_exposure`] reason, and whether it
/// holds for the photograph (`"photograph"`) or until the next edit
/// (`"edit"`).
#[wasm_bindgen(js_name = brightnessFailure)]
pub fn brightness_failure(reason: &str) -> Vec<String> {
    let (note, photograph) = spektrafilm_io::brightness::failure_reason(reason);
    vec![note, if photograph { "photograph" } else { "edit" }.into()]
}


/// The size an image of `width` × `height` is kept at, within `max_dim` on
/// its longer side and `max_pixels` in all (0: no limit): the longer side the
/// page's `renderSide` caps a render at, so the largest render is this copy.
fn kept_size(width: u32, height: u32, max_dim: u32, max_pixels: f64) -> (u32, u32) {
    let (long, short) = (width.max(height) as f64, width.min(height) as f64);
    let mut side = if max_dim == 0 { long } else { long.min(max_dim as f64) };
    if max_pixels > 0.0 && side * side * short / long > max_pixels {
        side = (max_pixels * long / short).sqrt().floor();
    }
    let scale = (side / long).min(1.0);
    (
        ((width as f64 * scale).round() as u32).clamp(1, width),
        ((height as f64 * scale).round() as u32).clamp(1, height),
    )
}

/// A photograph decoded and kept as [`Engine::load`] keeps it, for a
/// short-lived module to make: wasm's memory never shrinks, so the decode's
/// peak then leaves with it instead of staying in the engine's.
#[wasm_bindgen]
pub struct Decoded {
    pixels: Vec<f32>,
    pub width: u32,
    pub height: u32,
    /// The size as decoded, upright.
    #[wasm_bindgen(js_name = fullWidth)]
    pub full_width: u32,
    #[wasm_bindgen(js_name = fullHeight)]
    pub full_height: u32,
    colour: String,
    lens: Option<String>,
    /// Benchmark routing evidence, not inferred from the query flag.
    pub bounded: bool,
}

#[wasm_bindgen]
impl Decoded {
    /// The RGB pixels, row-major; the first call takes them.
    #[wasm_bindgen(js_name = takePixels)]
    pub fn take_pixels(&mut self) -> Vec<f32> {
        std::mem::take(&mut self.pixels)
    }

    /// What the loader read it as, for [`Engine::load_decoded`].
    #[wasm_bindgen(getter)]
    pub fn colour(&self) -> String {
        self.colour.clone()
    }

    /// As [`Engine::lens`].
    #[wasm_bindgen(getter)]
    pub fn lens(&self) -> Option<String> {
        self.lens.clone()
    }

    fn new(photo: Photo) -> Result<Self, JsError> {
        let Photo { image, colour, full: (full_width, full_height), lens, bounded } = photo;
        let colour = serde_json::to_string(&colour).map_err(|e| js_error(e.into()))?;
        Ok(Self { width: image.width, height: image.height, pixels: image.data, full_width, full_height, colour, lens: lens_name(&lens), bounded })
    }
}

/// The browser app's lens corrections: all there are, or none. `database`
/// stays on, so that a photograph has the same ones to offer either way.
pub(crate) fn lens_correction(on: Option<bool>) -> spektrafilm_io::LensCorrection {
    spektrafilm_io::LensCorrection { enabled: on == Some(true), ..spektrafilm_io::LensCorrection::ON }
}

fn lens_name(lens: &spektrafilm_io::lens::Support) -> Option<String> {
    use spektrafilm_io::lens::Support;
    match lens {
        Support::None => None,
        Support::Recorded(_) => Some(String::new()),
        Support::Database(name, _) => Some(name.to_string()),
    }
}

/// Decode a photograph as [`Engine::load`] does, without an engine,
/// developing a RAW at `white_balance` and `lens_correction` as `load` does.
#[wasm_bindgen(js_name = decode)]
pub fn decode_kept(
    bytes: &[u8],
    max_dim: u32,
    max_pixels: f64,
    white_balance: Option<String>,
    lens: Option<bool>,
) -> Result<Decoded, JsError> {
    let wb = parse_white_balance(white_balance.as_deref())?;
    Decoded::new(decode_photo(bytes, max_dim, max_pixels, None, wb, lens_correction(lens))?)
}

/// Benchmark-only opt-in. Default `decode`/Engine::load remain legacy.
/// `force` also selects small Bayer files; neither mode affects rasters or
/// uncapped desktop loads. Unsupported selected RAWs fail before full RGB.
#[wasm_bindgen(js_name = decodeBounded)]
pub fn decode_bounded(
    bytes: &[u8],
    max_dim: u32,
    max_pixels: f64,
    force: bool,
    white_balance: Option<String>,
    lens: Option<bool>,
) -> Result<Decoded, JsError> {
    let wb = parse_white_balance(white_balance.as_deref())?;
    let mode = (max_pixels > 0.0).then_some(if force {
        spektrafilm_io::bounded::Mode::ForceBayer
    } else {
        spektrafilm_io::bounded::Mode::LargeBayer
    });
    Decoded::new(decode_photo(bytes, max_dim, max_pixels, mode, wb, lens_correction(lens))?)
}

/// Mobile working-copy decode: uses bounded banded Bayer development for >40 MP
/// 2×2 RGB Bayer RAWs (cutting 60 MP Leica Q3 open peak from ~1.3 GiB to
/// ~406 MiB with bit-identical pixels) and the standard path for all other
/// RAWs (including bilinear X-Trans above 30 MP) and rasters.
#[wasm_bindgen(js_name = decodeAuto)]
pub fn decode_auto(
    bytes: &[u8],
    max_dim: u32,
    max_pixels: f64,
    white_balance: Option<String>,
    lens: Option<bool>,
) -> Result<Decoded, JsError> {
    let wb = parse_white_balance(white_balance.as_deref())?;
    let mode = (max_pixels > 0.0).then_some(spektrafilm_io::bounded::Mode::AutoBayer);
    Decoded::new(decode_photo(bytes, max_dim, max_pixels, mode, wb, lens_correction(lens))?)
}

/// Colour-convert pre-decoded HEIF RGB pixels (8-bit or little-endian u16 in
/// `0..=((1 << bit_depth) - 1)`) with ICC and `nclx` (including 10-bit HDR PQ/HLG)
/// into the engine's linear sRGB working space, bounded to `max_dim`/`max_pixels`.
#[allow(clippy::too_many_arguments)]
#[wasm_bindgen(js_name = decodePredecoded)]
pub fn decode_predecoded(
    pixels: &[u8],
    bit_depth: u8,
    width: u32,
    height: u32,
    icc: Option<Vec<u8>>,
    nclx: Option<Vec<u8>>,
    max_dim: u32,
    max_pixels: f64,
) -> Result<Decoded, JsError> {
    let (mut image, colour) = convert_predecoded(pixels, bit_depth, width, height, icc, nclx)
        .map_err(js_error)?;
    let (full_width, full_height) = (image.width, image.height);
    let target = spektrafilm_io::bounded::kept_size(full_width, full_height, max_dim, max_pixels);
    if target != (full_width, full_height) {
        image = spektrafilm_io::bounded::downsample_reference(&image, target);
    }
    let full = (full_width, full_height);
    Decoded::new(Photo { image, colour, full, lens: Default::default(), bounded: false })
}

/// A decoded photograph: the kept image, how to read it, its size as
/// decoded, upright, and what can correct its lens.
struct Photo {
    image: ImageBuf,
    colour: spektrafilm_io::InputColour,
    full: (u32, u32),
    lens: spektrafilm_io::lens::Support,
    bounded: bool,
}

/// The X-Trans sensors, in pixels, past which a reduced copy (`max_pixels`
/// above 0: phones and tablets) demosaics with rawler's bilinear X-Trans
/// demosaic instead of Markesteijn 1-pass. Markesteijn holds two more
/// sensor-sized buffers (a cropped copy of the mosaic and its green bounds,
/// 12 bytes a pixel), which an iPhone 13 Pro Max (iOS 26, Safari, threaded)
/// did not survive at 40 MP: an X-T5 RAF peaked at about 1321 MiB in the
/// decoder worker and got the tab killed 4 times out of 4, where bilinear
/// peaks at 849 MiB and opens it every time. 26 MP (X-T3, 844 MiB) and 16 MP
/// (X-T1, 536 MiB) open fine with Markesteijn. No X-Trans sensor lies
/// between 26 MP and 40 MP, so 30 MP parts them with a margin both ways.
/// Those files are reduced to about 4.4 MP afterwards, 3× smaller each way
/// at 40 MP, which shrinks bilinear's 1 to 1.5 px blur to under half a kept
/// pixel; and the phone previews and exports that same copy, so preview
/// still equals export. Uncapped decodes (the desktop) always use
/// Markesteijn.
const REDUCED_XTRANS_BILINEAR_ABOVE: usize = 30_000_000;

fn decode_photo(
    bytes: &[u8],
    max_dim: u32,
    max_pixels: f64,
    mode: Option<spektrafilm_io::bounded::Mode>,
    wb: spektrafilm_io::RawWhiteBalance,
    correction: spektrafilm_io::LensCorrection,
) -> Result<Photo, JsError> {
    // A RAW turns upright after it shrinks: a smaller copy to turn.
    let mut orientation = 1;
    let mut lens = Default::default();
    let (image, colour) = match decode(bytes) {
        Ok((image, info, format)) => {
            let interpretation = spektrafilm_io::InputInterpretation::default();
            let png = format == image::ImageFormat::Png;
            spektrafilm_io::colour::convert(image, &info, &interpretation, png).map_err(js_error)?
        }
        Err(not_an_image) => {
            // An invalid active Custom WB is the reason, not a damaged image.
            wb.validate().map_err(js_error)?;
            if let Some(mode) = mode {
                let kept = spektrafilm_io::bounded::load_raw_bytes_kept(bytes, wb, correction, max_dim, max_pixels, mode).map_err(js_error)?;
                let (width, height) = kept.full_size;
                let full = if (5..=8).contains(&kept.orientation) { (height, width) } else { (width, height) };
                return Ok(Photo {
                    image: kept.image.oriented(kept.orientation),
                    colour: spektrafilm_io::InputColour::raw("rawler"),
                    full,
                    lens: kept.lens_support,
                    bounded: kept.bounded,
                });
            }
            // A camera RAW the decoder knows but can't read says so;
            // anything else may have been a damaged image.
            let xtrans = |sensor_pixels| {
                if max_pixels > 0.0 && sensor_pixels > REDUCED_XTRANS_BILINEAR_ABOVE {
                    spektrafilm_io::XTransDemosaic::Bilinear
                } else {
                    spektrafilm_io::XTransDemosaic::Markesteijn
                }
            };
            let (image, exif, support) = spektrafilm_io::load_raw_bytes_unoriented_with(bytes, wb, correction, xtrans).map_err(|raw| {
                let raw = format!("{raw:#}");
                match raw.split_once("DecoderFailed(\"") {
                    Some((_, reason)) => JsError::new(reason.split('"').next().unwrap_or(&raw)),
                    None => js_error(not_an_image.context(raw)),
                }
            })?;
            orientation = exif;
            lens = support;
            (image, spektrafilm_io::InputColour::raw("rawler"))
        }
    };
    let (width, height) = (image.width, image.height);
    let target = kept_size(width, height, max_dim, max_pixels);
    let image = if target == (width, height) {
        image
    } else {
        // The full image goes as its copy comes.
        let small = preview::downsample_area(&image, target);
        drop(image);
        small
    };
    let full = if (5..=8).contains(&orientation) { (height, width) } else { (width, height) };
    Ok(Photo { image: image.oriented(orientation), colour, full, lens, bounded: false })
}

#[derive(Clone, Copy, PartialEq)]
struct Scaled {
    size: (u32, u32),
    interactive: bool,
}

/// An image and the key that names its pixels to the GPU, which keeps the
/// last ones it rendered uploaded.
type Keyed = (Rc<ImageBuf>, u64);

impl State {
    fn keyed(&mut self, image: ImageBuf) -> Keyed {
        self.keys += 1;
        (Rc::new(image), self.keys)
    }

    /// The size of the source fitted within `max_dim`.
    fn size_at(&self, max_dim: u32) -> Option<(u32, u32)> {
        let source = self.source.as_ref()?;
        let (width, height) = (source.0.width, source.0.height);
        let scale = (max_dim as f64 / width.max(height) as f64).min(1.0);
        Some((
            ((width as f64 * scale).round() as u32).clamp(1, width),
            ((height as f64 * scale).round() as u32).clamp(1, height),
        ))
    }

    /// The source fitted within `max_dim`, resampled once per size.
    fn source_at(&mut self, max_dim: u32, interactive: bool) -> Option<Keyed> {
        let source = self.source.clone()?;
        let (width, height) = (source.0.width, source.0.height);
        let size = self.size_at(max_dim)?;
        if size == (width, height) {
            return Some(source);
        }
        let key = Scaled { size, interactive };
        if let Some((_, image)) = self.scaled.iter().find(|(k, _)| *k == key) {
            return Some(image.clone());
        }
        let image = if interactive {
            preview::downsample_area(&source.0, size)
        } else {
            preview::rescale_preview_input_fast(&source.0, size)
        };
        let image = self.keyed(image);
        // One frame of each kind: replace the old one of this kind.
        self.scaled.retain(|(k, _)| k.interactive != interactive);
        self.scaled.push((key, image.clone()));
        Some(image)
    }
}

async fn render(
    state: &RefCell<State>,
    film: &str,
    paper: &str,
    params_json: &str,
    max_dim: u32,
    interactive: bool,
    present: bool,
    raw: bool,
    export_side: Option<u32>,
) -> Result<Rendered, JsError> {
    let started = web_time::Instant::now();
    let mut params = parse_params(params_json).map_err(js_error)?;
    params.vignette = Default::default();
    let mut stages = Stages::new(started);
    if present && let Some(rendered) = repost(state, film, paper, &params, max_dim, interactive, export_side, started).await? {
        return Ok(rendered);
    }
    let (pipeline, (source, source_key), backend, gpu) = {
        let mut state = state.borrow_mut();
        if !state.backend.is_gpu() {
            let (width, height) = state.size_at(max_dim).ok_or_else(|| JsError::new("no image loaded"))?;
            // The exact CPU convolution keeps three complex FFT planes
            // alive, plus the PSF, RGB images, and decoded source. Leave
            // room for those in wasm32's 4 GiB address space. The iPad
            // reproduction requested a 2.7 GiB Vec (itself > isize::MAX).
            // Reject before resampling or constructing the large PSF.
            const MAX_FFT_BUFFER_BYTES: u64 = 512 * 1024 * 1024;
            if preview::cpu_diffusion_fft_buffer_bytes(&params, width, height) > MAX_FFT_BUFFER_BYTES {
                return Err(JsError::new("BROWSER_RENDER_LIMIT: Diffusion at this resolution needs too much memory in this browser. Reduce its spatial scale or use the desktop app for full-resolution export."));
            }
        }
        let source = state.source_at(max_dim, interactive).ok_or_else(|| JsError::new("no image loaded"))?;
        stages.mark("resample");
        if let Some(colour) = &state.input_colour {
            params.io.apply_input_colour(colour);
        }
        data_fs::take_missing();
        let key = preview::preview_pipeline_cache_key(film, paper, &params);
        if state.pipeline.as_ref().is_none_or(|(old, _)| old != &key) {
            state.pipeline = None;
            // A stock preview's, when a tile's stock was chosen.
            let previewed = state.thumbnail_pipelines.iter().find(|(k, _)| *k == key).map(|(_, p)| Ok(p.clone()));
            let built = previewed.unwrap_or_else(|| calibrate(film, paper, &params));
            let missing = missing();
            if !missing.is_empty() {
                return Ok(Rendered::missing(missing));
            }
            state.pipeline = Some((key, built.map_err(|e| JsError::new(&e))?));
            stages.mark("pipeline");
        }
        if params.camera.auto_exposure && state.metering.is_none() {
            let full = &state.source.as_ref().unwrap().0;
            state.metering = Some(spektrafilm_core::stages::filming::metering_preview(full));
        }
        let mut pipeline = state.pipeline.as_ref().unwrap().1.clone().with_params(params.clone())
            .with_prepared_frame(state.prepared[interactive as usize].clone());
        if let Some(side) = export_side.filter(|&side| side > 0) {
            pipeline = pipeline.with_pixel_scale(preview::export_scale((source.0.width, source.0.height), (side, side)));
        }
        if let Some(metering) = state.metering.clone().filter(|_| params.camera.auto_exposure) {
            pipeline = pipeline.with_metering_preview(metering);
            let metered = metered_key(film, &params);
            let previewed = state.thumbnail_autoexposure.iter().find(|(k, _)| *k == metered).map(|(_, ev)| *ev);
            let ev = match (&state.autoexposure, previewed) {
                (Some((key, ev)), _) if *key == metered => *ev,
                (_, Some(ev)) => ev,
                _ => {
                    let ev = pipeline.frame_autoexposure_ev(&source.0);
                    stages.mark("meter");
                    ev
                }
            };
            state.autoexposure = Some((metered, ev));
            pipeline = pipeline.with_autoexposure_ev(ev);
        }
        let gpu = state.gpu.clone().filter(|_| present && state.canvas);
        (pipeline, source, state.backend.clone(), gpu)
    };
    stages.mark("prepare");

    // The GPU's readback resolves between tasks, so await it; whatever the
    // resident chain doesn't cover renders on the CPU, which never waits.
    let (mapped_tx, mapped_rx) = futures_channel::oneshot::channel();
    let on_mapped = Box::new(move || {
        let _ = mapped_tx.send(());
    });
    // The GPU makes the display bytes when they'd be the same, and presents
    // them when there's a canvas.
    let encoded = params.io.output_cctf_encoding;
    let post = || pipeline.display_post().map(std::sync::Arc::new);
    let output = match (!raw && pipeline.display_on_gpu(backend.as_ref()), gpu.is_some()) {
        (true, true) => ChainOutput::Present { encoded, post: post() },
        (true, false) => ChainOutput::Rgba8 { encoded, post: post() },
        (false, _) => ChainOutput::Scan,
    };
    let submitted = if backend.is_gpu() {
        pipeline.submit_resident(&source, Some(source_key), backend.as_ref(), output, on_mapped)
    } else {
        None
    };
    let (result, used_backend) = match submitted {
        Some(pending) => {
            stages.mark("submit");
            mapped_rx.await.map_err(|_| JsError::new("GPU readback was cancelled"))?;
            stages.mark("gpu");
            let result = pipeline.finish_submitted(pending, backend.as_ref());
            stages.mark("finish");
            (result, backend.name().to_owned())
        }
        None => {
            let (output, used) = pipeline
                .try_process_with_backend((*source).clone(), &CpuBackend)
                .map_err(|e| JsError::new(&e.to_string()))?;
            stages.mark("cpu");
            (ChainResult::Scan(output), used.to_owned())
        }
    };
    let missing = missing();
    if !missing.is_empty() {
        return Ok(Rendered::missing(missing));
    }
    let mut scan = Vec::new();
    let (width, height, mut rgba, mut presented) = match result {
        ChainResult::Scan(output) => {
            if raw {
                scan = output.data.clone();
            }
            let encoding = Encoding::new(&params.io.output_color_space, encoded);
            let (width, height, rgba) = preview::display_rgba(&output, usize::MAX, encoding);
            (width as u32, height as u32, rgba, false)
        }
        ChainResult::Rgba8 { width, height, rgba } => (width, height, rgba, false),
        ChainResult::Presented { width, height } => (width, height, Vec::new(), true),
        ChainResult::GrainUsmSums(_) => {
            return Err(JsError::new("Unexpected GPU result for render"));
        }
    };
    {
        let mut state = state.borrow_mut();
        if presented {
            state.shown = Some((look_key(&state, film, paper, &params, export_side), (width, height)));
        } else if gpu.is_some() {
            state.shown = None;
        }
    }
    if let Some(gpu) = gpu.filter(|_| !presented) {
        presented = gpu.present_rgba(width, height, &rgba);
        if presented {
            rgba = Vec::new();
        }
    }
    stages.mark("display");
    Ok(Rendered {
        width,
        height,
        rgba,
        scan,
        presented,
        missing,
        backend: used_backend,
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        stages: stages.text,
    })
}

/// A Post edit to the frame on the canvas: made again from its scan, with no
/// film chain, when everything else it was rendered from is the same. An
/// interactive frame takes the frame whatever its size, a settled one only
/// at its own size. None when it has to render.
async fn repost(
    state: &RefCell<State>,
    film: &str,
    paper: &str,
    params: &RuntimeParams,
    max_dim: u32,
    interactive: bool,
    export_side: Option<u32>,
    started: web_time::Instant,
) -> Result<Option<Rendered>, JsError> {
    let (gpu, post) = {
        let state = state.borrow();
        let Some(gpu) = state.gpu.clone().filter(|_| state.canvas) else {
            return Ok(None);
        };
        let Some((key, size)) = &state.shown else {
            return Ok(None);
        };
        let mut params = params.clone();
        if let Some(colour) = &state.input_colour {
            params.io.apply_input_colour(colour);
        }
        if *key != look_key(&state, film, paper, &params, export_side) || !(interactive || state.size_at(max_dim) == Some(*size)) {
            return Ok(None);
        }
        let post = (!params.post.is_identity()).then(|| {
            spektrafilm_core::post::PostProcess::new(&params.post, params.io.output_cctf_encoding, &params.io.output_color_space)
                .display()
        });
        (gpu, post)
    };
    let (drawn_tx, drawn_rx) = futures_channel::oneshot::channel();
    let on_drawn = Box::new(move || {
        let _ = drawn_tx.send(());
    });
    let Some((width, height)) = gpu.repost(post.as_ref(), on_drawn) else {
        state.borrow_mut().shown = None;
        return Ok(None);
    };
    let mut stages = Stages::new(started);
    stages.mark("submit");
    drawn_rx.await.map_err(|_| JsError::new("GPU drawing was cancelled"))?;
    stages.mark("post");
    Ok(Some(Rendered {
        width,
        height,
        rgba: Vec::new(),
        scan: Vec::new(),
        presented: true,
        missing: Vec::new(),
        backend: gpu.name().to_owned(),
        elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
        stages: stages.text,
    }))
}

/// What a frame is rendered from but its Post settings: the photograph, the
/// stocks and every other parameter.
fn look_key(state: &State, film: &str, paper: &str, params: &RuntimeParams, export_side: Option<u32>) -> String {
    let mut params = params.clone();
    params.post = Default::default();
    params.vignette = Default::default();
    let photo = state.source.as_ref().map_or(0, |(_, key)| *key);
    serde_json::json!([photo, film, paper, params, export_side]).to_string()
}

struct Stages {
    last: web_time::Instant,
    text: String,
}

impl Stages {
    fn new(started: web_time::Instant) -> Self {
        Stages { last: started, text: String::new() }
    }

    fn mark(&mut self, stage: &str) {
        let now = web_time::Instant::now();
        let ms = (now - self.last).as_secs_f64() * 1000.0;
        self.text += &format!("{}{stage} {ms:.0}", if self.text.is_empty() { "" } else { " · " });
        self.last = now;
    }
}

impl Rendered {
    fn missing(missing: Vec<String>) -> Self {
        let (backend, stages) = (String::new(), String::new());
        Rendered { width: 0, height: 0, rgba: Vec::new(), scan: Vec::new(), presented: false, missing, backend, elapsed_ms: 0.0, stages }
    }

    /// An original's ([`Engine::original`]).
    fn original(
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        presented: bool,
        state: &State,
        started: web_time::Instant,
        stages: Stages,
    ) -> Self {
        Rendered {
            width,
            height,
            rgba,
            scan: Vec::new(),
            presented,
            missing: Vec::new(),
            backend: state.backend.name().to_owned(),
            elapsed_ms: started.elapsed().as_secs_f64() * 1000.0,
            stages: stages.text,
        }
    }
}

fn js_error(e: anyhow::Error) -> JsError {
    JsError::new(&format!("{e:#}"))
}

fn missing() -> Vec<String> {
    data_fs::take_missing()
        .into_iter()
        .map(|path| path.strip_prefix(DATA_DIR).unwrap_or(&path).to_string_lossy().into_owned())
        .collect()
}

/// A RAW's input white balance, `io.raw_white_balance` as JSON: none or
/// empty is As Shot, missing fields take their defaults (serde). The shared
/// loaders validate it, for RAWs only: a developed raster ignores it.
fn parse_white_balance(json: Option<&str>) -> Result<spektrafilm_io::RawWhiteBalance, JsError> {
    match json.map(str::trim) {
        None | Some("") => Ok(Default::default()),
        Some(json) => serde_json::from_str(json).map_err(|e| JsError::new(&format!("RAW white balance: {e}"))),
    }
}

fn parse_params(json: &str) -> anyhow::Result<RuntimeParams> {
    if json.trim().is_empty() {
        return Ok(RuntimeParams::default());
    }
    let mut value: serde_json::Value = serde_json::from_str(json)?;
    spektrafilm_core::params::infer_input_interpretation(&mut value);
    Ok(serde_json::from_value(value)?)
}

/// Colour metadata from a decoded raster's headers and container tags,
/// matching `spektrafilm_io::decode_no_limits`.
fn file_colour<D: image::ImageDecoder>(bytes: &[u8], decoder: &mut D, format: image::ImageFormat) -> spektrafilm_io::colour::FileColour {
    let mut info = spektrafilm_io::colour::FileColour {
        icc: decoder.icc_profile().ok().flatten(),
        exif: decoder.exif_metadata().ok().flatten(),
        cmyk: matches!(
            decoder.original_color_type(),
            image::ExtendedColorType::Cmyk8 | image::ExtendedColorType::Cmyk16
        ),
        ..Default::default()
    };
    match format {
        image::ImageFormat::Png => info.png = spektrafilm_io::colour::tags::png_chunks(std::io::Cursor::new(bytes)),
        image::ImageFormat::Jpeg => info.cmyk |= spektrafilm_io::colour::tags::jpeg_components(std::io::Cursor::new(bytes)) == Some(4),
        image::ImageFormat::Tiff if info.icc.is_none() => info.icc = spektrafilm_io::colour::tags::tiff_icc(std::io::Cursor::new(bytes)),
        _ => {}
    }
    info
}

/// `spektrafilm_io`'s file decoder, from memory: orientation applied, the
/// embedded profile kept.
fn decode(
    bytes: &[u8],
) -> anyhow::Result<(image::DynamicImage, spektrafilm_io::colour::FileColour, image::ImageFormat)> {
    // A DNG's first TIFF image may be an RGB thumbnail. Recognize its
    // container before raster decoding so every photo entry point reaches
    // RAW development (and a damaged RAW never succeeds as a thumbnail).
    if spektrafilm_io::raw::is_dng(bytes) {
        anyhow::bail!("DNG requires RAW development");
    }
    use image::ImageDecoder;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    reader.no_limits();
    let format = reader.format().ok_or_else(|| anyhow::anyhow!("unknown image format"))?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut info = file_colour(bytes, &mut decoder, format);
    let mut img = image::DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    info.float = matches!(img, image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_));
    info.gray = !img.color().has_color();
    Ok((img, info, format))
}
