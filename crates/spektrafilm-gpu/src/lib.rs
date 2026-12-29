pub mod chroma_denoise;
pub mod cpu_backend;
#[cfg(feature = "cuda-backend")]
pub mod cuda_backend;
#[cfg(feature = "wgpu-backend")]
pub mod wgpu_backend;
#[cfg(feature = "wgpu-backend")]
mod pipeline_cache;
#[cfg(all(feature = "wgpu-backend", any(target_os = "windows", target_os = "linux", target_os = "android", target_arch = "wasm32", test)))]
mod capacity;

use spektrafilm_math::image::ImageBuf;
use std::sync::Arc;

/// `Send + Sync`, except in browsers: there WebGPU objects belong to the
/// thread that made them, so a backend stays on one thread (wgpu's
/// `WasmNotSendSync`).
#[cfg(not(target_arch = "wasm32"))]
pub trait MaybeSendSync: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> MaybeSendSync for T {}
#[cfg(target_arch = "wasm32")]
pub trait MaybeSendSync {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> MaybeSendSync for T {}

/// Compute backend abstraction. Each method corresponds to a GPU-friendly
/// operation in the film simulation pipeline.
///
/// Default implementations fall back to CPU. GPU backends override the
/// spectral methods for massive speedups.
pub trait ComputeBackend: MaybeSendSync {
    /// Reject work before allocating GPU images. The pipeline routes the
    /// entire render through CpuBackend on rejection, including stage paths.
    fn image_capacity(&self, _width: u32, _height: u32) -> Result<(), String> {
        Ok(())
    }

    /// Additional resident-chain allocations (for example padded FFT grids).
    fn film_chain_capacity(&self, params: &FilmChainParams<'_>) -> Result<(), String> {
        self.image_capacity(params.image.width, params.image.height)
    }

    fn colorspace_convert(&self, img: &ImageBuf, matrix: &[[f32; 3]; 3]) -> ImageBuf;
    fn cctf_encode_srgb(&self, img: &ImageBuf) -> ImageBuf;
    fn cctf_decode_srgb(&self, img: &ImageBuf) -> ImageBuf;
    fn gaussian_blur(&self, img: &ImageBuf, sigma: f32) -> ImageBuf;

    /// Allow backends to reuse an image when the caller no longer needs it.
    fn gaussian_blur_owned(&self, img: ImageBuf, sigma: f32) -> ImageBuf {
        self.gaussian_blur(&img, sigma)
    }

    /// Blur `img` with each of `sigmas`, returning one image per sigma.
    /// GPU backends fuse the work into a single command buffer (one upload,
    /// one submit, one readback) — much cheaper than N independent
    /// `gaussian_blur` calls when N > 1. Default implementation calls the
    /// per-sigma kernel in a loop.
    fn gaussian_blur_multi(&self, img: &ImageBuf, sigmas: &[f32]) -> Vec<ImageBuf> {
        sigmas.iter().map(|&s| self.gaussian_blur(img, s)).collect()
    }
    fn table_lookup(&self, img: &ImageBuf, table_x: &[f32], table_y: &[[f32; 3]]) -> ImageBuf;
    fn lut3d_interp(&self, img: &ImageBuf, lut: &Lut3D) -> ImageBuf;

    /// Spectral scanning: density CMY → RGB via spectral integration.
    /// GPU backends override this with a compute shader.
    ///
    /// The `cat` and `xyz_to_rgb` matrices are kept separate so the CPU
    /// path can apply them as two sequential matmuls (matching Python's
    /// `colour.XYZ_to_RGB` step-by-step). Pre-combining loses ~1 ULP per
    /// output channel which compounds to ~5e-6 of drift in the bare
    /// chain. GPU may collapse for performance.
    fn scan_spectral(
        &self,
        density_cmy: &ImageBuf,
        channel_density: &[[f64; 3]],
        base_density: &[f64],
        illuminant: &[f64],
        normalization: f64,
        cat: &[[f64; 3]; 3],
        xyz_to_rgb: &[[f64; 3]; 3],
    ) -> ImageBuf {
        cpu_backend::scan_spectral_cpu(
            density_cmy,
            channel_density,
            base_density,
            illuminant,
            normalization,
            cat,
            xyz_to_rgb,
        )
    }

    /// Spectral printing: film density CMY → print log-exposure via spectral integration.
    /// GPU backends override this with a compute shader.
    fn print_spectral(
        &self,
        density_cmy: &ImageBuf,
        channel_density: &[[f64; 3]],
        base_density: &[f64],
        illuminant: &[f64],
        sensitivity: &[[f64; 3]],
        normalization_factor: f64,
        preflash: [f64; 3],
    ) -> ImageBuf {
        cpu_backend::print_spectral_cpu(
            density_cmy,
            channel_density,
            base_density,
            illuminant,
            sensitivity,
            normalization_factor,
            preflash,
        )
    }

