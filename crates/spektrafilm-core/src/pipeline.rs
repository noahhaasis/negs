/// 3-stage simulation pipeline: Filming → Printing → Scanning.
///
/// Full calibration chain:
///   1. Load spectra LUT → compute TC LUT for film sensitivity
///   2. Process virtual gray card through filming to get midgray spectral density
///   3. Compute print exposure normalization factor from midgray spectral density
///   4. Pass all calibration data to the pipeline stages
use std::path::Path;
use web_time::Instant;


use spektrafilm_gpu::ComputeBackend;
use spektrafilm_io::image_size::SizeError;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{Scalar, from_f64};
use spektrafilm_math::spectral::TcLut;

/// The range a display or an integer file holds: [0, 1] in linear light, or
/// up to the encoder's own white, `srgb_encode(1)`, once sRGB-encoded (it
/// rounds to 0.99999994 in f32). Clipping an encoded value to it gives
/// exactly what clipping before encoding would, so integer exports are the
/// same as when the scan clipped.
pub fn display_range(encoded: bool) -> (Scalar, Scalar) {
    let one = from_f64(1.0);
    let white = if encoded { spektrafilm_math::precision::srgb_encode(one) } else { one };
    (from_f64(0.0), white)
}

/// Clips the scan to [`display_range`]. The pipeline, like Python, returns
/// the scan unclipped: highlights may exceed 1 and the scanner's unsharp
/// mask undershoots below 0. Negs' finishing (Post, crop, border, resize,
/// the preview) works on the photograph as an integer file holds it, so it
/// clips first; the writers clip again when they quantise. NaN, which the
/// pure-gamma output encodings (Adobe RGB, DCI-P3) give below 0 as colour
/// does, clips to black, as the writers quantise it; otherwise resizing
/// would spread it to the neighbouring pixels.
pub fn clip_to_display(image: &mut ImageBuf, encoded: bool) {
    use rayon::prelude::*;
    let (lo, hi) = display_range(encoded);
    image.data.par_iter_mut().for_each(|v| *v = if v.is_nan() { lo } else { v.clamp(lo, hi) });
}

/// Diagnostic helper: when env var `$var` is set, dump the image's f64
/// pixel data to that path as a raw little-endian f64 blob. Used to
/// bisect the Python ↔ Rust drift one stage at a time without
/// modifying call sites. Silent no-op when the env var is unset.
pub(crate) fn dump_if_env(var: &str, image: &ImageBuf) {
    dump_values_if_env(var, || image.data.iter().map(|&v| v as f64).collect());
}

/// Like [`dump_if_env`] for any values; `values` only runs when `$var` is set.
pub(crate) fn dump_values_if_env(var: &str, values: impl FnOnce() -> Vec<f64>) {
    let Ok(path) = std::env::var(var) else {
        return;
    };
    let values = values();
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    match std::fs::write(&path, &bytes) {
        Ok(()) => tracing::info!(
            path = %path,
            count = values.len(),
            "dumped f64 buffer for {}",
            var
        ),
        Err(e) => tracing::error!("dump {var} → {path}: {e}"),
    }
}

fn stage_timings_enabled() -> bool {
    std::env::var_os("SPEKTRAFILM_STAGE_TIMINGS").is_some()
}

fn print_stage_timing(enabled: bool, stage: &str, start: Instant) {
    if enabled {
        eprintln!("stage {stage}: {} ms", start.elapsed().as_millis());
    }
}

use crate::enlarger;
use crate::illuminants::{select_illuminant, select_illuminant_f64};
use crate::params::RuntimeParams;
use crate::profile::Profile;
use crate::spectral_service;
use crate::stages;

/// The film-specific part of upstream `digest_params` (`_apply_film_specifics`
/// and the single-channel B&W layout). Every pipeline constructor runs it.
pub fn apply_film_specific_params(film: &Profile, params: &mut RuntimeParams) {
    // DIR-coupler gammas from `data/presets/couplers.toml`: class defaults,
    // the cine branch, then the stock (upstream `_apply_couplers_preset`).
    crate::couplers_presets::apply_couplers_preset(film, &mut params.film_render.dir_couplers);

    apply_halation_preset(film, params);

    // Monochrome grain is derived from the film, never user-set — clear it
    // for colour so a stray params file can't correlate the colour channels'
    // noise.
    params.film_render.grain.monochrome = film.is_bw();
    if film.is_bw() {
        // Upstream n_channels==1 semantics (`match_channels` keeps channel 0
        // of every per-channel tuple; the DIR matrix is 1×1 self-inhibition
        // with no interlayer terms). Forcing the arrays to channel-0 keeps the
        // broadcast 3-channel engine numerically identical to the upstream
        // single-channel run.
        let dir = &mut params.film_render.dir_couplers;
        dir.gamma_samelayer_rgb = Some([dir.gamma_samelayer()[0]; 3]);
        dir.gamma_interlayer_r_to_gb = Some([0.0, 0.0]);
        dir.gamma_interlayer_g_to_rb = Some([0.0, 0.0]);
        dir.gamma_interlayer_b_to_rg = Some([0.0, 0.0]);
        dir.langmuir_donor_k_rgb = [dir.langmuir_donor_k_rgb[0]; 3];
        dir.langmuir_receiver_k_rgb = [dir.langmuir_receiver_k_rgb[0]; 3];
        // Grain broadcasts channel 0 in `crate::grain::grain_settings`.
        let h = &mut params.film_render.halation;
        h.halation_strength = Some([h.strength()[0]; 3]);
        h.scatter_core_um = [h.scatter_core_um[0]; 3];
        h.scatter_tail_um = [h.scatter_tail_um[0]; 3];
        h.scatter_tail_weight = [h.scatter_tail_weight[0]; 3];
        h.halation_first_sigma_um = Some([h.first_sigma_um()[0]; 3]);
    }
}

/// Back-reflection halation baselines keyed by the profile's
/// `(use, antihalation)` tags, upstream's `_HALATION_PRESETS`
/// (`runtime/params_builder.py`, identical on main and experimental 28bf883).
/// The base material sets the first-bounce width (still triacetate 65 µm,
/// cine PET 50 µm) and the antihalation layer sets the strength. The
/// user-facing `halation_amount` and `halation_spatial_scale` scale these.
pub fn halation_preset(usage: &str, antihalation: &str) -> Option<([f64; 3], [f64; 3])> {
    let sigma_um = match usage {
        "still" => [65.0; 3],
        "cine" => [50.0; 3],
        _ => return None,
    };
    let strength = match antihalation {
        "strong" => [0.015, 0.005, 0.0],
        "weak" => [0.08, 0.02, 0.0],
        "no" => [0.30, 0.10, 0.015],
        _ => return None,
    };
    Some((sigma_um, strength))
}

/// Upstream `_apply_halation_preset`: film profiles take the preset for their
/// tags in `halation_first_sigma_um` and `halation_strength`, where those are
/// unset. A value set in params wins, as a saved GUI state does upstream.
fn apply_halation_preset(film: &Profile, params: &mut RuntimeParams) {
    if !film.is_film() {
        return;
    }
    if let Some((sigma_um, strength)) = halation_preset(&film.info.usage, &film.info.antihalation) {
        let h = &mut params.film_render.halation;
        h.halation_first_sigma_um.get_or_insert(sigma_um);
        h.halation_strength.get_or_insert(strength);
    }
}

#[derive(Clone)]
pub struct Pipeline {
    pub film: Profile,
    pub print: Profile,
    pub params: RuntimeParams,
    tc_lut: Option<TcLut>,
    /// Illuminant used by the RGB→tc projection before TC LUT lookup.
    /// hanatos2025 uses the film reference illuminant; the reflectance methods
    /// recover reflectance under their scene illuminant (D65) and relight it by
    /// the reference illuminant when the tc LUT is built.
    front_illuminant: String,
    /// Print exposure normalization factor (1/geomean of midgray raw through enlarger).
    print_exposure_factor: f64,
    /// Filtered enlarger illuminant for printing stage (f64 for Python parity).
    print_illuminant: Vec<f64>,
    /// The enlarger's neutral C/M/Y filters in f64 (the database lookup when
    /// it applies), which `print_illuminant` adds the M/Y shifts to.
    neutral_cmy: [f64; 3],
    /// Print paper sensitivity, `10^log_sensitivity` with NaN → 0; empty for
    /// the simplified pipeline. Kept for [`Self::compute_print_exposure_factor`].
    print_sensitivity: Vec<[f64; 3]>,
    /// Constant preflash raw 3-vector added to the print exposure before the
    /// inner log10. `[0; 3]` unless the enlarger preflash is active.
    preflash_raw: [f64; 3],
    /// Output gamut compressor (built once; identity unless oklch is enabled).
    output_gamut: crate::gamut_compression::OutputGamutCompress,
    /// The auto-exposure metering frame
    /// ([`stages::filming::metering_preview`]) of the full source, when the
    /// caller resized it before the pipeline. `None` meters the image given
    /// to `process`, before its own working-size resize.
    metering_preview: Option<ImageBuf>,
    /// The auto-exposure EV already metered for this frame by a caller that
    /// renders it repeatedly; see [`Self::with_autoexposure_ev`].
    autoexposure_ev: Option<f64>,
    /// Pre-metered lab-scanner balance and HyperTone guide for this frame;
    /// see [`Self::with_lab_meter`].
    lab_meter: Option<std::sync::Arc<crate::lab_scan::meter::LabMeter>>,
    /// The caller's slot for this frame's Prep output; see
    /// [`Self::with_prepared_frame`].
    prepared_frame: Option<crate::prep::PreparedFrame>,
    /// The backend slot and the caller's frame name for keeping the film
    /// side; see [`Self::with_film_cache`].
    film_cache: Option<(u32, u64)>,
    /// Tile geometry when rendering a sub-rectangle of a larger full-resolution
    /// photograph: `(full_width, full_height, origin_x, origin_y)`.
    tile: Option<(u32, u32, u32, u32)>,
    /// The frame's size over its export's; see [`Self::with_pixel_scale`].
    pixel_scale: f64,
    /// Pre-computed global multiplicative unsharp mask `[sum_before_rgb, sum_after_rgb]`
    /// for tiled grain renormalization (`None` reduces over the image itself).
    grain_usm_sums: Option<[f32; 6]>,
    /// True when the caller already applied `input_cctf_decoding`,
    /// `autoexposure_ev`, `camera.exposure_compensation_ev`, and `prep`
    /// (e.g. via [`crate::prep::TiledPrep`]).
    prep_applied: bool,
    /// The photograph's dodging and burning; see [`Self::light_mask_for`].
    dodge_burn: Option<crate::dodge_burn::DodgeBurn>,
    /// Optional 3×3 linear white-balance adjustment matrix applied on the fly
    /// to borrowed input pixels (`f64 -> f32`, matching
    /// [`spektrafilm_io::apply_wb_pixel`]), avoiding a full-resolution copy.
    input_matrix: Option<[[f64; 3]; 3]>,
    /// Pre-evaluated light mask for a tile whose input buffer already had
    /// [`crate::prep::TiledPrep`] applied (`prep_applied == true`), so edge-
    /// following masks still read the pre-Prep photograph.
    precomputed_light: Option<(crate::dodge_burn::Light, std::sync::Arc<Vec<f32>>)>,
}

impl Pipeline {
    /// Accessor for the pre-computed TC LUT (used by parity tests).
    pub fn tc_lut(&self) -> Option<&TcLut> {
        self.tc_lut.as_ref()
    }
    /// Accessor for the print exposure factor (parity tests).
    pub fn print_exposure_factor(&self) -> f64 {
        self.print_exposure_factor
    }
    /// Accessor for the filtered print illuminant (parity tests).
    pub fn print_illuminant_slice(&self) -> &[f64] {
        &self.print_illuminant
    }
    /// Accessor for the constant preflash raw vector (parity tests / debug).
    pub fn preflash_raw(&self) -> [f64; 3] {
        self.preflash_raw
    }