    /// Hanatos2025 RGB → film raw exposure (the per-pixel bicubic LUT lookup).
    ///
    /// CPU implementation does the two-step CAT02 adaptation (RGB → native
    /// XYZ, then CAT02 adapt) per pixel for bit-exact Python parity —
    /// fusing both matrices into a single matmul gives a different ULP than
    /// applying them sequentially. GPU backends override and may collapse
    /// the two into a single matrix per the precision budget for live preview.
    fn hanatos2025_rgb_to_raw(
        &self,
        image: &ImageBuf,
        tc_lut: &spektrafilm_math::spectral::TcLut,
        color_space: &str,
        ref_illuminant: &[f32],
        cat16: bool,
        guard: bool,
    ) -> ImageBuf {
        spektrafilm_math::spectral::hanatos2025_rgb_to_raw(
            image,
            tc_lut,
            color_space,
            ref_illuminant,
            cat16,
            guard,
        )
    }

    /// log_raw → density_cmy via per-channel curve interpolation.
    ///
    /// Called twice per render (filming.develop + printing.develop). GPU
    /// backends override with `density_curve_interp.wgsl`; CPU falls back to
    /// the f64 reference (`interpolate_exposure_to_density_f64`).
    fn density_curve_interp(
        &self,
        log_raw: &ImageBuf,
        log_exposure: &[f64],
        density_curves: &[[f64; 3]],
        gamma_factor: f64,
    ) -> ImageBuf {
        // CPU fallback — uses the f64 reference (`fast_interp_image_f64`).
        // Scalar gamma is broadcast to all channels; we just stretch the x-axis once.
        let scaled: Vec<f64> = if (gamma_factor - 1.0).abs() < 1e-12 {
            log_exposure.to_vec()
        } else {
            log_exposure.iter().map(|&v| v / gamma_factor).collect()
        };
        spektrafilm_math::interp::fast_interp_image_f64(log_raw, &scaled, density_curves)
    }

    /// Optional fused fast-path: runs filming + printing + scanning as a single
    /// GPU-resident command buffer (one upload at start, one readback at end).
    /// Returns `None` to fall back to per-stage trait methods. CPU backend
    /// always returns `None`; wgpu implements it.
    fn try_run_film_chain(&self, _params: &FilmChainParams<'_>) -> Option<ImageBuf> {
        None
    }

    /// [`Self::try_run_film_chain`] without waiting for the GPU: submits the
    /// chain, made into `output`, and calls `on_mapped` once
    /// [`PendingFilmChain::finish`] can read it. For browsers, where a
    /// readback can't block.
    fn submit_film_chain(
        &self,
        _params: &FilmChainParams<'_>,
        _output: ChainOutput,
        _on_mapped: Box<dyn FnOnce() + Send>,
    ) -> Option<Box<dyn PendingFilmChain>> {
        None
    }

    /// True when `try_run_film_chain` returns the same post-scan output that
    /// `Pipeline::apply_post_scan` would produce (the optional sRGB
    /// encoding, unclipped). Backends default to returning linear RGB and letting
    /// the pipeline apply the final CPU pass.
    fn resident_chain_applies_post_scan(&self) -> bool {
        false
    }

    /// Drop the film sides kept for [`FilmChainParams::film_cache`] (another
    /// photograph opened, the editor closed, memory pressure) and return the
    /// bytes they held. Safe at any time: the next chain just misses.
    /// Backends that keep none do nothing.
    fn release_film_cache(&self) -> u64 {
        0
    }

    /// True for f32 GPU backends where effects may trade exactness for
    /// speed (the diffusion filter uses a downsampled sum-of-Gaussians
    /// instead of the exact FFT convolution). CPU keeps the exact path.
    fn is_gpu(&self) -> bool {
        false
    }

    /// False when a GPU backend has lost its device or timed out and should be
    /// recreated (or replaced with CPU fallback).
    fn is_healthy(&self) -> bool {
        true
    }

    fn name(&self) -> &str;
}

/// A film chain submitted by [`ComputeBackend::submit_film_chain`].
pub trait PendingFilmChain {
    /// The chain's output. Waits for the GPU natively; in a browser call it
    /// after `on_mapped` has run.
    fn finish(self: Box<Self>) -> ChainResult;