    /// Return a copy of this calibrated pipeline with updated runtime params.
    /// Callers must only use this when the calibration-affecting inputs match
    /// the pipeline that was originally built
    /// ([`crate::preview::preview_pipeline_cache_key`]). The enlarger's M/Y
    /// shifts and preflash, and the print exposure factor (exposure
    /// compensation, film gamma, film curves), follow `params`, as a pipeline
    /// built with them would have them, so those don't.
    pub fn with_params(mut self, params: RuntimeParams) -> Self {
        let mut params = params;
        apply_film_specific_params(&self.film, &mut params);
        self.output_gamut = crate::gamut_compression::OutputGamutCompress::build(
            &params.io.output_gamut_compress,
            &params.io.output_color_space,
        );
        self.params = params;
        self.apply_film_curves_morph();
        // The simplified pipeline (`Pipeline::new`) neither calibrates nor
        // preflashes; it keeps the enlarger it was built with.
        if self.tc_lut.is_some() {
            let [c, m, y] = self.neutral_cmy;
            self.params.enlarger.c_filter_neutral = c as f32;
            self.params.enlarger.m_filter_neutral = m as f32;
            self.params.enlarger.y_filter_neutral = y as f32;
            self.filter_enlarger();
        }
        self.print_exposure_factor = self.compute_print_exposure_factor();
        self
    }

    /// The print illuminant through the enlarger's neutral filters plus the
    /// M/Y shifts, and the preflash's constant raw exposure, from
    /// `self.params.enlarger`. f64 for Python parity: the neutral C/M/Y come
    /// from the f64 lookup, the shifts are f32 in params.
    fn filter_enlarger(&mut self) {
        let [c, m, y] = self.neutral_cmy;
        let enlarger = &self.params.enlarger;
        self.print_illuminant = enlarger::enlarger_filtered_illuminant_f64(
            &enlarger.illuminant,
            c,
            m + enlarger.m_filter_shift as f64,
            y + enlarger.y_filter_shift as f64,
        );
        // Constant enlarger preflash exposure (Python `_compute_raw_preflash`):
        // film base density lit by the preflash-filtered illuminant, integrated
        // against the print sensitivity. Off (→ [0; 3]) unless preflash_exposure > 0.
        // Upstream lights the profile's base here, without `film_render.base`.
        self.preflash_raw = enlarger::compute_preflash_raw(
            enlarger,
            c,
            m,
            y,
            &self.film.data.base_density,
            &self.print_sensitivity,
        );
    }

    /// Re-filter the enlarger with M and Y filter shifts in f64, the unknowns
    /// of [`crate::print_balance`], and renormalize the print exposure, as
    /// upstream's solver does by setting `enlarger.{m,y}_filter_shift` on a
    /// built pipeline. The C filter and the preflash don't change.
    pub(crate) fn set_print_filter_shifts(&mut self, m_shift: f64, y_shift: f64) {
        let [c, m, y] = self.neutral_cmy;
        self.print_illuminant = enlarger::enlarger_filtered_illuminant_f64(
            &self.params.enlarger.illuminant,
            c,
            m + m_shift,
            y + y_shift,
        );
        self.params.enlarger.m_filter_shift = m_shift as f32;
        self.params.enlarger.y_filter_shift = y_shift as f32;
        self.print_exposure_factor = self.compute_print_exposure_factor();
    }

    /// Meter auto exposure on `preview`, the
    /// [`stages::filming::metering_preview`] of the full source frame, rather
    /// than on the image given to `process`. Callers that resize the source
    /// before the pipeline (Image Size, a preview's reduced frame) pass the
    /// source's preview so every size of the frame gets the same exposure,
    /// as upstream meters the frame before its crop and resize.
    pub fn with_metering_preview(mut self, preview: ImageBuf) -> Self {
        self.metering_preview = Some(preview);
        self
    }

    /// Use `ev`, a [`Self::frame_autoexposure_ev`] of this frame from an
    /// earlier render, instead of metering again. Only valid while the
    /// metering inputs match: the film, the metering method and the input
    /// colour space and settings.
    pub fn with_autoexposure_ev(mut self, ev: f64) -> Self {
        self.autoexposure_ev = Some(ev);
        self
    }

    /// Supply a pre-computed [`crate::lab_scan::meter::LabMeter`] (balance +
    /// HyperTone guide) so preview, full-frame export, and tiled export share
    /// the exact same per-frame metering.
    pub fn with_lab_meter(mut self, meter: std::sync::Arc<crate::lab_scan::meter::LabMeter>) -> Self {
        self.lab_meter = Some(meter);
        self
    }

    /// Meter a frame's lab-scanner density, colour cast, and HyperTone guide
    /// on the CPU (in f64, with grain and glare off) from a small metering
    /// preview image (e.g. `stages::filming::metering_preview`).
    pub fn meter_lab_scan(&self, preview: &ImageBuf, autoexposure_ev: f64) -> crate::lab_scan::meter::LabMeter {
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let kind = crate::lab_scan::look::FilmKind::of(&self.film);
        let mut params = self.params.clone();
        params.film_render.grain.active = false;
        params.film_render.glare.active = false;
        params.io.photo_long_side_px = None;
        params.io.upscale_factor = 1.0;
        let meter_pipe = self.clone().with_params(params);

        let color_ref = if meter_pipe.params.workflow.converts_film() {
            crate::color_reference::ColorReference::identity()
        } else {
            crate::color_reference::ColorReference::compute(
                &meter_pipe.film,
                &meter_pipe.print,
                &meter_pipe.params,
                &meter_pipe.print_illuminant,
                meter_pipe.print_exposure_factor,
                meter_pipe.preflash_raw,
            )
        };
        let filmed = if meter_pipe.params.workflow.converts_film() {
            let mut img = preview.clone();
            meter_pipe.convert_film(&mut img);
            img
        } else {
            let log_raw = stages::filming::expose_tiled(
                preview.clone(),
                &meter_pipe.film,
                &meter_pipe.params,
                &CPU,
                meter_pipe.tc_lut.as_ref(),
                &select_illuminant(&meter_pipe.front_illuminant),
                color_ref.filming_exposure_correction,
                autoexposure_ev,
                None,
                false,
            );
            stages::filming::develop_tiled(log_raw, &meter_pipe.film, &meter_pipe.params, &CPU, None, None, 1.0)
        };

        let stops = if kind.is_positive() {
            let rgb = stages::scanning::scan_film_linear_rec709(
                filmed,
                &meter_pipe.film,
                &meter_pipe.params,
                &CPU,
                &color_ref,
            );
            crate::lab_scan::to_stops_image(&rgb, None)
        } else {
            let lut = crate::lab_scan::lut::LabExposureLut::for_pipeline(self);
            let mut stops = crate::lab_scan::to_stops_image(&filmed, Some(&lut));
            if meter_pipe.params.workflow.converts_film() {
                // A scanned negative comes with its holder, which reads as the
                // brightest light there is, and its rebate: neither is metered.
                let range = meter_pipe.film_converter().density_range();
                for (stops, cmy) in stops.data.chunks_exact_mut(3).zip(filmed.data.chunks_exact(3)) {
                    if !crate::negative::picture_density([0, 1, 2].map(|c| spektrafilm_math::precision::to_f64(cmy[c])), range) {
                        stops.fill(spektrafilm_math::precision::from_f64(f64::NAN));
                    }
                }
            }
            stops
        };
        crate::lab_scan::meter::LabMeter::from_stops_image(&stops, kind.is_bw())
    }

    /// Resolve the lab-scanner meter for `image`: pre-supplied if present,
    /// otherwise metered on `metering_preview` or a downscaled copy of `image`.
    pub fn frame_lab_meter(&self, image: &ImageBuf, autoexposure_ev: f64) -> std::sync::Arc<crate::lab_scan::meter::LabMeter> {
        if let Some(m) = &self.lab_meter {
            return std::sync::Arc::clone(m);
        }
        let preview = match &self.metering_preview {
            Some(p) => p.clone(),
            None => stages::filming::metering_preview_with_matrix(image, self.input_matrix),
        };
        std::sync::Arc::new(self.meter_lab_scan(&preview, autoexposure_ev))
    }

    /// Keep the GPU path's Prep output in `frame` and reuse it while nothing
    /// Prep reads changes (its settings, the exposure before it, the input
    /// decoding and the frame size), so other edits skip Prep. The caller
    /// promises that every image it renders with `frame` at one size has the
    /// same pixels, and uses a new slot when they change. The kept frame
    /// stays uploaded on a GPU that keeps keyed inputs, under a key of its
    /// own (`1 << 63` and up: the caller's image keys stay below).
    pub fn with_prepared_frame(mut self, frame: crate::prep::PreparedFrame) -> Self {
        self.prepared_frame = Some(frame);
        self
    }

    /// Let [`Self::process_resident_borrowed`] keep its film side (the film
    /// density after grain) in the backend's `slot` and reuse it while every
    /// input of the film stages is the same (ticket 41). `frame` names the
    /// image's pixels: the caller promises that every image it renders with
    /// one `frame` and size has the same pixels, as for
    /// [`Self::with_prepared_frame`]. The input decoding and Prep join the
    /// name here; the backend compares the film stages' inputs itself.
    pub fn with_film_cache(mut self, slot: u32, frame: u64) -> Self {
        self.film_cache = Some((slot, frame));
        self
    }

    /// Render a tile at `(origin_x, origin_y)` of a `(full_width, full_height)`
    /// photograph. Physical pixel scale (`pixel_size_um`, grain, halation,
    /// couplers, diffusion, chroma denoise) and per-pixel noise coordinates
    /// follow the full photograph rather than the tile's dimensions.
    pub fn with_tile(mut self, full_width: u32, full_height: u32, origin_x: u32, origin_y: u32) -> Self {
        self.tile = Some((full_width, full_height, origin_x, origin_y));
        self
    }

    /// Render a reduced frame of an export: `scale` is this frame's size over
    /// the export's, at most 1.
    pub fn with_pixel_scale(mut self, scale: f64) -> Self {
        self.pixel_scale = if scale.is_finite() && scale > 0.0 { scale.min(1.0) } else { 1.0 };
        self
    }

    /// See [`Self::with_pixel_scale`].
    pub fn pixel_scale(&self) -> f64 {
        self.pixel_scale
    }

    /// Override the grain multiplicative unsharp mask `[sum_before_rgb, sum_after_rgb]`
    /// with pre-computed whole-frame sums (used by tiled export Pass 2).
    pub fn with_grain_usm_sums(mut self, sums: [f32; 6]) -> Self {
        self.grain_usm_sums = Some(sums);
        self
    }

    /// Dodge and burn parts of the print ([`crate::dodge_burn`]). The
    /// adjustments follow the photograph whatever size or tile is rendered;
    /// metering, the tone graph and a negative's Auto never see them.
    pub fn with_dodge_burn(mut self, dodge_burn: Option<crate::dodge_burn::DodgeBurn>) -> Self {
        self.dodge_burn = dodge_burn;
        self.precomputed_light = None;
        self
    }

    pub fn dodge_burn(&self) -> Option<&crate::dodge_burn::DodgeBurn> {
        self.dodge_burn.as_ref()
    }

    /// Supply a pre-evaluated light mask for this tile (used by tiled export
    /// when `TiledPrep` mutates the tile buffer before handing it to the
    /// pipeline, so edge-following masks still read pre-Prep pixels).
    pub fn with_precomputed_light_mask(
        mut self,
        mask: Option<(crate::dodge_burn::Light, Vec<f32>)>,
    ) -> Self {
        self.precomputed_light = mask.map(|(l, v)| (l, std::sync::Arc::new(v)));
        self
    }

    /// Whether the photograph is printed on paper: not a film scan, a slide
    /// or a lab scan.
    pub fn prints(&self) -> bool {
        !self.params.lab_scan.active && !(self.params.io.scan_film && !self.params.workflow.converts_film())
    }

    /// The one place that says where dodging and burning act: what to
    /// multiply each pixel's light by in a render of `width` × `height` (the
    /// working size, or this tile), and whether that is the paper's exposure
    /// or, with no paper, the scan's light. `None` changes nothing.
    pub fn light_mask(&self, width: u32, height: u32) -> Option<(crate::dodge_burn::Light, Vec<f32>)> {
        if let Some((light, values)) = &self.precomputed_light {
            return Some((*light, values.as_ref().clone()));
        }
        let dodge_burn = self.dodge_burn.as_ref()?;
        let grid = match self.tile {
            Some((fw, fh, ox, oy)) => spektrafilm_math::light_mask::Grid { full: (fw, fh), origin: (ox, oy), size: (width, height) },
            None => spektrafilm_math::light_mask::Grid::whole(width, height),
        };
        let light = if self.prints() { crate::dodge_burn::Light::Print } else { crate::dodge_burn::Light::Scan };
        Some((light, dodge_burn.light(&grid, light)?))
    }