    /// Fallible version of [`Self::finish`]: returns `Err` instead of panicking
    /// if the GPU device was lost or timed out during readback.
    fn try_finish(self: Box<Self>) -> Result<ChainResult, String> {
        Ok(self.finish())
    }
}

/// What [`ComputeBackend::submit_film_chain`] makes of the scan.
#[derive(Clone, Debug, PartialEq)]
pub enum ChainOutput {
    /// The scan itself, as `try_run_film_chain` returns it.
    Scan,
    /// sRGB display bytes, as `preview::display_rgba` makes them from an
    /// sRGB scan: clipped, adjusted by `post` if any, encoded unless
    /// `encoded` says the scan is, and rounded to 8 bits.
    Rgba8 { encoded: bool, post: Option<Arc<DisplayPost>> },
    /// Those bytes drawn on the backend's canvas, with nothing read back.
    Present { encoded: bool, post: Option<Arc<DisplayPost>> },
    /// Tiled export Pass 1: run only through grain multiplicative unsharp mask
    /// and reduce the per-channel `(before, after)` mass sums strictly over the
    /// valid tile interior `[crop_x..crop_x+crop_w, crop_y..crop_y+crop_h]`.
    GrainUsmSums { crop_x: u32, crop_y: u32, crop_w: u32, crop_h: u32 },
}

/// Post adjustments for the display pass, as
/// `spektrafilm_core::post::PostProcess` tabulates them: the display pass
/// applies them to the clipped scan with the same tables and arithmetic.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayPost {
    /// The output space's luminance weights.
    pub luma: [f32; 3],
    /// From -1 to 1.
    pub saturation: f32,
    /// Whether the scan is encoded with the output space's curve; the tables
    /// below are that curve's.
    pub encoded: bool,
    /// Encoded → linear, on [0, 1].
    pub decode: Vec<f32>,
    /// Linear → encoded, sampled on √x.
    pub encode: Vec<f32>,
    /// Linear luminance → adjusted linear luminance, sampled on √Y.
    pub tone: Vec<f32>,
}

/// A finished [`PendingFilmChain`], by its [`ChainOutput`].
pub enum ChainResult {
    Scan(ImageBuf),
    Rgba8 { width: u32, height: u32, rgba: Vec<u8> },
    Presented { width: u32, height: u32 },
    /// Exact 64-bit fixed-point (scale 2^16) `[sum_before_rgb, sum_after_rgb]`
    GrainUsmSums([u64; 6]),
}

/// All inputs to the GPU-resident film chain. Bundled into a struct so the
/// trait method stays object-safe and adding more optional stages (halation,
/// DIR couplers, …) doesn't churn every callsite.
pub struct FilmChainParams<'a> {
    pub image: &'a ImageBuf,
    /// Optional 3×3 linear white-balance adjustment matrix applied per pixel
    /// (`f64 -> f32`, matching `spektrafilm_io::apply_wb_pixel`) while
    /// uploading `image` to the GPU, avoiding a full-resolution copy.
    pub input_matrix: Option<[[f64; 3]; 3]>,
    /// The caller's name for `image`'s pixels, if it renders them again: a
    /// backend may keep them uploaded for the next chain with the same key.
    pub image_key: Option<u64>,
    /// Keep the film side of this chain on the GPU, and reuse it while
    /// nothing upstream of it changes (ticket 41). `None` neither uses nor
    /// disturbs what is kept.
    pub film_cache: Option<FilmCacheSlot>,
    /// When rendering a tile of a larger full-resolution photograph:
    /// `(origin_x, origin_y, full_width)` so per-pixel noise (grain, glare)
    /// indexes the full photograph's coordinates and matches a single-pass
    /// render across tile boundaries. `None` indexes the image itself from
    /// `(0, 0)`.
    pub tile_origin: Option<(u32, u32, u32)>,
    /// RGB → film-raw front pass (the configured upsampler).
    pub front: FrontPass<'a>,
    pub film_log_exposure: &'a [f64],
    pub film_density_curves_normalized: &'a [[f64; 3]],
    pub film_channel_density: &'a [[f64; 3]],
    pub film_base_density: &'a [f64],
    pub print_illuminant: &'a [f64],
    pub print_sensitivity: &'a [[f64; 3]],
    pub print_normalization_factor: f64,
    pub print_log_exposure: &'a [f64],
    pub print_density_curves: &'a [[f64; 3]],
    pub print_channel_density: &'a [[f64; 3]],
    pub print_base_density: &'a [f64],
    /// Constant enlarger preflash raw 3-vector, added to the print exposure
    /// before the inner log10 (Python `_compute_raw_preflash`). `[0; 3]` off.
    pub preflash: [f64; 3],
    pub viewing_illuminant: &'a [f64],
    pub scan_normalization: f64,
    pub scan_xyz_to_rgb: &'a [[f64; 3]; 3],
    /// B&W/slide scanner luminance remap `(m, q)` applied per-pixel on the
    /// scan XYZ (`clip(m·Y+q, 0, 1)/(Y+1e-10)`). `None` is identity. The
    /// filming/printing exposure halves of the correction are folded by the
    /// caller into `rgb_to_adapted_xyz` / `print_normalization_factor`.
    pub bw_xyz_remap: Option<(f64, f64)>,
    /// Scan the developed film directly instead of printing onto paper.
    /// When true the print_spectral + print density-curve passes are
    /// skipped and scan_spectral runs on the film density buffer using the
    /// film's `film_channel_density` / `film_base_density` (the caller sets
    /// `viewing_illuminant` / `scan_normalization` / `scan_xyz_to_rgb` from
    /// the film's viewing illuminant). Mirrors the CPU `scan_film` path.
    pub scan_film: bool,
    /// Optional direct lab-scanner pass (Frontier / Noritsu / Neutral). When
    /// `Some`, printing is skipped and `lab_scan.wgsl` runs after the kept
    /// film side (taking precedence over `scan_film`).
    pub lab_scan: Option<LabScanGpuParams<'a>>,
    /// Optional halation pass — when `Some`, inserted on the raw film
    /// exposure buffer between hanatos2025 and log10.
    pub halation: Option<HalationGpuParams>,
    /// Optional DIR (development inhibitor release) couplers pass — when
    /// `Some`, inserted on the film density buffer between filming and
    /// printing. Re-interpolates density curves using `density_curves_0`.
    pub dir_couplers: Option<DirCouplersGpuParams<'a>>,
    /// Optional grain pass — the multilayer Poisson-binomial model on the
    /// film density buffer, after DIR couplers and before print spectral.
    /// Draws Poisson and binomial counts with the same exact algorithms as
    /// the CPU (numpy's), from a per-pixel random stream.
    pub grain: Option<GrainGpuParams>,
    /// Optional viewing glare pass — applied after scan spectral on the
    /// final RGB buffer. Lognormal-distributed per-pixel surface noise +
    /// blur + per-channel illuminant offset.
    pub glare: Option<GlareGpuParams>,
    /// Optional output gamut compression pass — applied after glare on
    /// the final RGB buffer, before unsharp (matching the CPU scanning
    /// order). When set, scan_spectral skips its [0,1] clamp so the
    /// compressor sees the out-of-gamut values it needs.
    pub gamut: Option<GamutGpuParams<'a>>,
    /// Optional unsharp mask pass — applied after glare (last step
    /// before readback). Blur σ in pixels + amount scalar; both come
    /// from `scanner.unsharp_mask`.
    pub unsharp: Option<UnsharpGpuParams>,
    /// Optional scanner colour noise reduction on the final RGB buffer,
    /// after the scanner lens blur and before unsharp (the CPU scanning
    /// order). CPU reference: [`chroma_denoise::apply`].
    pub chroma_denoise: Option<chroma_denoise::ChromaDenoiseParams>,
    /// Optional camera lens Gaussian blur on the raw film exposure buffer,
    /// after camera diffusion and before halation.
    pub camera_lens_blur_px: Option<f32>,
    /// Optional scanner lens Gaussian blur on the final RGB buffer, after
    /// glare/gamut compression and before unsharp.
    pub scanner_lens_blur_px: Option<f32>,
    /// Optional full-spectrum optical filter + receiver pass, applied in-place
    /// on linear scene RGB (`buf_a`) before `spectral_guard` and `hanatos2025`.
    pub full_spectrum: Option<FullSpectrumGpuParams>,
    /// Optional highlight reconstruction on the raw film exposure buffer,
    /// immediately after the front pass and before optical scatter.
    pub highlight_boost: Option<HighlightBoostGpuParams>,
    /// Optional camera lens diffusion filter — applied on the raw film
    /// exposure buffer right after hanatos2025, before halation (matching
    /// the CPU filming order). A downsampled sum-of-Gaussians; see
    /// `DiffusionGpuPlan`.
    pub diffusion: Option<DiffusionGpuPlan>,
    /// Optional enlarger diffusion filter. Applied in the print stage on
    /// linear print raw between print_spectral and print density curves.
    pub enlarger_diffusion: Option<DiffusionGpuPlan>,
    /// The print_exposure × B&W printing correction scalar. Used by CUDA
    /// when `enlarger_diffusion` is active so it can preserve the CPU
    /// print-stage ordering around preflash.
    pub print_exposure_scale: f64,
    /// Dodging and burning (`spektrafilm_core::dodge_burn`): what each
    /// pixel's light is multiplied by. On paper it multiplies the image's
    /// exposure in print spectral, before the preflash is added; with no
    /// paper (`scan_film` or `lab_scan`) the scan's linear light, before
    /// glare and gamut compression. One value per pixel. Print side only: it
    /// never changes the kept film side.
    pub light_mask: Option<&'a [f32]>,
    /// Whether the final output should be sRGB-encoded (unclipped). The
    /// pipeline sets it only when the output space's curve is sRGB's and
    /// encodes other curves on the CPU.
    pub output_cctf_encoding: bool,
    /// Applied before the encoding: Python's `RGB_to_RGB` from the output
    /// space to itself, the identity up to ~1e-5 because colour's sRGB
    /// matrices are rounded (`RgbColourspace::rgb_to_rgb_self`).
    pub output_encode_matrix: [[f64; 3]; 3],
}