    /// Like [`Self::light_mask`], passing the pre-Prep input image (at the
    /// working or tile size) so `edges: true` brush adjustments follow edges
    /// in the pre-Prep photograph.
    pub fn light_mask_for(&self, pre_prep: &ImageBuf) -> Option<(crate::dodge_burn::Light, Vec<f32>)> {
        if let Some((light, values)) = &self.precomputed_light {
            return Some((*light, values.as_ref().clone()));
        }
        let dodge_burn = self.dodge_burn.as_ref()?;
        let grid = match self.tile {
            Some((fw, fh, ox, oy)) => spektrafilm_math::light_mask::Grid {
                full: (fw, fh),
                origin: (ox, oy),
                size: (pre_prep.width, pre_prep.height),
            },
            None => spektrafilm_math::light_mask::Grid::whole(pre_prep.width, pre_prep.height),
        };
        let light = if self.prints() { crate::dodge_burn::Light::Print } else { crate::dodge_burn::Light::Scan };
        let wb_adjusted;
        let guide_image = if dodge_burn.needs_guide() {
            match self.input_matrix {
                Some(m) => {
                    wb_adjusted = spektrafilm_io::applied_wb_image(pre_prep, &m);
                    &wb_adjusted
                }
                None => pre_prep,
            }
        } else {
            pre_prep
        };
        let values = dodge_burn.light_with_image(
            &grid,
            light,
            Some(guide_image),
            &self.params.io.input_color_space,
            self.params.io.input_cctf_decoding,
        )?;
        Some((light, values))
    }

    /// Mark input decoding, camera/auto exposure and Prep as already applied
    /// to the input image (used with [`crate::prep::TiledPrep`]).
    pub fn with_prep_applied(mut self) -> Self {
        self.prep_applied = true;
        self
    }

    /// Apply a 3×3 white-balance adjustment matrix (`f64 -> f32`) to input
    /// pixels on the fly during upload / metering / CPU entry, bit-identical
    /// to transforming the image first without allocating a full-size copy.
    pub fn with_input_wb_matrix(mut self, matrix: Option<[[f64; 3]; 3]>) -> Self {
        self.input_matrix = matrix;
        self
    }

    pub fn input_wb_matrix(&self) -> Option<[[f64; 3]; 3]> {
        self.input_matrix
    }

    /// The auto-exposure EV for a frame whose metering preview is `preview`
    /// (upstream `FilmingStage._auto_exposure`): the preview's film raw,
    /// through the same upsampler as the exposure but always on the CPU, so
    /// every backend meters alike. 0 with auto exposure off.
    pub fn autoexposure_ev(&self, preview: &ImageBuf) -> f64 {
        if !self.params.camera.auto_exposure {
            return 0.0;
        }
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let raw = stages::filming::encoded_rgb_to_film_raw(
            preview,
            &self.params,
            &CPU,
            self.tc_lut.as_ref(),
            &select_illuminant(&self.front_illuminant),
        );
        let ev = stages::filming::measure_raw_autoexposure_ev(
            raw.as_ref().unwrap_or(preview),
            &self.params.camera.auto_exposure_method,
            1.0,
        );
        tracing::info!(
            width = preview.width,
            height = preview.height,
            method = self.params.camera.auto_exposure_method,
            ev = ev,
            "autoexposure"
        );
        ev
    }

    /// The EV `process` applies to `image`, the full frame it was given: the
    /// metering preview's EV if the caller supplied one, else `image`'s.
    pub fn frame_autoexposure_ev(&self, image: &ImageBuf) -> f64 {
        if !self.params.camera.auto_exposure {
            return 0.0;
        }
        if let Some(ev) = self.autoexposure_ev {
            return ev;
        }
        match &self.metering_preview {
            Some(preview) => self.autoexposure_ev(preview),
            None => self.autoexposure_ev(&stages::filming::metering_preview_with_matrix(image, self.input_matrix)),
        }
    }

    /// Bake the film-curve morph into `film.data.density_curves` and
    /// `film.data.density_curves_layers`, as upstream experimental bakes
    /// `film_render.chemistry` into the film profile before any stage reads
    /// it (`apply_print_curves_morph_with_layers`). The curves are always
    /// re-evaluated from the fitted model; inactive or identity settings
    /// reproduce the model-derived curves the profile was loaded with.
    fn apply_film_curves_morph(&mut self) {
        let Some(model) = self.film.data.density_curves_model.as_ref() else {
            // Only programmatically built profiles lack a model; `load_profile`
            // refuses them. Keep their curves as they are.
            return;
        };
        let mut morph = self.params.film_render.density_curves_morph.clone();
        if self.film.is_bw() {
            // Upstream morphs a B&W stock's single channel with the red
            // factor; keep the three broadcast lanes identical.
            morph.gamma_factor_green = morph.gamma_factor_red;
            morph.gamma_factor_blue = morph.gamma_factor_red;
        }
        let log_exposure = &self.film.data.log_exposure;
        let positive = self.film.is_positive();
        let result =
            crate::print_morph::morph_density_curves_with_layers(log_exposure, model, &morph, positive)
                .or_else(|e| {
                    tracing::error!(error = %e, "film-curve morph failed; using the fitted curves");
                    let inactive = crate::params::CurvesMorphParams { active: false, ..morph.clone() };
                    crate::print_morph::morph_density_curves_with_layers(
                        log_exposure,
                        model,
                        &inactive,
                        positive,
                    )
                });
        match result {
            Ok((total, layers)) => {
                let n_layers = model.n_layers();
                self.film.data.density_curves = total.iter().map(|row| row.to_vec()).collect();
                self.film.data.density_curves_layers = if n_layers > 1 {
                    layers
                        .iter()
                        .map(|row| row.iter().map(|l| l.to_vec()).collect())
                        .collect()
                } else {
                    Vec::new()
                };
            }
            Err(e) => tracing::error!(error = %e, "film density curve model is unusable"),
        }
    }
}

impl Pipeline {
    /// Create pipeline without spectral LUT (simplified path).
    ///
    /// # Panics
    ///
    /// On a light-source name `illuminants::check_names` rejects;
    /// [`Pipeline::new_with_spectral`] returns an error instead.
    pub fn new(film: Profile, print: Profile, params: RuntimeParams) -> Self {
        // B&W profiles must be resolved on every construction path —
        // an unresolved family would read development-time columns as
        // R/G/B channels.
        let film = crate::profile::resolve_for_render(film, params.film_render.development_time);
        let print = crate::profile::resolve_for_render(print, params.print_render.development_time);
        let print_illuminant = enlarger::enlarger_filtered_illuminant_f64(
            &params.enlarger.illuminant,
            params.enlarger.c_filter_neutral as f64,
            (params.enlarger.m_filter_neutral + params.enlarger.m_filter_shift) as f64,
            (params.enlarger.y_filter_neutral + params.enlarger.y_filter_shift) as f64,
        );
        let output_gamut = crate::gamut_compression::OutputGamutCompress::build(
            &params.io.output_gamut_compress,
            &params.io.output_color_space,
        );
        let front_illuminant = film.info.reference_illuminant.clone();
        let neutral_cmy = [
            params.enlarger.c_filter_neutral as f64,
            params.enlarger.m_filter_neutral as f64,
            params.enlarger.y_filter_neutral as f64,
        ];
        let mut pipeline = Self {
            film,
            print,
            params,
            tc_lut: None,
            front_illuminant,
            print_exposure_factor: 1.0,
            print_illuminant,
            neutral_cmy,
            print_sensitivity: Vec::new(),
            preflash_raw: [0.0; 3],
            output_gamut,
            metering_preview: None,
            autoexposure_ev: None,
            lab_meter: None,
            prepared_frame: None,
            film_cache: None,
            tile: None,
            pixel_scale: 1.0,
            grain_usm_sums: None,
            prep_applied: false,
            dodge_burn: None,
            input_matrix: None,
            precomputed_light: None,
        };
        pipeline.apply_film_curves_morph();
        pipeline
    }