/// GPU inputs for the resident `lab_scan.wgsl` pass.
#[derive(Debug, Clone, Copy)]
pub struct LabScanGpuParams<'a> {
    pub is_slide: bool,
    pub is_bw: bool,
    pub sat_in_film: bool,
    pub has_color_lut: bool,
    pub lut_rgba: &'a [f32],
    pub lut_steps: u32,
    pub lut_min: [f32; 3],
    pub lut_inv: [f32; 3],
    pub color_lut_rgba: &'a [f32],
    pub color_lut_steps: u32,
    pub color_lut_emax: f32,
    pub total_offset: [f32; 3],
    pub gamma: f32,
    pub midtone_contrast: f32,
    pub white: f32,
    pub black: f32,
    pub s_white: f32,
    pub s_black: f32,
    pub p_s: f32,
    pub p_t: f32,
    pub matrix: [[f32; 3]; 3],
    pub shadow_tint: [f32; 3],
    pub midtone_tint: [f32; 3],
    pub highlight_tint: [f32; 3],
    pub bw_tint: [f32; 3],
    pub subtractive_sat: f32,
    pub sat_damping: f32,
    pub skin_protect: f32,
    pub blue_protect: f32,
    pub shadow_desat: f32,
    pub highlight_desat: f32,
    pub hypertone: f32,
    pub guide: &'a [f32],
    pub guide_w: u32,
    pub guide_h: u32,
    pub guide_mid: f32,
    pub to_output: [[f32; 3]; 3],
    pub full_w: u32,
    pub full_h: u32,
    pub tile_ox: u32,
    pub tile_oy: u32,
}

impl FilmChainParams<'_> {
    /// `output_encode_matrix` minus the identity, rows padded to four, for
    /// the post-scan pass: it adds `delta · rgb` in f32, which keeps the
    /// ~1e-5 entries exact where the full matrix would round them.
    pub fn output_encode_delta(&self) -> [[f32; 4]; 3] {
        let m = self.output_encode_matrix;
        std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                if j < 3 {
                    (m[i][j] - if i == j { 1.0 } else { 0.0 }) as f32
                } else {
                    0.0
                }
            })
        })
    }
}

/// Where a chain's film side is kept ([`FilmChainParams::film_cache`]): the
/// developed film density after DIR couplers and grain, the input of print
/// spectral (or of the scan, scanning the film). A backend that keeps it
/// reuses it only when every input of the stages before it is bit for bit
/// the same, and otherwise renders as without the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilmCacheSlot {
    /// One kept film side per slot, e.g. the photograph-size frame and the
    /// interactive one, so a slider's drag frames don't push out the
    /// settled frame's.
    pub slot: u32,
    /// Names `image`'s pixels exactly: the caller's name for its frame,
    /// followed by whatever turned that frame into `image` (input decoding,
    /// Prep). The caller promises that equal bytes mean equal pixels.
    pub image: Vec<u8>,
}

/// RGB → film-raw front pass of the GPU-resident chain. It is homogeneous in
/// the input RGB, so the caller folds the exposure scale (auto-exposure × EV
/// compensation × B&W filming correction) into the matrix — no separate
/// scale pass. Every upsampling method builds a tc LUT, the reflectance ones
/// included.
pub enum FrontPass<'a> {
    /// Spectral upsampling: per-pixel chromaticity LUT lookup.
    Hanatos2025 {
        tc_lut: &'a spektrafilm_math::spectral::TcLut,
        /// Combined input-RGB → CAT-adapted-XYZ matrix (row-major).
        rgb_to_adapted_xyz: [[f64; 3]; 3],
        /// The spectral boundary guard (`adapted_xyz_to_tc_b`); false is
        /// upstream's arithmetic.
        guard: bool,
    },
    /// A scan of a real colour negative, read back to film density (the
    /// convert-film route, ticket 33). It replaces the whole film side: the
    /// caller sets the film's effects to `None`, and print spectral reads
    /// the density this writes.
    ConvertFilm(ConvertGpuParams),
}

/// Per-channel density-space crossover curve for `convert_film.wgsl`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ConvertCastGpuChannel {
    pub d_mid: f64,
    pub a: f64,
    pub b: f64,
    pub u_lo: f64,
    pub u_hi: f64,
}

/// The film converter (`spektrafilm_core::convert::FilmConverter`) as the
/// convert front pass runs it: per pixel, `y = pretransform · rgb`, the
/// analytic seed, then the box-bounded damped Gauss–Newton on the scan
/// model `rgb = Σ_λ weight(λ) · 10^−(base(λ) + cmy · dye(λ))`, followed by
/// optional 3-band crossover cast removal on R/B density. The same
/// iteration and stopping rule as the CPU's f64 solve, in f32 (upstream's
/// default precision).
#[derive(Debug, Clone, PartialEq)]
pub struct ConvertGpuParams {
    /// Scanned linear RGB → the gained, calibrated RGB the model inverts (row-major).
    pub pretransform: [[f64; 3]; 3],
    /// The seed: `cmy0 + ginv · (logrgb0 − log10 y)`, boxed.
    pub cmy0: [f64; 3],
    pub logrgb0: [f64; 3],
    pub ginv: [[f64; 3]; 3],
    /// The box: each channel's density in `[0, x_hi]`.
    pub x_hi: [f64; 3],
    /// Per kept wavelength: the cyan, magenta and yellow dye densities and the tuned base.
    pub dye_base: Vec<[f64; 4]>,
    /// Per kept wavelength: its light's share of the scan RGB, `M · illuminant · cmf / norm`.
    pub weights: Vec<[f64; 3]>,
    /// Effective 3-band cast-removal scale (`cast_removal * confidence`; `0.0` disables).
    pub cast_scale: f64,
    /// Red/cyan layer crossover curve.
    pub cast_r: ConvertCastGpuChannel,
    /// Blue/yellow layer crossover curve.
    pub cast_b: ConvertCastGpuChannel,
}

/// Pre-computed plan for the GPU-resident diffusion filter. The per-channel
/// PSF is decomposed into Gaussian components (3 per PSF sub-component) and
/// the whole scattered field is computed on an image downsampled by `d` so
/// the blur σ stay small. `sigmas`/`coeffs` are parallel: component `i`
/// blurs the downsampled image at `sigmas[i]` (working-resolution px) and
/// adds `coeffs[i]` (per-channel) into the accumulator.
#[derive(Debug, Clone)]
pub struct DiffusionGpuPlan {
    /// Downsample factor and working size for backends that blur a reduced
    /// copy (CUDA). The wgpu backend convolves with `psf` by FFT instead.
    pub d: u32,
    pub small_w: u32,
    pub small_h: u32,
    pub p_s: f32,
    /// σ at the downsampled working resolution (σ_full / d).
    pub sigmas: Vec<f32>,
    pub coeffs: Vec<[f32; 3]>,
    /// The exact PSF, for backends that convolve by FFT (wgpu).
    pub psf: DiffusionPsf,
}

/// The diffusion filter's exact PSF: kernel radius in pixels and, per
/// channel, the radial exponentials `(λ_px, amplitude)` whose sum over the
/// `(2·radius+1)²` square, normalized to unit sum, is the kernel the CPU
/// reference convolves with.
#[derive(Debug, Clone)]
pub struct DiffusionPsf {
    pub radius: u32,
    pub components: [Vec<(f64, f64)>; 3],
}

/// GPU inputs for the `full_spectrum.wgsl` linear-scene optical transfer pass.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FullSpectrumGpuParams {
    /// `0` = pure 3×3 full-spectrum RAW transfer, `1` = estimated RGB UV/NIR prior (3×5).
    pub mode: u32,
    pub mat3x3: [[f32; 3]; 3],
    pub mat3x5: [[f32; 5]; 3],
    pub wood_effect: f32,
    pub sky_ir_darkening: f32,
    pub uv_melanin_contrast: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct HighlightBoostGpuParams {
    pub boost_ev: f32,
    pub boost_range: f32,
    pub protect_ev: f32,
}

/// Per-channel Langmuir saturation `x (k + x_ref) / (k + x)`; a channel with
/// `saturating == false` (an infinite `k`) stays linear. CPU equivalent:
/// `spektrafilm_model::couplers::Langmuir`.
#[derive(Debug, Clone, Copy)]
pub struct LangmuirGpuParams {
    pub k: [f32; 3],
    pub x_ref: [f32; 3],
    pub saturating: [bool; 3],
}

/// DIR couplers parameters for the GPU-resident matmul + diffusion + final
/// density-curve re-interpolation pass. Mirrors the CPU
/// `apply_density_correction`.
#[derive(Debug, Clone, Copy)]
pub struct DirCouplersGpuParams<'a> {
    /// Already-scaled `couplers_matrix * amount`, row-major.
    pub couplers_matrix_scaled: [[f32; 3]; 3],
    /// Per-channel max density from the normalized curves (used only when
    /// `is_positive` is true; ignored otherwise).
    pub density_max: [f32; 3],
    pub is_positive: bool,
    /// Donor saturation before the matmul (negatives).
    pub donor: Option<LangmuirGpuParams>,
    /// Receiver saturation after the diffusion (positives).
    pub receiver: Option<LangmuirGpuParams>,
    pub diffusion_size_px: f32,
    pub diffusion_tail_px: f32,
    pub diffusion_tail_weight: f32,
    /// "Density curves before DIR" — re-interpolated by the final shader
    /// pass with the corrected log-exposure.
    pub density_curves_0: &'a [[f64; 3]],
    pub log_exposure: &'a [f64],
}