    /// Create pipeline with full Hanatos2025 spectral upsampling and calibration.
    pub fn new_with_spectral(
        film: Profile,
        print: Profile,
        mut params: RuntimeParams,
        data_dir: &Path,
    ) -> Result<Self, String> {
        // B&W profiles: collapse the development-time family to the selected
        // time and broadcast the single channel onto the 3-channel engine
        // layout. Must happen before anything reads the profile data.
        let film = crate::profile::resolve_for_render(film, params.film_render.development_time);
        let print = crate::profile::resolve_for_render(print, params.print_render.development_time);
        // Unknown light-source names are an error here (Python: `KeyError`),
        // so the stages below can resolve them without failing.
        crate::illuminants::check_names(&film, &print, &params)?;

        // Python parity: mirror `_apply_film_specifics` in
        // `spektrafilm/runtime/params_builder.py`. Python applies these
        // overrides inside `digest_params()` before the pipeline runs,
        // so a fresh `RuntimeParams::default()` does NOT match what
        // Python uses. The DIR-coupler gammas in particular differ
        // between positive and negative films.
        apply_film_specific_params(&film, &mut params);

        // Python parity: look up per-(print, illuminant, film) neutral filter values from
        // the JSON database — matches `apply_database_neutral_print_filters`, including
        // its C0 M50 Y50 fallback for combinations the database lacks.
        // Keep the f64 lookup values around (params is f32) — narrowing to
        // f32 here costs ~4e-8 precision through the `10^(-cc/100)` step.
        let mut neutral_cmy_f64: Option<[f64; 3]> = None;
        if params.settings.neutral_print_filters_from_database {
            let db = crate::neutral_filters::NeutralFilters::load(data_dir);
            let print_stock = print.info.stock.as_deref().unwrap_or("");
            let film_stock = film.info.stock.as_deref().unwrap_or("");
            // Experimental falls back to C0 M50 Y50 for combinations the
            // database lacks (`_DEFAULT_NEUTRAL_PRINT_FILTERS`), so any pair
            // prints, instead of keeping the current filters.
            let [c, m, y] = db
                .lookup(print_stock, &params.enlarger.illuminant, film_stock)
                .unwrap_or(crate::neutral_filters::DEFAULT_NEUTRAL_PRINT_FILTERS);
            params.enlarger.c_filter_neutral = c as f32;
            params.enlarger.m_filter_neutral = m as f32;
            params.enlarger.y_filter_neutral = y as f32;
            neutral_cmy_f64 = Some([c, m, y]);
        }
        let cmy_f64 = neutral_cmy_f64.unwrap_or([
            params.enlarger.c_filter_neutral as f64,
            params.enlarger.m_filter_neutral as f64,
            params.enlarger.y_filter_neutral as f64,
        ]);

        // Film sensitivity: Python `sensitivity = np.nan_to_num(10 ** log_sensitivity)` — f64.
        let log_sens = film.log_sensitivity_f64();
        let mut sensitivity: Vec<[f64; 3]> = log_sens
            .iter()
            .map(|row| {
                let mut out = [0.0f64; 3];
                for c in 0..3 {
                    let v = 10.0f64.powf(row[c]);
                    out[c] = if v.is_nan() { 0.0 } else { v };
                }
                out
            })
            .collect();
        // A camera taking filter multiplies the light reaching the film, so
        // it folds into the sensitivity that every upsampler integrates,
        // without renormalisation (upstream `_rgb_to_film_raw`).
        if let Some(transmittance) =
            crate::color_filters::transmittance(data_dir, &params.camera.color_filter)?
        {
            for (row, t) in sensitivity.iter_mut().zip(transmittance) {
                for v in row.iter_mut() {
                    *v *= t;
                }
            }
        }
        dump_values_if_env("SPEKTRAFILM_DUMP_FILM_SENSITIVITY", || {
            sensitivity.iter().flatten().copied().collect()
        });

        let ref_illuminant = select_illuminant(&film.info.reference_illuminant);
        let ref_illuminant_f64 = select_illuminant_f64(&film.info.reference_illuminant);
        let mut front_illuminant = film.info.reference_illuminant.clone();

        // RGB → film raw upsampler, mirroring Python `_rgb_to_film_raw`: every
        // method builds a tc → raw LUT. `hanatos2025` integrates irradiance
        // spectra (optionally windowed); the reflectance methods
        // (`arctic2026beta04`, `mallett2019`, `athanor2027`) relight their surfaces by the
        // film reference illuminant, and the runtime projects chromaticity
        // under their scene illuminant instead.
        let method = spectral_service::upsampling_method(&params.settings.rgb_to_raw_method)?;
        let spectra_lut = spectral_service::load_method_lut(data_dir, method)?;
        let input_gamut =
            crate::input_gamut::InputGamutCompress::from_params(&params.io.input_gamut_compress)?;
        let tc_lut = match method.kind {
            spectral_service::LutKind::Irradiance => {
                let window_params: Vec<f64> =
                    film.data.hanatos2025_adaptation_window_params.clone();
                let tc_lut = if params.settings.apply_hanatos2025_adaptation_window
                    && window_params.len() >= 4
                {
                    // White balance references the neutral the LUT emits at
                    // the reference illuminant's chromaticity.
                    let neutral = spectral_service::neutral_spectrum(
                        &spectra_lut,
                        spektrafilm_math::spectral::illuminant_to_xy(&ref_illuminant),
                    );
                    spectral_service::compute_tc_lut_with_window(
                        &spectra_lut,
                        &sensitivity,
                        &window_params,
                        &neutral,
                    )
                } else {
                    spectral_service::compute_tc_lut(&spectra_lut, &sensitivity)
                };

                // Bake input gamut compression into the LUT at build time, around
                // the film reference illuminant (the runtime's achromatic axis).
                // The per-pixel path then stays compression-agnostic.
                if input_gamut.is_active() {
                    let (rx, ry) = spektrafilm_math::spectral::illuminant_to_xy(&ref_illuminant);
                    input_gamut.remap(&tc_lut, [rx, ry])
                } else {
                    tc_lut
                }
            }
            spectral_service::LutKind::Reflectance { scene_illuminant } => {
                front_illuminant = scene_illuminant.into();
                let scene_xy =
                    spektrafilm_math::spectral::illuminant_to_xy(&select_illuminant(scene_illuminant));
                let tc_lut = spectral_service::compute_reflectance_tc_lut(
                    &spectra_lut,
                    &sensitivity,
                    &ref_illuminant_f64,
                    scene_xy,
                );
                // Centred on the scene white: the runtime addresses the LUT
                // under the scene illuminant.
                if input_gamut.is_active() {
                    input_gamut.remap(&tc_lut, [scene_xy.0, scene_xy.1])
                } else {
                    tc_lut
                }
            }
        };
        let tc_lut = Some(tc_lut);
        if let Some(lut) = &tc_lut {
            dump_values_if_env("SPEKTRAFILM_DUMP_TC_LUT", || lut.data.clone());
        }

        // Python parity: sensitivities are pre-balanced in the profile so midgray ≈ 1.0.
        // The TC LUT is used unnormalized — Python's `rgb_to_raw_hanatos2025` does NOT scale it.
        // See `spektrafilm/utils/spectral_upsampling.py:rgb_to_raw_hanatos2025` (comment line 373).

        // Print sensitivity: Python `sensitivity = np.nan_to_num(10 ** log_sensitivity)` — f64 with NaN→0.
        let print_log_sens = print.log_sensitivity_f64();
        let print_sensitivity: Vec<[f64; 3]> = print_log_sens
            .iter()
            .map(|row| {
                let mut out = [0.0f64; 3];
                for c in 0..3 {
                    let v = 10.0f64.powf(row[c]);
                    out[c] = if v.is_nan() { 0.0 } else { v };
                }
                out
            })
            .collect();

        let output_gamut = crate::gamut_compression::OutputGamutCompress::build(
            &params.io.output_gamut_compress,
            &params.io.output_color_space,
        );
        let mut pipeline = Self {
            film,
            print,
            params,
            tc_lut,
            front_illuminant,
            print_exposure_factor: 1.0,
            print_illuminant: Vec::new(),
            neutral_cmy: cmy_f64,
            print_sensitivity,
            preflash_raw: [0.0; 3],
            output_gamut,
            metering_preview: None,
            autoexposure_ev: None,
            lab_meter: None,
            prepared_frame: None,
            film_cache: None,
            tile: None,
            pixel_scale: 1.0,
            grain_usm_sums: None,
            prep_applied: false,
            dodge_burn: None,
            input_matrix: None,
            precomputed_light: None,
        };
        // The enlarger illuminant with its dichroic filters, and the preflash.
        pipeline.filter_enlarger();
        pipeline.apply_film_curves_morph();
        pipeline.print_exposure_factor = pipeline.compute_print_exposure_factor();

        tracing::info!(
            method = pipeline.params.settings.rgb_to_raw_method,
            lut_size = pipeline.tc_lut.as_ref().map_or(0, |l| l.size),
            film = pipeline.film.info.stock.as_deref().unwrap_or("unknown"),
            print_exposure_factor = pipeline.print_exposure_factor,
            "pipeline calibrated"
        );
        Ok(pipeline)
    }

    /// Print exposure normalization — mirror Python's
    /// `_compute_exposure_factor_midgray` in
    /// `spektrafilm/runtime/stages/printing.py`. There are two
    /// candidate factors:
    ///   * `factor_midgray`     = 1 / geomean(raw_midgray)
    ///   * `factor_midgray_comp`= 1 / geomean(raw_midgray_with_neg_EV)
    /// and four flag combinations of
    /// `enlarger.normalize_print_exposure` × `enlarger.print_exposure_compensation`.
    ///
    /// With both flags ON (defaults) and no EV compensation,
    /// Python returns `factor_midgray_comp == 1.0`. Rust used to
    /// unconditionally apply `factor_midgray` here, which biased
    /// the print exposure by ~3% on every render and was the root
    /// cause of the residual Python-parity drift in the print stage.
    ///
    /// A gray patch through the film and the enlarger, so it takes
    /// microseconds: [`Self::with_params`] reruns it, and an exposure
    /// change doesn't need a newly calibrated pipeline.
    fn compute_print_exposure_factor(&self) -> f64 {
        let params = &self.params;
        // The simplified pipeline (`Pipeline::new`) has no upsampler and
        // doesn't normalize the print exposure.
        let Some(lut) = &self.tc_lut else {
            return 1.0;
        };
        // Midgray sensor raw for the print-exposure normalization — always in
        // sRGB (Python `_rgb_to_film_raw` default), through the upsampler's
        // TC LUT. `scale` folds the EV compensation for the `_comp` branch.
        let midgray_raw = |scale: f64| -> [f64; 3] {
            enlarger::midgray_raw_hanatos(
                lut,
                &select_illuminant(&self.front_illuminant),
                params.settings.use_cat16,
                scale,
            )
        };

        // Auto exposure lands mid-grey at raw 1 on the real negative, so the
        // reference takes the scale it would apply to the grey card (upstream
        // `_midgray_autoexposure_scale`), which makes up a camera filter's
        // light loss. The compensated reference takes the same scale.
        let raw_midgray = midgray_raw(1.0);
        let autoexposure_scale = if params.camera.auto_exposure {
            let field = [stages::filming::raw_field_value(raw_midgray)];
            stages::filming::measure_field_autoexposure_ev(
                &field,
                1,
                1,
                &params.camera.auto_exposure_method,
                1.0,
            )
            .exp2()
        } else {
            1.0
        };
        let scaled = |raw: [f64; 3]| raw.map(|v| v * autoexposure_scale);

        // Compute midgray spectral density (gray card through full filming path)
        let density_spectral_midgray =
            enlarger::midgray_density_spectral_from_raw(scaled(raw_midgray), &self.film, params);
        let factor_midgray = enlarger::compute_exposure_factor(
            &density_spectral_midgray,
            &self.print_illuminant,
            &self.print_sensitivity,
        );
        // Python builds `density_spectral_midgray_comp` whenever
        // `print_exposure_compensation` is on — even when EV == 0, in
        // which case `rgb_midgray_comp = rgb_midgray * 2^0` and so
        // `factor_midgray_comp == factor_midgray`. We have to mirror
        // that (NOT short-circuit to 1.0) because the
        // `factor_midgray_comp` branch is what gets returned by default.
        let factor_midgray_comp = if !params.enlarger.print_exposure_compensation {
            1.0
        } else if params.camera.exposure_compensation_ev == 0.0 {
            factor_midgray
        } else {
            // Python: `rgb_midgray_comp = rgb_midgray * 2 ** exposure_compensation_ev`.
            let scale = 2.0f64.powf(params.camera.exposure_compensation_ev as f64);
            let density_spectral_midgray_comp = enlarger::midgray_density_spectral_from_raw(
                scaled(midgray_raw(scale)),
                &self.film,
                params,
            );
            enlarger::compute_exposure_factor(
                &density_spectral_midgray_comp,
                &self.print_illuminant,
                &self.print_sensitivity,
            )
        };
        match (
            params.enlarger.normalize_print_exposure,
            params.enlarger.print_exposure_compensation,
        ) {
            (true, true) => factor_midgray_comp,
            (true, false) => factor_midgray,
            (false, true) => factor_midgray_comp / factor_midgray,
            (false, false) => 1.0,
        }
    }

    /// Panics if the params ask for an invalid working size; see
    /// [`Self::try_process_with_backend`].
    pub fn process(&self, image: ImageBuf, backend: &dyn ComputeBackend) -> ImageBuf {
        self.process_with_backend(image, backend).0
    }