/// Grain parameters for the GPU-resident pass: upstream experimental's
/// multilayer model (CPU: `spektrafilm_model::grain::apply_grain`), built by
/// `spektrafilm_model::grain::gpu_params`. Per (sub-layer, channel) values
/// are `[sub-layer][channel]`.
#[derive(Debug, Clone)]
pub struct GrainGpuParams {
    /// The normalized total curve the density is located on, negated for
    /// positives so it rises, `[sample][channel]`.
    pub interp_x: Vec<[f32; 3]>,
    /// Positive film: densities are negated before they are located.
    pub positive: bool,
    /// `1 / (x[k+1] - x[k])` (0 for a repeated sample); the last row is
    /// padding.
    pub interp_inv_dx: Vec<[f32; 3]>,
    /// Per-sub-layer curves, `[sample][sub-layer][channel]` flattened.
    pub curves_layers: Vec<[f32; 3]>,
    pub density_min_layers: Vec<[f32; 3]>,
    /// Absolute (floor-inclusive) maximum per sub-layer.
    pub density_max_layers: Vec<[f32; 3]>,
    /// Grains per pixel; 0 for the noise-free limit (RMS granularity 0).
    pub n_particles_per_pixel: Vec<[f32; 3]>,
    /// Dye-cloud blur σ in pixels per sub-layer; 0 is no blur.
    pub dye_cloud_sigma_px: Vec<[f32; 3]>,
    pub grain_uniformity: [f32; 3],
    /// The floor removed at the end.
    pub density_min: [f32; 3],
    /// Lognormal micro-structure `(ln(1 + σ²), blur σ px)` when it is on;
    /// a blur of 0 is none.
    pub micro_structure: Option<[f32; 2]>,
    /// Pixel blur σ in pixels; 0 is off.
    pub blur_px: f32,
    /// Multiplicative unsharp mask `(σ px, amount)` when it is on.
    pub mult_usm: Option<[f32; 2]>,
    /// Pre-computed global multiplicative unsharp mask `[sum_before_rgb, sum_after_rgb]`
    /// from tiled export Pass 1, fed into `grain_finalize.wgsl` identically to
    /// whole-frame `grain_sum_reduce` so `sums[ch] / sums[3 + ch]` is bit-identical.
    pub mult_usm_sums_override: Option<[f32; 6]>,
    pub base_seed: u32,
    /// One shared noise field across all channels (B&W single emulsion)
    /// instead of independent per-channel RNG streams.
    pub monochrome: bool,
    /// Overall grain strength multiplier (`1.0` = stock-accurate).
    pub amount: f32,
    /// Cross-channel grain coupling fraction in `[0, 1]`; `0` keeps the exact
    /// upstream independent per-channel RNG streams. Ignored when `monochrome`.
    pub luma_grain: f32,
    /// Share of grain variance shifted into sparse neutral bright specks (`[0, 1]`).
    pub sparkle: f32,
    /// Mean sparkle speck count per pixel (`max(0.003 * pixel_um^2, 0.01)`).
    pub sparkle_lam: f32,
    /// Multi-scale grain clumping (`medium`, `coarse` delta cascade) before the
    /// final pixel blur, when `clumping > 0`.
    pub clump: Option<GrainClumpGpuParams>,
}

/// GPU parameters for multi-scale grain clumping (`clump_weights` evaluated
/// once per channel on the CPU).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrainClumpGpuParams {
    /// Medium band Gaussian σ in pixels (`sqrt(clump_range) * clump_sigma`).
    pub medium_sigma_px: f32,
    /// Additional Gaussian σ in pixels applied to the medium band to obtain
    /// the coarse band (`sqrt(coarse_sigma^2 - medium_sigma^2)`).
    pub coarse_step_sigma_px: f32,
    /// Per-channel `[k_fine, k_medium, k_coarse]` weights (`[channel][band]`).
    pub weights: [[f32; 3]; 3],
}

impl GrainGpuParams {
    pub fn n_layers(&self) -> usize {
        self.density_max_layers.len()
    }
}

/// Output gamut compression parameters for the GPU-resident per-pixel pass.
/// CPU equivalent: `OutputGamutCompress::compress`. The `C_max(L, h)` table
/// is baked once on the CPU (bisection against the output cube) and uploaded
/// as a storage buffer; the shader only does the per-pixel forward/inverse
/// perceptual transform + Reinhard knee.
#[derive(Debug, Clone, Copy)]
pub struct GamutGpuParams<'a> {
    /// 0 = aces_rgc, 1 = oklch, 2 = oklrab, 3 = cam16ucs — must match the
    /// mode dispatch in `gamut_compress.wgsl`.
    pub mode: u32,
    /// Reinhard knee on normalized chroma: (threshold, limit, power).
    pub knee: [f32; 3],
    /// One-sided lightness compression (threshold, limit, power); `None` off.
    pub lightness: Option<[f32; 3]>,
    /// Perceptual lightness of the output white (1.0 OkLab, ~100 CAM16-UCS).
    pub l_white: f32,
    /// Lightness-axis bounds of the `C_max` table grid.
    pub l_min: f32,
    pub l_max: f32,
    /// `C_max(L, h)` table, row-major `[n_l][n_h]`. Empty for aces_rgc.
    pub cmax: &'a [f64],
    pub n_l: u32,
    pub n_h: u32,
    /// The output colourspace's linear RGB ↔ XYZ matrices.
    pub rgb_to_xyz: [[f32; 3]; 3],
    pub xyz_to_rgb: [[f32; 3]; 3],
    /// CAM16 `D_RGB` and `A_w` for the output whitepoint (cam16ucs only).
    pub cam16_d_rgb: [f32; 3],
    pub cam16_a_w: f32,
}

/// Unsharp mask parameters: blur sigma in pixels and amount.
#[derive(Debug, Clone, Copy)]
pub struct UnsharpGpuParams {
    pub sigma_px: f32,
    pub amount: f32,
}

/// Viewing glare parameters for the GPU-resident lognormal + blur + apply
/// pass. CPU equivalent: `compute_random_glare_amount` followed by
/// `add_glare_with_amount`.
#[derive(Debug, Clone, Copy)]
pub struct GlareGpuParams {
    /// LogNormal μ and σ derived on the CPU from `percent` + `roughness`.
    pub mu: f32,
    pub sigma: f32,
    pub blur_px: f32,
    pub base_seed: u32,
    /// `(XYZ→RGB) * illuminant_xyz`, pre-divided by 100. The shader
    /// just multiplies the lognormal scalar by this per-channel offset.
    pub rgb_offset: [f32; 3],
}

/// Halation parameters for the GPU-resident scatter + multi-bounce pass.
/// Mirrors the CPU `apply_halation_um` channel for channel, with the µm sizes
/// pre-converted to pixels.
#[derive(Debug, Clone, Copy)]
pub struct HalationGpuParams {
    pub scatter_amount: f32,
    /// Per-channel Gaussian core σ, already clamped to ≥ 1e-6 like the CPU.
    pub scatter_core_px: [f32; 3],
    /// Per-channel exponential tail decay λ, already clamped to ≥ 1e-6.
    pub scatter_tail_px: [f32; 3],
    /// Per-channel tail weight. Python applies these per channel
    /// (Portra 0.78 / 0.65 / 0.67); averaging is a noticeable
    /// chromatic drift.
    pub scatter_tail_weight: [f32; 3],
    pub halation_amount: f32,
    /// Per-channel `halation_strength[c] * halation_amount`, used by the
    /// final add and the renormalize pass.
    pub halation_a_tot: [f32; 3],
    /// Per-channel σ of the first bounce. Bounce k uses σ·√(k+1), computed
    /// in f64 like the CPU before narrowing.
    pub halation_first_sigma_px: [f64; 3],
    pub halation_n_bounces: u32,
    pub halation_bounce_decay: f32,
    pub halation_renormalize: bool,
}

pub struct Lut3D {
    pub size: u32,
    pub data: Vec<f32>,
}

/// Select the best available backend at runtime.
///
/// Honors `SPEKTRAFILM_BACKEND=cpu|cuda|wgpu` when the requested backend is compiled in.
/// Useful for benchmarking and for f64 mode where the GPU shaders truncate to f32.
pub fn select_backend() -> Box<dyn ComputeBackend> {
    let requested = std::env::var("SPEKTRAFILM_BACKEND")
        .ok()
        .map(|v| v.to_ascii_lowercase());

    if requested.as_deref() == Some("cpu") {
        tracing::info!("using CPU backend");
        return Box::new(cpu_backend::CpuBackend);
    }

    #[cfg(feature = "cuda-backend")]
    {
        if requested.as_deref() == Some("cuda") {
            if let Some(cuda) = cuda_backend::CudaBackend::new() {
                tracing::info!("using CUDA GPU backend");
                return Box::new(cuda);
            }
            tracing::warn!("CUDA backend requested but unavailable; falling back");
        }
    }

    #[cfg(not(feature = "cuda-backend"))]
    if requested.as_deref() == Some("cuda") {
        tracing::warn!("CUDA backend requested but spektrafilm-gpu was built without cuda-backend");
    }

    #[cfg(feature = "wgpu-backend")]
    {
        if requested.as_deref().is_none() || requested.as_deref() == Some("wgpu") {
            if let Some(gpu) = wgpu_backend::WgpuBackend::new() {
                tracing::info!("using wgpu GPU backend");
                return Box::new(gpu);
            }
            if requested.as_deref() == Some("wgpu") {
                tracing::warn!("wgpu backend requested but unavailable; falling back");
            }
        }
    }
    tracing::info!("using CPU backend");
    Box::new(cpu_backend::CpuBackend)
}