    /// Return the backend that actually rendered the image, including a
    /// capacity-triggered CPU fallback, for CLI and native-helper reporting.
    /// Panics if the params ask for an invalid working size; callers that
    /// take sizes from users prepare the image with
    /// [`crate::image_size::prepare`] first, or use the fallible version.
    pub fn process_with_backend<'a>(
        &self,
        image: ImageBuf,
        backend: &'a dyn ComputeBackend,
    ) -> (ImageBuf, &'a str) {
        self.try_process_with_backend(image, backend)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    /// [`Self::process_with_backend`], failing before any allocation at the
    /// working size if the params ask for an invalid one.
    pub fn try_process_with_backend<'a>(
        &self,
        image: ImageBuf,
        backend: &'a dyn ComputeBackend,
    ) -> Result<(ImageBuf, &'a str), SizeError> {
        let (image, used_backend) = self.process_scan(image, backend)?;
        Ok((self.apply_post(image), used_backend))
    }

    /// The post adjustments, last, on the scanned photograph, clipped to
    /// what a display holds first. Vignette is post-crop and applied by the
    /// output callers once the crop is known, never inside the pipeline.
    fn apply_post(&self, mut image: ImageBuf) -> ImageBuf {
        let post = &self.params.post;
        if !post.is_identity() {
            let encoded = self.params.io.output_cctf_encoding;
            clip_to_display(&mut image, encoded);
            crate::post::PostProcess::new(
                post,
                encoded,
                &self.params.io.output_color_space,
            )
            .apply(&mut image);
        }
        image
    }

    /// Everything up to and including the scan, without the post adjustments.
    fn process_scan<'a>(
        &self,
        mut image: ImageBuf,
        backend: &'a dyn ComputeBackend,
    ) -> Result<(ImageBuf, &'a str), SizeError> {
        if let Some(m) = self.input_matrix {
            image.assert_layout();
            spektrafilm_io::apply_wb_image(&mut image, &m);
            return self.clone().with_input_wb_matrix(None).process_scan(image, backend);
        }
        if self.params.workflow.converts_film() {
            return self.process_convert(image, backend);
        }
        let stage_timings = stage_timings_enabled();
        image.assert_layout();
        let t = Instant::now();
        let autoexposure_ev = self.frame_autoexposure_ev(&image);
        print_stage_timing(stage_timings, "autoexposure", t);
        let t = Instant::now();
        let image = self.rescale_working(image)?;
        print_stage_timing(stage_timings, "rescale", t);
        // Every stage after the rescale keeps this size; each output is
        // checked against it.
        let (work_w, work_h) = (image.width, image.height);
        image.assert_layout();
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let mut backend = backend;
        if !backend.is_healthy() {
            tracing::warn!("GPU backend is unhealthy; rendering on CPU");
            backend = &CPU;
        } else if let Err(reason) = backend.image_capacity(image.width, image.height) {
            tracing::warn!(%reason, "GPU capacity exceeded; rendering on CPU");
            backend = &CPU;
        }
        tracing::info!(backend = backend.name(), "pipeline: start");

        // Scanner B&W/slide exposure correction (no-op unless scanner
        // white/black correction is on for a slide or print scan). Computed
        // up front so both the GPU-resident and per-stage paths share it.
        let t = Instant::now();
        let color_ref = crate::color_reference::ColorReference::compute(
            &self.film,
            &self.print,
            &self.params,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
        );
        print_stage_timing(stage_timings, "color_reference", t);

        // GPU fast path: dispatch the whole filming→printing→scanning chain
        // (or filming→scanning when scan_film) as a single GPU command
        // buffer — one upload + one readback total. CUDA and WGSL run the
        // extended resident chain, including camera/scanner lens blur,
        // highlight boost, and enlarger diffusion. Backends that do not
        // implement the resident chain return `None` and fall through.
        if self.tc_lut.is_some() {
            let run = |params: &spektrafilm_gpu::FilmChainParams<'_>| backend.try_run_film_chain(params);
            match self.try_gpu_resident(&image, None, None, false, backend, &color_ref, autoexposure_ev, run) {
                Ok(Some(out)) => {
                    tracing::info!("pipeline: gpu-resident fast path complete");
                    out.assert_size(work_w, work_h);
                    return Ok((self.finish_resident(out, backend), backend.name()));
                }
                Err(reason) => {
                    // Returning None alone would dispatch the individual GPU
                    // stages next and hit the same allocation/binding failure.
                    tracing::warn!(%reason, "GPU effects exceed capacity; rendering on CPU");
                    backend = &CPU;
                }
                Ok(None) => {
                    if !backend.is_healthy() {
                        tracing::warn!("GPU backend lost device during film chain; rendering on CPU");
                        backend = &CPU;
                    }
                }
            }
        }

        let lab_meter_cpu = self.params.lab_scan.active.then(|| self.frame_lab_meter(&image, autoexposure_ev));
        // Compute dodge & burn light mask against the pre-Prep working image
        // before `expose_tiled` consumes it.
        let light = self.light_mask_for(&image);
        let t = Instant::now();
        let phys_size = self.tile.map(|(fw, fh, _, _)| (fw, fh));
        let log_raw = stages::filming::expose_tiled(
            image,
            &self.film,
            &self.params,
            backend,
            self.tc_lut.as_ref(),
            &select_illuminant(&self.front_illuminant),
            color_ref.filming_exposure_correction,
            autoexposure_ev,
            phys_size,
            self.prep_applied,
        );
        print_stage_timing(stage_timings, "filming_expose", t);
        log_raw.assert_size(work_w, work_h);
        dump_if_env("SPEKTRAFILM_DUMP_FILM_LOG_RAW", &log_raw);
        let t = Instant::now();
        let filmed = stages::filming::develop_tiled(
            log_raw,
            &self.film,
            &self.params,
            backend,
            self.tile,
            self.grain_usm_sums,
            self.pixel_scale,
        );
        print_stage_timing(stage_timings, "filming_develop", t);
        filmed.assert_size(work_w, work_h);
        tracing::info!("pipeline: filming complete");
        dump_if_env("SPEKTRAFILM_DUMP_FILM_DENSITY", &filmed);

        let light = light.as_ref().map(|(_, v)| v.as_slice());
        let result = if let Some(meter) = lab_meter_cpu {
            let t = Instant::now();
            let lab_input = if crate::lab_scan::look::FilmKind::of(&self.film).is_positive() {
                stages::scanning::scan_film_linear_rec709(filmed, &self.film, &self.params, backend, &color_ref)
            } else {
                filmed
            };
            let result = crate::lab_scan::process_cpu(
                lab_input,
                self,
                &meter,
                backend,
                &self.output_gamut,
                self.tile,
                light,
            );
            print_stage_timing(stage_timings, "lab_scan", t);
            tracing::info!("pipeline: lab scan complete");
            result
        } else if self.params.io.scan_film {
            let t = Instant::now();
            let result = stages::scanning::scan_tiled(
                filmed,
                &self.film,
                &self.params,
                backend,
                &color_ref,
                &self.output_gamut,
                self.tile,
                light,
                self.pixel_scale,
            );
            print_stage_timing(stage_timings, "scanning", t);
            tracing::info!("pipeline: scanning complete (film scan)");
            result
        } else {
            self.print_and_scan(filmed, backend, &color_ref, light)
        };
        result.assert_size(work_w, work_h);
        Ok((result, backend.name()))
    }

    /// Pass-1 CPU counterpart of `ChainOutput::GrainUsmSums`: runs filming
    /// through grain USM combine on the CPU for a tile and returns the exact
    /// 64-bit fixed-point (scale 2^16) `[Σbefore_rgb, Σafter_rgb]` over `crop`.
    pub fn grain_usm_sums_cpu(
        &self,
        image: ImageBuf,
        crop: (u32, u32, u32, u32),
    ) -> [u64; 6] {
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let color_ref = crate::color_reference::ColorReference::compute(
            &self.film,
            &self.print,
            &self.params,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
        );
        let autoexposure_ev = self.frame_autoexposure_ev(&image);
        let phys_size = self.tile.map(|(fw, fh, _, _)| (fw, fh));
        let (phys_w, phys_h) = phys_size.unwrap_or((image.width, image.height));
        let tile_origin = self.tile.map_or((0, 0, image.width), |(fw, _, ox, oy)| (ox, oy, fw));
        let log_raw = stages::filming::expose_tiled(
            image,
            &self.film,
            &self.params,
            &CPU,
            self.tc_lut.as_ref(),
            &select_illuminant(&self.front_illuminant),
            color_ref.filming_exposure_correction,
            autoexposure_ev,
            phys_size,
            self.prep_applied,
        );
        let density_cmy = stages::filming::develop_pre_grain_tiled(
            log_raw,
            &self.film,
            &self.params,
            &CPU,
            phys_size,
        );
        let pixel_size_um = stages::filming::grain_pixel_size_um(&self.params, phys_w, phys_h);
        spektrafilm_model::grain::grain_usm_sums_tiled(
            &density_cmy,
            pixel_size_um,
            &crate::grain::grain_settings_for_runtime(&self.film, &self.params, self.pixel_scale),
            &crate::grain::grain_curves(&self.film),
            self.film.is_positive(),
            self.params.film_render.grain.monochrome,
            tile_origin,
            crop,
        )
    }

    /// Prints developed film density (`develop`'s scale) and scans the print.
    fn print_and_scan(
        &self,
        filmed: ImageBuf,
        backend: &dyn ComputeBackend,
        color_ref: &crate::color_reference::ColorReference,
        light: Option<&[f32]>,
    ) -> ImageBuf {
        let stage_timings = stage_timings_enabled();
        let (work_w, work_h) = (filmed.width, filmed.height);
        filmed.assert_layout();
        let t = Instant::now();
        let printed = stages::printing::process_with_calibration(
            filmed,
            &self.film,
            &self.print,
            &self.params,
            backend,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
            color_ref.printing_exposure_correction,
            light,
        );
        print_stage_timing(stage_timings, "printing", t);
        printed.assert_size(work_w, work_h);
        tracing::info!("pipeline: printing complete");
        dump_if_env("SPEKTRAFILM_DUMP_PRINT_DENSITY", &printed);
        let t = Instant::now();
        let result = stages::scanning::scan_tiled(
            printed,
            &self.print,
            &self.params,
            backend,
            color_ref,
            &self.output_gamut,
            self.tile,
            None,
            self.pixel_scale,
        );
        print_stage_timing(stage_timings, "scanning", t);
        result.assert_size(work_w, work_h);
        tracing::info!("pipeline: scanning complete");
        result
    }

    /// The convert-film route (upstream's `input > convert-film > print >
    /// scan`): the input is a scan of a real negative, so converting it back
    /// to film density ([`crate::convert`]) replaces filming, and the print
    /// and scan run as for a filmed negative. The print exposure is
    /// calibrated on the film's own mid-grey, as upstream's is. Prep, the
    /// camera and the film's grain, halation and couplers don't apply: the
    /// negative already has them.
    fn process_convert<'a>(
        &self,
        mut image: ImageBuf,
        backend: &'a dyn ComputeBackend,
    ) -> Result<(ImageBuf, &'a str), SizeError> {
        if let Some(m) = self.input_matrix {
            image.assert_layout();
            spektrafilm_io::apply_wb_image(&mut image, &m);
            return self.clone().with_input_wb_matrix(None).process_convert(image, backend);
        }
        let stage_timings = stage_timings_enabled();
        let t = Instant::now();
        image.assert_layout();
        let mut image = self.rescale_working(image)?;
        print_stage_timing(stage_timings, "rescale", t);
        let (work_w, work_h) = (image.width, image.height);
        image.assert_layout();
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let mut backend = backend;
        if !backend.is_healthy() {
            tracing::warn!("GPU backend is unhealthy; rendering on CPU");
            backend = &CPU;
        } else if let Err(reason) = backend.image_capacity(image.width, image.height) {
            tracing::warn!(%reason, "GPU capacity exceeded; rendering on CPU");
            backend = &CPU;
        }
        let color_ref = crate::color_reference::ColorReference::compute(
            &self.film,
            &self.print,
            &self.params,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
        );
        // GPU fast path: convert, print and scan in one command buffer.
        let run = |params: &spektrafilm_gpu::FilmChainParams<'_>| backend.try_run_film_chain(params);
        match self.try_gpu_resident(&image, None, None, false, backend, &color_ref, 0.0, run) {
            Ok(Some(out)) => {
                tracing::info!("pipeline: gpu-resident convert path complete");
                out.assert_size(work_w, work_h);
                return Ok((self.finish_resident(out, backend), backend.name()));
            }
            Err(reason) => {
                tracing::warn!(%reason, "GPU effects exceed capacity; rendering on CPU");
                backend = &CPU;
            }
            Ok(None) => {
                if !backend.is_healthy() {
                    tracing::warn!("GPU backend lost device during convert chain; rendering on CPU");
                    backend = &CPU;
                }
            }
        }
        let t = Instant::now();
        let meter = self.params.lab_scan.active.then(|| self.frame_lab_meter(&image, 0.0));
        let light = self.light_mask_for(&image);
        self.convert_film(&mut image);
        print_stage_timing(stage_timings, "converting", t);
        image.assert_size(work_w, work_h);
        dump_if_env("SPEKTRAFILM_DUMP_FILM_DENSITY", &image);
        tracing::info!("pipeline: converting complete");
        let light = light.as_ref().map(|(_, v)| v.as_slice());
        if let Some(meter) = meter {
            return Ok((
                crate::lab_scan::process_cpu(image, self, &meter, backend, &self.output_gamut, self.tile, light),
                backend.name(),
            ));
        }
        Ok((self.print_and_scan(image, backend, &color_ref, light), backend.name()))
    }

    /// The input (still in its CCTF) read back to film density, in place.
    pub fn convert_film(&self, image: &mut ImageBuf) {
        stages::filming::decode_input_cctf(image, &self.params);
        self.film_converter().convert_image(image);
    }

    /// The converter for these params. A scan light the app doesn't know is
    /// refused when the params are checked; this falls back to upstream's
    /// default light rather than fail mid-render.
    pub fn film_converter(&self) -> crate::convert::FilmConverter {
        crate::convert::FilmConverter::new(&self.film, &self.params).unwrap_or_else(|e| {
            tracing::error!(error = %e, "film converter; using the default scan light");
            let mut params = self.params.clone();
            params.film_render.convert = Default::default();
            crate::convert::FilmConverter::new(&self.film, &params).expect("the default scan light")
        })
    }

    /// Prints and scans film density `cmy` (`develop`'s scale) on the CPU,
    /// without the post adjustments: the convert route's second half, for
    /// the negative's print balance.
    pub fn print_film_density(&self, cmy: ImageBuf) -> ImageBuf {
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let color_ref = crate::color_reference::ColorReference::compute(
            &self.film,
            &self.print,
            &self.params,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
        );
        self.print_and_scan(cmy, &CPU, &color_ref, None)
    }

    /// Films and develops linear scene RGB `image` on the CPU as the
    /// filming route does, without auto exposure: the film density the
    /// scene leaves (`develop`'s scale, as [`Self::convert_film`] reads a
    /// negative back to). For a negative's neutral axis
    /// ([`crate::negative::NeutralAxis`]).
    pub fn film_scene(&self, image: ImageBuf) -> ImageBuf {
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let color_ref = crate::color_reference::ColorReference::compute(
            &self.film,
            &self.print,
            &self.params,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
        );
        let log_raw = stages::filming::expose(
            image,
            &self.film,
            &self.params,
            &CPU,
            self.tc_lut.as_ref(),
            &select_illuminant(&self.front_illuminant),
            color_ref.filming_exposure_correction,
            0.0,
        );
        stages::filming::develop(log_raw, &self.film, &self.params, &CPU)
    }

    /// The CPU chain on a small image, keeping its taps: the film's log10
    /// exposure, the paper's log10 exposure (`None` when the film is
    /// scanned directly), and the scan. For the tone graph
    /// ([`crate::tone_curve`]), so the params should be per-pixel; auto
    /// exposure isn't applied.
    pub fn process_taps(&self, image: ImageBuf) -> (ImageBuf, Option<ImageBuf>, ImageBuf) {
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let backend: &dyn ComputeBackend = &CPU;
        let color_ref = crate::color_reference::ColorReference::compute(
            &self.film,
            &self.print,
            &self.params,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
        );
        let log_film = stages::filming::expose(
            image,
            &self.film,
            &self.params,
            backend,
            self.tc_lut.as_ref(),
            &select_illuminant(&self.front_illuminant),
            color_ref.filming_exposure_correction,
            0.0,
        );
        let filmed = stages::filming::develop(log_film.clone(), &self.film, &self.params, backend);
        if self.params.lab_scan.active {
            let meter = crate::lab_scan::meter::LabMeter::identity();
            let lab_input = if crate::lab_scan::look::FilmKind::of(&self.film).is_positive() {
                stages::scanning::scan_film_linear_rec709(filmed, &self.film, &self.params, backend, &color_ref)
            } else {
                filmed
            };
            let scan = crate::lab_scan::process_cpu(lab_input, self, &meter, backend, &self.output_gamut, None, None);
            return (log_film, None, scan);
        }
        if self.params.io.scan_film {
            let scan = stages::scanning::process(filmed, &self.film, &self.params, backend, &color_ref, &self.output_gamut);
            return (log_film, None, scan);
        }
        let log_paper = stages::printing::expose_calibrated(
            filmed,
            &self.film,
            &self.print,
            &self.params,
            backend,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
            color_ref.printing_exposure_correction,
            None,
        );
        let printed = stages::printing::develop(&log_paper, &self.print, &self.params, backend);
        let scan = stages::scanning::process(printed, &self.print, &self.params, backend, &color_ref, &self.output_gamut);
        (log_film, Some(log_paper), scan)
    }

    /// The film's raw exposure of an auto-exposure metering frame
    /// ([`stages::filming::metering_preview`]) before any exposure scale, and
    /// the auto-exposure EV metered on it (0 with auto exposure off), as
    /// [`Self::autoexposure_ev`] meters it. On the CPU.
    pub fn metering_film_raw(&self, preview: &ImageBuf) -> (ImageBuf, f64) {
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let raw = stages::filming::encoded_rgb_to_film_raw(
            preview,
            &self.params,
            &CPU,
            self.tc_lut.as_ref(),
            &select_illuminant(&self.front_illuminant),
        )
        .unwrap_or_else(|| preview.clone());
        let ev = if self.params.camera.auto_exposure {
            stages::filming::measure_raw_autoexposure_ev(&raw, &self.params.camera.auto_exposure_method, 1.0)
        } else {
            0.0
        };
        (raw, ev)
    }

    /// The film's raw exposure of a metering frame after the whole exposure
    /// and Prep, as the render exposes the film: for the tone graph's
    /// histogram when Prep reshapes the tones (more than its uniform
    /// exposure), so [`Self::metering_film_raw`]'s stops can't simply be
    /// shifted. `autoexposure_ev` is the EV metered before Prep. On the CPU.
    pub fn metering_film_raw_prepared(&self, preview: &ImageBuf, autoexposure_ev: f64) -> Result<ImageBuf, String> {
        static CPU: spektrafilm_gpu::cpu_backend::CpuBackend = spektrafilm_gpu::cpu_backend::CpuBackend;
        let mut rgb = stages::filming::prepare_input(preview.clone(), &self.params, autoexposure_ev)?;
        stages::filming::apply_full_spectrum_image(&mut rgb, &self.params.camera.full_spectrum);
        Ok(stages::filming::rgb_to_film_raw(
            &rgb,
            &self.params,
            &CPU,
            self.tc_lut.as_ref(),
            &select_illuminant(&self.front_illuminant),
        )
        .unwrap_or(rgb))
    }

    /// Run only the GPU-resident path from a borrowed image. This is used by
    /// the live GUI when it has already decided the working resolution, so a
    /// full-resolution preview does not need to deep-clone the loaded image
    /// just to satisfy `process(ImageBuf)`. `None` if the params still ask
    /// for a working size: `process` resizes first.
    pub fn process_resident_borrowed(
        &self,
        image: &ImageBuf,
        backend: &dyn ComputeBackend,
    ) -> Option<ImageBuf> {
        let run = |params: &spektrafilm_gpu::FilmChainParams<'_>| backend.try_run_film_chain(params);
        let out = self.borrowed_resident(image, None, true, backend, run)?;
        let out = self.finish_resident(out, backend);
        Some(self.apply_post(out))
    }

    /// [`Self::process_resident_borrowed`] in two halves around the GPU
    /// readback, for browsers, where it can't block: this submits the chain,
    /// made into `output`, and [`Self::finish_submitted`] finishes it once
    /// `on_mapped` has run. Ask for display output only when
    /// [`Self::display_on_gpu`]. `image_key` names `image`'s pixels
    /// ([`spektrafilm_gpu::FilmChainParams::image_key`]).
    pub fn submit_resident(
        &self,
        image: &ImageBuf,
        image_key: Option<u64>,
        backend: &dyn ComputeBackend,
        output: spektrafilm_gpu::ChainOutput,
        on_mapped: Box<dyn FnOnce() + Send>,
    ) -> Option<Box<dyn spektrafilm_gpu::PendingFilmChain>> {
        let submit =
            |params: &spektrafilm_gpu::FilmChainParams<'_>| backend.submit_film_chain(params, output, on_mapped);
        self.borrowed_resident(image, image_key, false, backend, submit)
    }

    /// The finished chain: a scan finished as `process_resident_borrowed`
    /// finishes it, display output as it is.
    pub fn finish_submitted(
        &self,
        pending: Box<dyn spektrafilm_gpu::PendingFilmChain>,
        backend: &dyn ComputeBackend,
    ) -> spektrafilm_gpu::ChainResult {
        match pending.finish() {
            spektrafilm_gpu::ChainResult::Scan(out) => {
                spektrafilm_gpu::ChainResult::Scan(self.apply_post(self.finish_resident(out, backend)))
            }
            display => display,
        }
    }

    /// Fallible version of [`Self::finish_submitted`]: returns `Err` when the
    /// GPU device is lost or readback times out, letting callers fall back.
    pub fn try_finish_submitted(
        &self,
        pending: Box<dyn spektrafilm_gpu::PendingFilmChain>,
        backend: &dyn ComputeBackend,
    ) -> Result<spektrafilm_gpu::ChainResult, String> {
        match pending.try_finish()? {
            spektrafilm_gpu::ChainResult::Scan(out) => Ok(spektrafilm_gpu::ChainResult::Scan(
                self.apply_post(self.finish_resident(out, backend)),
            )),
            display => Ok(display),
        }
    }

    /// Whether the resident chain's display output
    /// ([`spektrafilm_gpu::ChainOutput::Rgba8`], with [`Self::display_post`])
    /// is what `preview::display_rgba` makes of the finished, post-adjusted
    /// scan: an sRGB output, encoded on the GPU if at all.
    pub fn display_on_gpu(&self, backend: &dyn ComputeBackend) -> bool {
        let output = spektrafilm_math::colorspace::RgbColourspace::output(&self.params.io.output_color_space);
        backend.resident_chain_applies_post_scan()
            && output.name == spektrafilm_math::colorspace::SRGB.name
            && (!self.params.io.output_cctf_encoding || self.gpu_encodes_output())
    }

    /// The post adjustments for the GPU display pass, as [`Self::apply_post`]
    /// makes them; none when they change nothing.
    pub fn display_post(&self) -> Option<spektrafilm_gpu::DisplayPost> {
        let post = &self.params.post;
        (!post.is_identity()).then(|| {
            crate::post::PostProcess::new(post, self.params.io.output_cctf_encoding, &self.params.io.output_color_space)
                .display()
        })
    }

    fn borrowed_resident<T>(
        &self,
        image: &ImageBuf,
        image_key: Option<u64>,
        film_cache: bool,
        backend: &dyn ComputeBackend,
        run: impl FnOnce(&spektrafilm_gpu::FilmChainParams<'_>) -> Option<T>,
    ) -> Option<T> {
        let converting = self.params.workflow.converts_film();
        if !converting {
            self.tc_lut.as_ref()?;
        }
        let io = &self.params.io;
        if io.photo_long_side_px.is_some() || (io.upscale_factor - 1.0).abs() >= 1e-6 {
            return None;
        }
        backend.image_capacity(image.width, image.height).ok()?;
        tracing::info!(
            backend = backend.name(),
            "pipeline: borrowed resident start"
        );
        let color_ref = crate::color_reference::ColorReference::compute(
            &self.film,
            &self.print,
            &self.params,
            &self.print_illuminant,
            self.print_exposure_factor,
            self.preflash_raw,
        );
        // A scanned negative isn't filmed, so nothing meters it.
        let autoexposure_ev = if converting { 0.0 } else { self.frame_autoexposure_ev(image) };
        self.try_gpu_resident(image, self.input_matrix, image_key, film_cache, backend, &color_ref, autoexposure_ev, run).ok()?
    }

    /// Resize the working image to the requested size, mirroring Python's
    /// `ResizingService.crop_and_rescale`: Image Size's Longest side, for the
    /// full frame since the pipeline doesn't know the crop, or the legacy
    /// `io.upscale_factor`. No-op at Original. Lets callers trade resolution
    /// for speed, or enlarge so grain and halation form at the larger size.
    fn rescale_working(&self, image: ImageBuf) -> Result<ImageBuf, SizeError> {
        let mut params = self.params.clone();
        Ok(crate::image_size::prepare(image, &mut params, None)?.0)
    }

    /// Try the GPU-resident fast path. Builds all the per-stage data and
    /// hands it to the backend's `try_run_film_chain`. The output is linear RGB,
    /// unclipped, unless the backend applies the post-scan pass; see
    /// `finish_resident`.
    #[allow(clippy::too_many_arguments)]
    fn try_gpu_resident<T>(
        &self,
        image: &ImageBuf,
        input_matrix: Option<[[f64; 3]; 3]>,
        image_key: Option<u64>,
        film_cache: bool,
        backend: &dyn ComputeBackend,
        color_ref: &crate::color_reference::ColorReference,
        autoexposure_ev: f64,
        run: impl FnOnce(&spektrafilm_gpu::FilmChainParams<'_>) -> Option<T>,
    ) -> Result<Option<T>, String> {
        // The convert-film route (a scanned negative): the convert pass
        // replaces the film side, which Prep, the camera and the film's
        // effects belong to, and the film is printed.
        let converting = self.params.workflow.converts_film();
        let film_effects = !converting;
        let lab_scan_active = self.params.lab_scan.active;
        let slide_lab = lab_scan_active && crate::lab_scan::look::FilmKind::of(&self.film).is_positive();
        let scan_film = self.params.io.scan_film && !converting && !lab_scan_active;
        let owned_lab_scan = lab_scan_active.then(|| {
            let meter = self.frame_lab_meter(image, autoexposure_ev);
            crate::lab_scan::OwnedLabScanGpu::build(self, &meter, image.width, image.height, self.tile)
        });
        // The front pass expects linear RGB. Decoded pixels aren't the
        // caller's, so they have no key.
        let decoded;
        let prepared;
        // Exposure-only Prep is a uniform gain: it joins the exposure scale
        // below (float rounding from the CPU's per-pixel multiply, approved
        // for the GPU path), so the upload keeps its source key.
        let fold_prep_exposure = !self.prep_applied && film_effects && self.params.prep.is_exposure_only();
        let prep_active = !self.prep_applied && film_effects && !self.params.prep.is_identity() && !fold_prep_exposure;
        // Other Prep changes the upload, including through its whole-frame spatial base.
        // A source-image cache key cannot identify these newly prepared pixels;
        // a kept prepared frame has its own, so a Lab edit doesn't upload it again.
        let pre_prep_image = image;
        let mut image_key = image_key.filter(|_| !self.params.io.input_cctf_decoding && !prep_active && !self.prep_applied && input_matrix.is_none());
        let mut gpu_input_matrix = input_matrix;
        let image = if prep_active {
            let key = crate::prep::PreparedKey::new(image, &self.params, autoexposure_ev, input_matrix);
            let cached = self.prepared_frame.as_ref().and_then(|frame| frame.take(&key));
            let upload = cached.as_ref().map(|(_, upload)| *upload);
            prepared = match cached {
                Some((image, _)) => image,
                None => std::sync::Arc::new(stages::filming::prepare_input_from(image, &self.params, autoexposure_ev, input_matrix)?),
            };
            if let Some(frame) = &self.prepared_frame {
                image_key = Some(frame.put(key, prepared.clone(), upload));
            }
            gpu_input_matrix = None;
            &*prepared
        } else if !self.prep_applied && self.params.io.input_cctf_decoding {
            let mut d = match input_matrix {
                Some(m) => spektrafilm_io::applied_wb_image(image, &m),
                None => image.clone(),
            };
            stages::filming::decode_input_cctf(&mut d, &self.params);
            decoded = d;
            gpu_input_matrix = None;
            &decoded
        } else {
            image
        };
        if !prep_active && let Some(frame) = &self.prepared_frame {
            frame.clear(); // neutral Prep needs no copy of the frame
        }
        // The uploaded pixels' name for the film-side cache: the caller's
        // frame, then what made `image` of it (as `PreparedKey`, and more).
        let film_cache = self.film_cache.filter(|_| film_cache).map(|(slot, frame)| {
            let mut name = frame.to_le_bytes().to_vec();
            name.push(self.params.io.input_cctf_decoding as u8);
            name.extend(self.params.io.input_color_space.as_bytes());
            name.push(0);
            if let Some(m) = input_matrix {
                name.push(1);
                for row in m {
                    for v in row {
                        name.extend(v.to_bits().to_le_bytes());
                    }
                }
            } else {
                name.push(0);
            }
            if prep_active {
                name.extend(autoexposure_ev.to_bits().to_le_bytes());
                name.extend(self.params.camera.exposure_compensation_ev.to_bits().to_le_bytes());
                name.extend(format!("{:?}", self.params.prep).as_bytes());
            }
            spektrafilm_gpu::FilmCacheSlot { slot, image: name }
        });
        // Bake the exposure scale (auto-exposure × manual EV compensation ×
        // an exposure-only Prep)
        // into the front-pass matrix. The upsampler is homogeneous in the
        // input RGB, so scaling the matrix is
        // equivalent to scaling the input — saves a separate "scale" compute
        // pass at the head of the chain. The auto exposure is metered on the
        // CPU, on the ≤256 px metering frame, by the caller.
        let mut exposure_scale_f64 = 1.0f64;
        if !prep_active && !self.prep_applied {
            if autoexposure_ev != 0.0 {
                exposure_scale_f64 *= autoexposure_ev.exp2();
            }
            if self.params.camera.exposure_compensation_ev != 0.0 {
                exposure_scale_f64 *= 2.0f64.powf(self.params.camera.exposure_compensation_ev as f64);
            }
            if fold_prep_exposure {
                exposure_scale_f64 *= (self.params.prep.exposure_ev as f64).exp2();
            }
        }
        // B&W/slide filming exposure correction is a linear scale on the raw
        // film exposure (CPU: `raw *= factor` before log10). Since the
        // upsampler is homogeneous in the input RGB, folding it into the
        // exposure scale is equivalent. 1.0 (no-op) on every path except a
        // corrected slide scan.
        exposure_scale_f64 *= color_ref.filming_exposure_correction;
        let fold_exposure = |m: &mut [[f64; 3]; 3]| {
            if (exposure_scale_f64 - 1.0).abs() > 1e-9 {
                for row in m.iter_mut() {
                    for v in row.iter_mut() {
                        *v *= exposure_scale_f64;
                    }
                }
            }
        };

        // Front pass: TC LUT lookup, with the same exposure fold as the CPU
        // `expose` dispatch; or the film converter.
        let front = if converting {
            spektrafilm_gpu::FrontPass::ConvertFilm(self.film_converter().gpu_params())
        } else {
            let Some(tc_lut) = self.tc_lut.as_ref() else { return Ok(None) };
            let ref_illuminant = select_illuminant(&self.front_illuminant);
            let mut rgb_to_adapted = spektrafilm_math::spectral::build_rgb_to_adapted_xyz(
                &self.params.io.input_color_space,
                &ref_illuminant,
                self.params.settings.use_cat16,
            );
            fold_exposure(&mut rgb_to_adapted);
            spektrafilm_gpu::FrontPass::Hanatos2025 {
                tc_lut,
                rgb_to_adapted_xyz: rgb_to_adapted,
                guard: self.params.settings.spectral_boundary == crate::params::SpectralBoundary::Guard,
            }
        };

        // Film density curves: normalized (filming.develop subtracts nanmin).
        let film_log_exp = self.film.log_exposure_f64();
        let film_curves = self.film.density_curves_f64();
        let film_curves_norm =
            spektrafilm_model::density_curves::normalize_density_curves_f64(&film_curves);
        let film_channel_density: Vec<[f64; 3]> = self
            .film
            .data
            .channel_density
            .iter()
            .map(|r| {
                [
                    r.first().copied().unwrap_or(0.0),
                    r.get(1).copied().unwrap_or(0.0),
                    r.get(2).copied().unwrap_or(0.0),
                ]
            })
            .collect();
        let film_base_density = crate::bases::film_base_density(&self.film, &self.params);

        // Print sensitivity (10**log_sensitivity, NaN→0).
        let print_sens: Vec<[f64; 3]> = self
            .print
            .log_sensitivity_f64()
            .iter()
            .map(|row| {
                let mut o = [0.0; 3];
                for c in 0..3 {
                    let v = 10f64.powf(row[c]);
                    o[c] = if v.is_nan() { 0.0 } else { v };
                }
                o
            })
            .collect();
        let print_log_exp = self.print.log_exposure_f64();
        // Print density curves: model-evaluated at gamma 1 whenever the
        // profile carries a fitted `density_curves_model` (identity when the
        // morph is inactive, morphed when active — matching the CPU
        // `develop_print_morph` path); stored RAW curves only for model-less
        // profiles. Computed once on CPU here so
        // the resident print density pass needs no shader change.
        let morph = &self.params.print_render.density_curves_morph;
        let print_curves = match self.print.data.density_curves_model.as_ref() {
            Some(model) => match crate::print_morph::morph_density_curves(
                &print_log_exp,
                model,
                morph,
                self.print.is_positive(),
            ) {
                Ok(curves) => curves,
                Err(e) => {
                    tracing::error!(error = %e, "print-curve model eval failed; using stored curves");
                    self.print.density_curves_f64()
                }
            },
            None => self.print.density_curves_f64(),
        };
        let print_channel_density: Vec<[f64; 3]> = self
            .print
            .data
            .channel_density
            .iter()
            .map(|r| {
                [
                    r.first().copied().unwrap_or(0.0),
                    r.get(1).copied().unwrap_or(0.0),
                    r.get(2).copied().unwrap_or(0.0),
                ]
            })
            .collect();
        let print_base_density = crate::bases::print_base_density(&self.print, &self.params);

        // Scanning: viewing illuminant + normalization + combined XYZ→RGB
        // matrix. For scan_film we scan the developed film directly, so the
        // viewing illuminant and dye-density wavelength count come from the
        // film, not the print (mirrors the CPU scanning stage, which is
        // handed `self.film` as its profile when scan_film).
        let scan_profile = if scan_film || slide_lab {
            &self.film
        } else {
            &self.print
        };
        // The illuminant, normalization and white come from the f64 tables, as
        // in the CPU scan; the GPU rounds them, and the CMFs, to f32 once.
        let viewing_illu =
            select_illuminant_f64(&scan_profile.info.viewing_illuminant)
                .into_owned();
        let n_wl = if scan_film || slide_lab {
            film_channel_density.len()
        } else {
            print_channel_density.len()
        }
        .min(viewing_illu.len())
        .min(spektrafilm_math::spectral::N_WAVELENGTHS);
        let (scan_norm, viewing_white) =
            stages::scanning::scan_normalization_and_white(&viewing_illu, n_wl);
        // Slides entering lab_scan need colorimetric linear Rec.709 (sRGB
        // primaries, D65); `lab_scan.wgsl` handles conversion to the final
        // output colour space after applying the scanner look.
        let output = if slide_lab {
            spektrafilm_math::colorspace::RgbColourspace::output("sRGB")
        } else {
            spektrafilm_math::colorspace::RgbColourspace::output(
                &self.params.io.output_color_space,
            )
        };
        let adapt = stages::scanning::output_adaptation(
            viewing_white,
            output,
            self.params.settings.output_adaptation,
        );
        let base_xyz_to_rgb = output.xyz_to_rgb;
        let mut scan_xyz_to_rgb = [[0.0f64; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                scan_xyz_to_rgb[i][j] = base_xyz_to_rgb[i][0] * adapt[0][j]
                    + base_xyz_to_rgb[i][1] * adapt[1][j]
                    + base_xyz_to_rgb[i][2] * adapt[2][j];
            }
        }

        let (phys_w, phys_h) = self.tile.map_or((image.width, image.height), |(fw, fh, _, _)| (fw, fh));
        let pix_um = stages::filming::pixel_size_um(
            self.params.camera.film_format_mm,
            phys_w,
            phys_h,
        );

        // print_exposure_factor × print_exposure, with the B&W printing
        // exposure correction folded in (CPU applies it as a further raw
        // multiply; print_spectral applies the whole product as one
        // normalization). 1.0 except on a corrected print scan.
        let print_exposure_scale =
            self.params.enlarger.print_exposure as f64 * color_ref.printing_exposure_correction;
        let print_norm_factor = self.print_exposure_factor * print_exposure_scale;

        // Halation in the resident chain — only built when the halation
        // stage is active. Mirrors `apply_halation_um` channel for channel:
        // the µm sizes are converted to pixels in f64 and clamped like the CPU.
        let halation = if film_effects && self.params.film_render.halation.active {
            let pix_um = stages::filming::pixel_size_um(
                self.params.camera.film_format_mm,
                phys_w,
                phys_h,
            ) as f64;
            let h = &self.params.film_render.halation;
            let px = |um: [f64; 3], scale: f64| um.map(|v| (v * scale / pix_um).max(1e-6) as f32);
            Some(spektrafilm_gpu::HalationGpuParams {
                scatter_amount: h.scatter_amount as f32,
                scatter_core_px: px(h.scatter_core_um, h.scatter_spatial_scale),
                scatter_tail_px: px(h.scatter_tail_um, h.scatter_spatial_scale),
                scatter_tail_weight: h.scatter_tail_weight.map(|v| v as f32),
                halation_amount: h.halation_amount as f32,
                halation_a_tot: h.strength().map(|v| (v * h.halation_amount) as f32),
                halation_first_sigma_px: h
                    .first_sigma_um()
                    .map(|v| v * h.halation_spatial_scale / pix_um),
                halation_n_bounces: h.halation_n_bounces,
                halation_bounce_decay: h.halation_bounce_decay as f32,
                halation_renormalize: h.halation_renormalize,
            })
        } else {
            None
        };

        // DIR couplers in the resident chain. Mirrors CPU
        // `apply_density_correction`: the same `DirCouplersModel` (scaled
        // matrix, Langmuir terms, "density curves before DIR") as the CPU
        // develop. The shaders saturate the donor before the matmul and the
        // receiver after the diffusion, then re-interpolate these curves
        // against `log_raw - correction`.
        // Held in this binding so `&model.density_curves_0` outlives the
        // backend call.
        let dir_inputs = (film_effects && self.params.film_render.dir_couplers.active).then(|| {
            let pix_um = stages::filming::pixel_size_um(
                self.params.camera.film_format_mm,
                phys_w,
                phys_h,
            );
            let dir = &self.params.film_render.dir_couplers;
            let model = stages::filming::dir_couplers_model(
                dir,
                &film_curves_norm,
                &film_log_exp,
                self.film.is_positive(),
            );
            (model, pix_um, dir)
        });
        let dir_couplers = dir_inputs.as_ref().map(|(model, pix_um, dir)| {
            // GPU shader path is f32 — narrow at the boundary.
            let langmuir =
                |l: &spektrafilm_model::couplers::Langmuir| spektrafilm_gpu::LangmuirGpuParams {
                    k: l.k.map(|v| v as f32),
                    x_ref: l.x_ref.map(|v| v as f32),
                    saturating: l.k.map(f64::is_finite),
                };
            spektrafilm_gpu::DirCouplersGpuParams {
                couplers_matrix_scaled: model.matrix.map(|row| row.map(|v| v as f32)),
                density_max: model.density_max.map(|v| v as f32),
                is_positive: model.positive,
                donor: model.donor.as_ref().map(langmuir),
                receiver: model.receiver.as_ref().map(langmuir),
                diffusion_size_px: (dir.diffusion_size_um / *pix_um as f64) as f32,
                diffusion_tail_px: (dir.diffusion_tail_um / *pix_um as f64) as f32,
                diffusion_tail_weight: dir.diffusion_tail_weight as f32,
                density_curves_0: &model.density_curves_0,
                log_exposure: &film_log_exp,
            }
        });

        // Grain in the resident chain — the same multilayer model, inputs and
        // exact Poisson/binomial algorithms as `apply_grain`; only the random
        // stream differs.
        let grain = (film_effects && crate::grain::grain_active(&self.params)).then(|| {
            let mut gp = spektrafilm_model::grain::gpu_params(
                &crate::grain::grain_curves(&self.film),
                &crate::grain::grain_settings_for_runtime(&self.film, &self.params, self.pixel_scale),
                stages::filming::grain_pixel_size_um(&self.params, phys_w, phys_h),
                self.film.is_positive(),
                self.params.film_render.grain.monochrome,
            );
            gp.mult_usm_sums_override = self.grain_usm_sums;
            gp
        });

        // Glare in the resident chain — applied after scan_spectral on the
        // final RGB buffer. Mirrors the CPU lognormal + blur + add. The CPU
        // scanning stage reads `film_render.glare` on the scan_film path and
        // `print_render.glare` on the print path — follow the same choice.
        let glare_params = if scan_film {
            &self.params.film_render.glare
        } else {
            &self.params.print_render.glare
        };
        let glare = if !lab_scan_active && glare_params.active && glare_params.percent > 0.0 {
            let g = glare_params;
            // LogNormal parameters (same derivation as `compute_random_glare_amount`).
            let m = g.percent as f64;
            let (roughness, blur) = stages::scanning::glare_px(g, &self.params.scanner, self.pixel_scale);
            let s = (roughness * g.percent) as f64;
            let sigma2 = (1.0 + (s * s) / (m * m)).ln();
            let sigma = sigma2.sqrt();
            let mu = m.ln() - sigma2 / 2.0;
            // glare_rgb_offset = (XYZ→RGB) · illuminant_xyz / 100.
            let mut illu_xyz = [0.0f64; 3];
            for i in 0..n_wl {
                illu_xyz[0] += viewing_illu[i] * spektrafilm_math::spectral::CMF_X_F64[i];
                illu_xyz[1] += viewing_illu[i] * spektrafilm_math::spectral::CMF_Y_F64[i];
                illu_xyz[2] += viewing_illu[i] * spektrafilm_math::spectral::CMF_Z_F64[i];
            }
            for c in 0..3 {
                illu_xyz[c] /= scan_norm;
            }
            let mut offset_rgb = [0.0f32; 3];
            for i in 0..3 {
                let v = scan_xyz_to_rgb[i][0] * illu_xyz[0]
                    + scan_xyz_to_rgb[i][1] * illu_xyz[1]
                    + scan_xyz_to_rgb[i][2] * illu_xyz[2];
                offset_rgb[i] = (v / 100.0) as f32;
            }
            Some(spektrafilm_gpu::GlareGpuParams {
                mu: mu as f32,
                sigma: sigma as f32,
                blur_px: blur,
                base_seed: 42,
                rgb_offset: offset_rgb,
            })
        } else {
            None
        };

        // Unsharp mask: scanner.unsharp_mask = [sigma, amount].
        let [usm_sigma, usm_amount] = self.params.scanner.unsharp_mask;
        let unsharp = if usm_sigma > 0.0 && usm_amount > 0.0 {
            Some(spektrafilm_gpu::UnsharpGpuParams {
                sigma_px: stages::scanning::sigma_px(usm_sigma, self.pixel_scale),
                amount: usm_amount,
            })
        } else {
            None
        };

        let camera_lens_blur_um = stages::filming::effective_camera_lens_blur_um(&self.params.camera);
        let camera_lens_blur_px = if film_effects && camera_lens_blur_um > 0.0 {
            Some(camera_lens_blur_um / pix_um)
        } else {
            None
        };

        let full_spectrum = if film_effects {
            let fs = &self.params.camera.full_spectrum;
            stages::filming::full_spectrum_optics(fs).map(|optics| {
                let mode = match spektrafilm_math::full_spectrum::FullSpectrumSource::from_str_lossy(&fs.source) {
                    spektrafilm_math::full_spectrum::FullSpectrumSource::FullSpectrumRaw => 0,
                    spektrafilm_math::full_spectrum::FullSpectrumSource::EstimatedRgb => 1,
                };
                spektrafilm_gpu::FullSpectrumGpuParams {
                    mode,
                    mat3x3: optics.mat3x3,
                    mat3x5: optics.mat3x5,
                    wood_effect: fs.wood_effect,
                    sky_ir_darkening: fs.sky_ir_darkening,
                    uv_melanin_contrast: fs.uv_melanin_contrast,
                }
            })
        } else {
            None
        };

        let scanner_lens_blur_px = if self.params.scanner.lens_blur > 0.0 {
            Some(stages::scanning::sigma_px(self.params.scanner.lens_blur, self.pixel_scale))
        } else {
            None
        };

        let hboost = &self.params.film_render.halation;
        let highlight_boost = if film_effects && hboost.boost_ev != 0.0 {
            Some(spektrafilm_gpu::HighlightBoostGpuParams {
                boost_ev: hboost.boost_ev as f32,
                boost_range: hboost.boost_range as f32,
                protect_ev: hboost.protect_ev as f32,
            })
        } else {
            None
        };

        // Camera diffusion filter plan (downsampled sum-of-Gaussians) for the
        // resident chain. `None` when the filter is a no-op.
        let diffusion = if film_effects && self.params.camera.diffusion_filter.active {
            spektrafilm_model::diffusion::diffusion_gpu_plan(
                &self.params.camera.diffusion_filter.to_model(),
                pix_um as f64,
                image.width,
                image.height,
            )
        } else {
            None
        };

        let enlarger_diffusion =
            if !scan_film && !lab_scan_active && self.params.enlarger.diffusion_filter.active {
                spektrafilm_model::diffusion::diffusion_gpu_plan(
                    &self.params.enlarger.diffusion_filter.to_model(),
                    pix_um as f64,
                    image.width,
                    image.height,
                )
            } else {
                None
            };

        // Dodging and burning: the chain prints exactly when the pipeline
        // does (`Self::prints`), so it knows which light this is.
        let light = self.light_mask_for(pre_prep_image);
        debug_assert!(light.as_ref().is_none_or(|(l, _)| (*l == crate::dodge_burn::Light::Print) == !(scan_film || lab_scan_active)));
        let params = spektrafilm_gpu::FilmChainParams {
            image,
            input_matrix: gpu_input_matrix,
            image_key,
            film_cache,
            tile_origin: self.tile.map(|(fw, _, ox, oy)| (ox, oy, fw)),
            front,
            film_log_exposure: &film_log_exp,
            film_density_curves_normalized: &film_curves_norm,
            film_channel_density: &film_channel_density,
            film_base_density: &film_base_density,
            print_illuminant: &self.print_illuminant,
            print_sensitivity: &print_sens,
            print_normalization_factor: print_norm_factor,
            print_log_exposure: &print_log_exp,
            print_density_curves: &print_curves,
            print_channel_density: &print_channel_density,
            print_base_density: &print_base_density,
            preflash: self.preflash_raw,
            viewing_illuminant: &viewing_illu,
            scan_normalization: scan_norm,
            scan_xyz_to_rgb: &scan_xyz_to_rgb,
            bw_xyz_remap: if lab_scan_active { None } else { color_ref.xyz_remap() },
            scan_film,
            lab_scan: owned_lab_scan.as_ref().map(|l| l.as_gpu()),
            halation,
            dir_couplers,
            grain,
            glare,
            gamut: self.output_gamut.gpu_params(),
            unsharp,
            chroma_denoise: stages::scanning::chroma_denoise_params(&self.params, phys_w, phys_h),
            camera_lens_blur_px,
            scanner_lens_blur_px,
            full_spectrum,
            highlight_boost,
            diffusion,
            enlarger_diffusion,
            print_exposure_scale,
            light_mask: light.as_ref().map(|(_, v)| v.as_slice()),
            // The GPU post-scan passes only know the sRGB curve; other
            // curves are encoded on the CPU (`gpu_encodes_output`).
            output_cctf_encoding: self.params.io.output_cctf_encoding && self.gpu_encodes_output(),
            output_encode_matrix: spektrafilm_math::colorspace::RgbColourspace::output(
                &self.params.io.output_color_space,
            )
            .rgb_to_rgb_self,
        };
        backend.film_chain_capacity(&params)?;
        Ok(run(&params))
    }

    /// After the GPU fast path returns linear RGB, apply the encoding the CPU
    /// scan ends with (Python's near-identity `RGB_to_RGB`, then the output
    /// space's curve), unclipped like it.
    fn apply_post_scan(&self, mut rgb: ImageBuf) -> ImageBuf {
        if self.params.io.output_cctf_encoding {
            stages::scanning::encode_output(&mut rgb, &self.params.io.output_color_space);
        }
        rgb
    }

    /// Whether a GPU chain that applies the post-scan pass also encodes the
    /// output: its shaders implement only the sRGB curve.
    fn gpu_encodes_output(&self) -> bool {
        spektrafilm_math::colorspace::RgbColourspace::output(&self.params.io.output_color_space)
            .cctf
            .is_srgb()
    }

    /// The resident chain's output, finished: encoded on the CPU when the
    /// backend left the post-scan pass to us or couldn't encode this curve.
    fn finish_resident(&self, rgb: ImageBuf, backend: &dyn ComputeBackend) -> ImageBuf {
        if !backend.resident_chain_applies_post_scan()
            || (self.params.io.output_cctf_encoding && !self.gpu_encodes_output())
        {
            self.apply_post_scan(rgb)
        } else {
            rgb
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spektrafilm_math::precision::srgb_encode;

    /// Clipping the encoded scan gives what clipping before encoding gave,
    /// bit for bit, so integer exports don't change with the unclipped scan.
    #[test]
    fn display_clip_of_encoded_matches_clipping_before_encoding() {
        let values = [-0.3, -1e-7, 0.0, 1e-4, 0.0031308, 0.5, 0.99999, 1.0, 1.0000001, 1.5, 40.0];
        let data = values.iter().flat_map(|&v| [from_f64(v); 3]).collect();
        let image = ImageBuf::from_data(values.len() as u32, 1, data);
        let before: Vec<Scalar> = image
            .data
            .iter()
            .map(|&v| srgb_encode(v.clamp(from_f64(0.0), from_f64(1.0))))
            .collect();
        let mut encoded = image.clone();
        encoded.data.iter_mut().for_each(|v| *v = srgb_encode(*v));
        clip_to_display(&mut encoded, true);
        assert_eq!(encoded.data, before);
        let mut linear = image.clone();
        clip_to_display(&mut linear, false);
        assert!(linear.data.iter().zip(&image.data).all(|(c, v)| *c == v.clamp(from_f64(0.0), from_f64(1.0))));
    }
}
