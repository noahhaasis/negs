/// Runtime parameters for the film simulation pipeline.
///
/// Mirrors Python `params_schema.py`. Every field has a sensible default
/// matching the Python implementation.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffusionFilterParams {
    #[serde(default)]
    pub active: bool,
    #[serde(default = "default_bpm")]
    pub filter_family: String,
    #[serde(default = "default_half")]
    pub strength: f32,
    #[serde(default = "default_one")]
    pub spatial_scale: f32,
    #[serde(default)]
    pub halo_warmth: f32,
    #[serde(default = "default_one")]
    pub core_intensity: f32,
    #[serde(default = "default_one")]
    pub core_size: f32,
    #[serde(default = "default_one")]
    pub halo_intensity: f32,
    #[serde(default = "default_one")]
    pub halo_size: f32,
    #[serde(default = "default_one")]
    pub bloom_intensity: f32,
    #[serde(default = "default_one")]
    pub bloom_size: f32,
}

impl DiffusionFilterParams {
    /// Borrowed view as the model crate's `DiffusionFilter` (f64), for the
    /// CPU diffusion-filter apply. `family` borrows `self.filter_family`.
    pub fn to_model(&self) -> spektrafilm_model::diffusion::DiffusionFilter<'_> {
        spektrafilm_model::diffusion::DiffusionFilter {
            family: &self.filter_family,
            strength: self.strength as f64,
            spatial_scale: self.spatial_scale as f64,
            halo_warmth: self.halo_warmth as f64,
            core_intensity: self.core_intensity as f64,
            core_size: self.core_size as f64,
            halo_intensity: self.halo_intensity as f64,
            halo_size: self.halo_size as f64,
            bloom_intensity: self.bloom_intensity as f64,
            bloom_size: self.bloom_size as f64,
        }
    }
}

impl Default for DiffusionFilterParams {
    fn default() -> Self {
        Self {
            active: false,
            filter_family: "black_pro_mist".into(),
            strength: 0.5,
            spatial_scale: 1.0,
            halo_warmth: 0.0,
            core_intensity: 1.0,
            core_size: 1.0,
            halo_intensity: 1.0,
            halo_size: 1.0,
            bloom_intensity: 1.0,
            bloom_size: 1.0,
        }
    }
}

fn default_fs_source() -> String {
    "estimated_rgb".into()
}

fn default_fs_filter() -> String {
    "ir_720".into()
}

fn default_fs_receiver() -> String {
    "silicon_cmos".into()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FullSpectrumParams {
    #[serde(default)]
    pub active: bool,
    #[serde(default = "default_fs_source")]
    pub source: String,
    #[serde(default = "default_fs_filter")]
    pub filter: String,
    #[serde(default = "default_fs_receiver")]
    pub receiver: String,
    #[serde(default)]
    pub channel_swap: bool,
    #[serde(default = "default_true")]
    pub ir_white_balance: bool,
    #[serde(default)]
    pub ir_focus_shift_um: f32,
    #[serde(default = "default_one")]
    pub wood_effect: f32,
    #[serde(default = "default_one")]
    pub sky_ir_darkening: f32,
    #[serde(default = "default_one")]
    pub uv_melanin_contrast: f32,
}

impl Default for FullSpectrumParams {
    fn default() -> Self {
        Self {
            active: false,
            source: default_fs_source(),
            filter: default_fs_filter(),
            receiver: default_fs_receiver(),
            channel_swap: false,
            ir_white_balance: true,
            ir_focus_shift_um: 0.0,
            wood_effect: 1.0,
            sky_ir_darkening: 1.0,
            uv_melanin_contrast: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CameraParams {
    #[serde(default)]
    pub exposure_compensation_ev: f32,
    #[serde(default = "default_true")]
    pub auto_exposure: bool,
    #[serde(default = "default_center_weighted")]
    pub auto_exposure_method: String,
    #[serde(default)]
    pub lens_blur_um: f32,
    #[serde(default = "default_35")]
    pub film_format_mm: f32,
    /// Camera taking filter, a key of
    /// [`crate::color_filters::COLOR_FILTER_LIBRARY`] or `"none"`. Older
    /// params files' `filter_uv`/`filter_ir`, which nothing used and upstream
    /// removed, are ignored.
    #[serde(default = "default_no_color_filter")]
    pub color_filter: String,
    #[serde(default)]
    pub diffusion_filter: DiffusionFilterParams,
    #[serde(default)]
    pub full_spectrum: FullSpectrumParams,
}

impl Default for CameraParams {
    fn default() -> Self {
        Self {
            exposure_compensation_ev: 0.0,
            auto_exposure: true,
            auto_exposure_method: "center_weighted".into(),
            lens_blur_um: 0.0,
            film_format_mm: 35.0,
            color_filter: default_no_color_filter(),
            diffusion_filter: DiffusionFilterParams::default(),
            full_spectrum: FullSpectrumParams::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnlargerParams {
    #[serde(default = "default_th_kg3")]
    pub illuminant: String,
    #[serde(default = "default_one")]
    pub print_exposure: f32,
    #[serde(default = "default_true")]
    pub print_exposure_compensation: bool,
    #[serde(default = "default_true")]
    pub normalize_print_exposure: bool,
    #[serde(default)]
    pub y_filter_shift: f32,
    #[serde(default)]
    pub m_filter_shift: f32,
    #[serde(default = "default_55")]
    pub y_filter_neutral: f32,
    #[serde(default = "default_65")]
    pub m_filter_neutral: f32,
    #[serde(default)]
    pub c_filter_neutral: f32,
    #[serde(default)]
    pub lens_blur: f32,
    #[serde(default)]
    pub diffusion_filter: DiffusionFilterParams,
    #[serde(default)]
    pub preflash_exposure: f32,
    #[serde(default)]
    pub preflash_y_filter_shift: f32,
    #[serde(default)]
    pub preflash_m_filter_shift: f32,
}

impl Default for EnlargerParams {
    fn default() -> Self {
        Self {
            illuminant: "TH-KG3".into(),
            print_exposure: 1.0,
            print_exposure_compensation: true,
            normalize_print_exposure: true,
            y_filter_shift: 0.0,
            m_filter_shift: 0.0,
            y_filter_neutral: 55.0,
            m_filter_neutral: 65.0,
            c_filter_neutral: 0.0,
            lens_blur: 0.0,
            diffusion_filter: DiffusionFilterParams::default(),
            preflash_exposure: 0.0,
            preflash_y_filter_shift: 0.0,
            preflash_m_filter_shift: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScannerParams {
    #[serde(default)]
    pub lens_blur: f32,
    #[serde(default)]
    pub white_correction: bool,
    #[serde(default)]
    pub black_correction: bool,
    #[serde(default = "default_098")]
    pub white_level: f32,
    #[serde(default = "default_001")]
    pub black_level: f32,
    #[serde(default = "default_unsharp")]
    pub unsharp_mask: [f32; 2],
    /// Colour noise reduction, 0 (off) to 100: how much of the colour in
    /// the grain the scanner's software takes out, keeping the grain's
    /// brightness pattern. Negs-only; runs after the lens blur and before
    /// the unsharp mask, as scanner software does.
    #[serde(default)]
    pub chroma_noise_reduction: f32,
    /// Its radius, in µm on the film, so it covers the same grain at any
    /// render size and film format.
    #[serde(default = "default_chroma_noise_radius_um")]
    pub chroma_noise_radius_um: f32,
}

impl Default for ScannerParams {
    fn default() -> Self {
        Self {
            lens_blur: 0.0,
            white_correction: false,
            black_correction: false,
            white_level: 0.98,
            black_level: 0.01,
            unsharp_mask: [0.7, 0.7],
            chroma_noise_reduction: 0.0,
            chroma_noise_radius_um: default_chroma_noise_radius_um(),
        }
    }
}

/// Upstream experimental's `GrainParams` (`runtime/params_schema.py`). The
/// per-stock fields are `None` by default: the pipeline fills them from the
/// film's entry in `data/presets/grain.toml` (upstream `_apply_grain_preset`,
/// see `grain_presets.rs`). A value set here overrides the preset.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrainParams {
    #[serde(default = "default_true")]
    pub active: bool,
    /// Per channel, σ_D × 1000 at a 48 µm aperture and net density 1.0.
    #[serde(default)]
    pub rms_granularity: Option<[f64; 3]>,
    #[serde(default)]
    pub density_min: Option<[f64; 3]>,
    #[serde(default)]
    pub uniformity: Option<[f64; 3]>,
    /// Relative particle area per emulsion sub-layer, coarsest = 1.
    #[serde(default)]
    pub particle_scale_sublayers: Option<[f64; 3]>,
    /// Pixel blur σ in pixels.
    #[serde(default = "default_grain_blur")]
    pub blur: f64,
    #[serde(default = "default_mult_usm_sigma")]
    pub mult_usm_sigma: f64,
    #[serde(default = "default_mult_usm_amount")]
    pub mult_usm_amount: f64,
    #[serde(default = "default_blur_dye_clouds_um")]
    pub blur_dye_clouds_um: f64,
    /// (blur in µm, clump size in nm).
    #[serde(default = "default_micro_structure")]
    pub micro_structure: [f64; 2],
    /// One shared noise field across all channels instead of independent
    /// per-channel RNG streams. Set by the pipeline for B&W films
    /// (upstream n_channels==1 has a single emulsion); not user-facing.
    #[serde(default)]
    pub monochrome: bool,
    /// Overall grain strength multiplier (0 = off, 1 = stock-accurate, 2 = 2×).
    /// Scales the drawn grain delta without changing crystal size. Negs extension.
    #[serde(default = "default_grain_amount")]
    pub amount: f64,
    /// Cross-channel grain coupling, 0 (independent C/M/Y layers, upstream
    /// reference) to 100 (fully coupled luminance grain). Ignored on B&W.
    /// Negs extension.
    #[serde(default)]
    pub luma_grain: f64,
    /// Multi-scale grain clumping, 0 (off, upstream reference) to 100 (wide
    /// spread of fine/medium/coarse clumps at matched RMS). Negs extension.
    #[serde(default)]
    pub clumping: f64,
    /// Coarse clump blur radius as a multiple of grain blur (1.5–16×,
    /// default 4×). Only active while `clumping > 0`. Negs extension.
    #[serde(default = "default_clump_range")]
    pub clump_range: f64,
    /// Share of grain variance shifted into sparse neutral bright specks,
    /// 0 (off) to 100 (all sparkle) at matched RMS. Negs extension.
    #[serde(default)]
    pub sparkle: f64,
}

fn default_grain_blur() -> f64 {
    0.89
}
fn default_mult_usm_sigma() -> f64 {
    0.7
}
fn default_mult_usm_amount() -> f64 {
    1.5
}
fn default_blur_dye_clouds_um() -> f64 {
    2.0
}
fn default_micro_structure() -> [f64; 2] {
    [0.2, 30.0]
}
fn default_grain_amount() -> f64 {
    1.0
}
fn default_clump_range() -> f64 {
    4.0
}

impl Default for GrainParams {
    fn default() -> Self {
        Self {
            active: true,
            rms_granularity: None,
            density_min: None,
            uniformity: None,
            particle_scale_sublayers: None,
            blur: default_grain_blur(),
            mult_usm_sigma: default_mult_usm_sigma(),
            mult_usm_amount: default_mult_usm_amount(),
            blur_dye_clouds_um: default_blur_dye_clouds_um(),
            micro_structure: default_micro_structure(),
            monochrome: false,
            amount: default_grain_amount(),
            luma_grain: 0.0,
            clumping: 0.0,
            clump_range: default_clump_range(),
            sparkle: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HalationParams {
    #[serde(default = "default_true")]
    pub active: bool,
    // f64 to match Python's `np.asarray(..., dtype=np.float64)` —
    // f32 storage truncates ~7 decimals which shifts every sigma/lambda
    // by ~3e-8, accumulating through Gaussian/exponential kernels.
    #[serde(default = "default_one_f64")]
    pub scatter_amount: f64,
    #[serde(default = "default_one_f64")]
    pub scatter_spatial_scale: f64,
    #[serde(default = "default_one_f64")]
    pub halation_amount: f64,
    #[serde(default = "default_one_f64")]
    pub halation_spatial_scale: f64,
    #[serde(default = "default_scatter_core_f64")]
    pub scatter_core_um: [f64; 3],
    #[serde(default = "default_scatter_tail_f64")]
    pub scatter_tail_um: [f64; 3],
    #[serde(default = "default_scatter_tail_weight_f64")]
    pub scatter_tail_weight: [f64; 3],
    #[serde(default)]
    pub boost_ev: f32,
    #[serde(default = "default_03")]
    pub boost_range: f32,
    #[serde(default = "default_4")]
    pub protect_ev: f32,
    /// Back-reflection baseline per channel, `None` by default: the pipeline
    /// fills it from the film's `(use, antihalation)` tags (upstream
    /// `_apply_halation_preset`, see `pipeline::halation_preset`). A value
    /// set here overrides the preset, as a saved GUI state does upstream.
    #[serde(default)]
    pub halation_strength: Option<[f64; 3]>,
    #[serde(default)]
    pub halation_first_sigma_um: Option<[f64; 3]>,
    #[serde(default = "default_3i")]
    pub halation_n_bounces: u32,
    #[serde(default = "default_half_f64")]
    pub halation_bounce_decay: f64,
    #[serde(default = "default_true")]
    pub halation_renormalize: bool,
}

fn default_one_f64() -> f64 {
    1.0
}
fn default_half_f64() -> f64 {
    0.5
}
fn default_scatter_core_f64() -> [f64; 3] {
    [2.2, 2.0, 1.6]
}
fn default_scatter_tail_f64() -> [f64; 3] {
    [9.3, 9.7, 9.1]
}
fn default_scatter_tail_weight_f64() -> [f64; 3] {
    [0.78, 0.65, 0.67]
}
/// Upstream's schema values, for a film without a halation preset.
const SCHEMA_HALATION_STRENGTH: [f64; 3] = [0.05, 0.015, 0.0];
const SCHEMA_HALATION_FIRST_SIGMA_UM: [f64; 3] = [65.0, 65.0, 65.0];

impl HalationParams {
    /// The strength in effect: the value set, else the schema's.
    /// `apply_film_specific_params` fills the film's preset first.
    pub fn strength(&self) -> [f64; 3] {
        self.halation_strength.unwrap_or(SCHEMA_HALATION_STRENGTH)
    }

    pub fn first_sigma_um(&self) -> [f64; 3] {
        self.halation_first_sigma_um.unwrap_or(SCHEMA_HALATION_FIRST_SIGMA_UM)
    }
}

impl Default for HalationParams {
    fn default() -> Self {
        Self {
            active: true,
            scatter_amount: 1.0,
            scatter_spatial_scale: 1.0,
            halation_amount: 1.0,
            halation_spatial_scale: 1.0,
            scatter_core_um: [2.2, 2.0, 1.6],
            scatter_tail_um: [9.3, 9.7, 9.1],
            scatter_tail_weight: [0.78, 0.65, 0.67],
            boost_ev: 0.0,
            boost_range: 0.3,
            protect_ev: 4.0,
            halation_strength: None,
            halation_first_sigma_um: None,
            halation_n_bounces: 3,
            halation_bounce_decay: 0.5,
            halation_renormalize: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirCouplersParams {
    #[serde(default = "default_true")]
    pub active: bool,
    // f64 throughout — Python reads these as JSON floats (f64). The
    // f32 truncation of values like 0.341 (→ 0.3409999907... in f32 vs
    // 0.341 = 0.34100000000000003 in f64) shifts every coupler weight
    // and diffusion sigma by ~3e-8 and amplifies through the per-channel
    // density correction.
    #[serde(default = "default_one_f64")]
    pub amount: f64,
    #[serde(default = "default_one_f64")]
    pub inhibition_samelayer: f64,
    #[serde(default = "default_one_f64")]
    pub inhibition_interlayer: f64,
    /// The inhibition gammas, `None` by default: the pipeline fills them from
    /// `data/presets/couplers.toml` (upstream `_apply_couplers_preset`, see
    /// `couplers_presets.rs`). A value set here overrides the preset, as a
    /// saved GUI state does upstream.
    #[serde(default)]
    pub gamma_samelayer_rgb: Option<[f64; 3]>,
    #[serde(default)]
    pub gamma_interlayer_r_to_gb: Option<[f64; 2]>,
    #[serde(default)]
    pub gamma_interlayer_g_to_rb: Option<[f64; 2]>,
    #[serde(default)]
    pub gamma_interlayer_b_to_rg: Option<[f64; 2]>,
    /// Langmuir knee of the donor saturation (negatives), per channel, as a
    /// fraction of the channel's d_max. Infinity is the linear law; JSON
    /// writes it as `null` and reads `null` back as infinity.
    #[serde(default = "default_langmuir_k", deserialize_with = "langmuir_k_rgb")]
    pub langmuir_donor_k_rgb: [f64; 3],
    /// Langmuir knee of the receiver saturation (positives), per channel, as
    /// a fraction of the arrived-inhibitor ceiling. Infinity is linear.
    #[serde(default = "default_langmuir_k", deserialize_with = "langmuir_k_rgb")]
    pub langmuir_receiver_k_rgb: [f64; 3],
    #[serde(default = "default_20_f64")]
    pub diffusion_size_um: f64,
    #[serde(default = "default_200_f64")]
    pub diffusion_tail_um: f64,
    #[serde(default = "default_003_f64")]
    pub diffusion_tail_weight: f64,
}

/// Upstream's schema gammas, for a film no coupler preset covers.
const SCHEMA_GAMMA_SAMELAYER_RGB: [f64; 3] = [0.341, 0.324, 0.273];
const SCHEMA_GAMMA_INTERLAYER_R_TO_GB: [f64; 2] = [0.355, 0.305];
const SCHEMA_GAMMA_INTERLAYER_G_TO_RB: [f64; 2] = [0.154, 0.358];
const SCHEMA_GAMMA_INTERLAYER_B_TO_RG: [f64; 2] = [0.171, 0.225];

impl DirCouplersParams {
    /// The gammas in effect: the values set, else the schema's.
    /// `apply_film_specific_params` fills the film's preset first.
    pub fn gamma_samelayer(&self) -> [f64; 3] {
        self.gamma_samelayer_rgb.unwrap_or(SCHEMA_GAMMA_SAMELAYER_RGB)
    }

    pub fn gamma_r_to_gb(&self) -> [f64; 2] {
        self.gamma_interlayer_r_to_gb.unwrap_or(SCHEMA_GAMMA_INTERLAYER_R_TO_GB)
    }

    pub fn gamma_g_to_rb(&self) -> [f64; 2] {
        self.gamma_interlayer_g_to_rb.unwrap_or(SCHEMA_GAMMA_INTERLAYER_G_TO_RB)
    }

    pub fn gamma_b_to_rg(&self) -> [f64; 2] {
        self.gamma_interlayer_b_to_rg.unwrap_or(SCHEMA_GAMMA_INTERLAYER_B_TO_RG)
    }
}

fn default_20_f64() -> f64 {
    20.0
}
fn default_200_f64() -> f64 {
    200.0
}
fn default_003_f64() -> f64 {
    0.03
}
fn default_langmuir_k() -> [f64; 3] {
    [1.0; 3]
}
fn langmuir_k_rgb<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<[f64; 3], D::Error> {
    let k = <[Option<f64>; 3]>::deserialize(deserializer)?;
    Ok(k.map(|v| v.unwrap_or(f64::INFINITY)))
}

impl Default for DirCouplersParams {
    fn default() -> Self {
        Self {
            active: true,
            amount: 1.0,
            inhibition_samelayer: 1.0,
            inhibition_interlayer: 1.0,
            gamma_samelayer_rgb: None,
            gamma_interlayer_r_to_gb: None,
            gamma_interlayer_g_to_rb: None,
            gamma_interlayer_b_to_rg: None,
            langmuir_donor_k_rgb: default_langmuir_k(),
            langmuir_receiver_k_rgb: default_langmuir_k(),
            diffusion_size_um: 20.0,
            diffusion_tail_um: 200.0,
            diffusion_tail_weight: 0.03,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlareParams {
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default = "default_003")]
    pub percent: f32,
    #[serde(default = "default_07")]
    pub roughness: f32,
    #[serde(default = "default_half")]
    pub blur: f32,
}

impl Default for GlareParams {
    fn default() -> Self {
        Self {
            active: true,
            percent: 0.03,
            roughness: 0.7,
            blur: 0.5,
        }
    }
}

/// Film base tuning — upstream experimental's `FilmBaseParams`
/// (`runtime/params_schema.py`, `model/develop.py`): a tilt and per-channel
/// density scales of the film base + fog (the orange mask), around the
/// status-M peaks. Applied wherever the film is lit: the print exposure, its
/// mid-grey reference and the film scan. Neutral values (scale 1, tilt 0,
/// C/M/Y 1) are the identity. See `crate::bases`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilmBaseParams {
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default = "default_one_f64")]
    pub scale: f64,
    #[serde(default)]
    pub tilt: f64,
    #[serde(default = "default_one_f64")]
    pub cyan: f64,
    #[serde(default = "default_one_f64")]
    pub magenta: f64,
    #[serde(default = "default_one_f64")]
    pub yellow: f64,
}

impl Default for FilmBaseParams {
    fn default() -> Self {
        Self { active: true, scale: 1.0, tilt: 0.0, cyan: 1.0, magenta: 1.0, yellow: 1.0 }
    }
}

/// Print base tuning — upstream experimental's `PrintBaseParams`: an overall
/// scale and per-channel scales of the paper base around the status-A peaks,
/// applied when the print is scanned. Neutral values are the identity. See
/// `crate::bases`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrintBaseParams {
    #[serde(default = "default_true")]
    pub active: bool,
    #[serde(default = "default_one_f64")]
    pub scale: f64,
    #[serde(default = "default_one_f64")]
    pub cyan: f64,
    #[serde(default = "default_one_f64")]
    pub magenta: f64,
    #[serde(default = "default_one_f64")]
    pub yellow: f64,
}

impl Default for PrintBaseParams {
    fn default() -> Self {
        Self { active: true, scale: 1.0, cyan: 1.0, magenta: 1.0, yellow: 1.0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilmRenderingParams {
    /// Development time (minutes) for B&W development-time families —
    /// forward-port of upstream dev's `chemistry.development_time`. Selects
    /// the nearest entry of the profile's family; `None` picks the
    /// floor-middle entry. Ignored by colour profiles.
    #[serde(default)]
    pub development_time: Option<f64>,
    #[serde(default)]
    pub grain: GrainParams,
    #[serde(default)]
    pub halation: HalationParams,
    #[serde(default)]
    pub dir_couplers: DirCouplersParams,
    #[serde(default)]
    pub glare: GlareParams,
    /// Film counterpart of the print-curve morph — forward-port of upstream
    /// experimental's `film_render.chemistry` (minus `development_time`,
    /// above), which replaced the old `density_curve_gamma`. The curves are
    /// always re-evaluated from the fitted model; inactive or identity
    /// settings reproduce it. See `Pipeline::apply_film_curves_morph`.
    #[serde(default)]
    pub density_curves_morph: CurvesMorphParams,
    #[serde(default)]
    pub base: FilmBaseParams,
    /// How a scanned negative is read back to film density on the
    /// convert-film route ([`WorkflowParams::converts_film`]).
    #[serde(default)]
    pub convert: ConvertFilmParams,
}

impl Default for FilmRenderingParams {
    fn default() -> Self {
        Self {
            development_time: None,
            grain: GrainParams::default(),
            halation: HalationParams::default(),
            dir_couplers: DirCouplersParams::default(),
            glare: GlareParams::default(),
            density_curves_morph: CurvesMorphParams::default(),
            base: FilmBaseParams::default(),
            convert: ConvertFilmParams::default(),
        }
    }
}

/// Per-channel (Red/Cyan or Blue/Yellow) density-space crossover curve
/// centered at the frame's metered midtone density `d_mid`.
///
/// Inside `[u_lo, u_hi]` (`u = d - d_mid`), `delta(u) = a * u + b * u^2` so
/// midtones (`d = d_mid`) are strictly invariant. Below `d_lo = d_mid + u_lo`,
/// continues along the shadow tangent and transitions smoothly via a C1
/// quadratic bridge to `(0, 0)` with slope bounded in `[0.35, 2.50]` so bare
/// film rebate `[0, 0, 0]` stays strictly zero and thin fog is never amplified.
/// Above `d_hi = d_mid + u_hi`, continues along the highlight tangent slope.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConvertCastChannel {
    pub d_mid: f64,
    pub a: f64,
    pub b: f64,
    pub u_lo: f64,
    pub u_hi: f64,
}

/// Frozen 3-band neutral-axis crossover measurement for a real negative scan.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConvertCastFit {
    /// Measurement confidence in `[0.0, 1.0]`; `0.0` disables crossover correction.
    pub confidence: f64,
    /// Cyan (red-sensitive) layer crossover correction relative to green.
    pub r: ConvertCastChannel,
    /// Yellow (blue-sensitive) layer crossover correction relative to green.
    pub b: ConvertCastChannel,
}

/// `film_render.convert`, upstream experimental's `ConvertFilmParams`
/// (`runtime/params_schema.py`, 28bf883): reading a scan of a real negative
/// back to film density. See [`crate::convert`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ConvertFilmParams {
    /// The light the negative was photographed or scanned on, as a
    /// [`crate::illuminants::standard_illuminant`] name. A physical input,
    /// not a creative one: the film base is the creative lever.
    pub scan_illuminant: String,
    /// Aligns the scan's level with the model's (a flat gain on the input).
    /// Detecting the base sets it.
    pub exposure_compensation_ev: f64,
    /// The brightest `100 - base_percentile` % of the frame is taken as the
    /// clear film when the base is detected.
    pub base_percentile: f64,
    /// A 3×3 device-correction matrix, nine numbers row-major, applied to
    /// the input RGB before the inverse (`rgb @ calibration`). Anything
    /// that isn't nine finite numbers is the identity.
    pub calibration: String,
    /// Negs' own: a light frame (the bare light, shot with the scan's
    /// camera, lens and aperture) each scan is divided by as it is read, so
    /// the light's and the lens's falloff don't read as density
    /// ([`crate::flat_field`]). Empty is off. Always written, so the apps'
    /// defaults carry the key and an edit's light frame is kept on reopening.
    pub flat_field: String,
    /// Strength of automatic 3-band crossover removal (`0.0..=1.0`, default `0.5`).
    /// Has no effect until `cast_fit` is populated with `confidence > 0`.
    pub cast_removal: f32,
    /// Frozen per-frame 3-band crossover measurement (`negative::measure_cast`).
    pub cast_fit: Option<ConvertCastFit>,
}

impl Default for ConvertFilmParams {
    fn default() -> Self {
        Self {
            scan_illuminant: "D55".into(),
            exposure_compensation_ev: 0.0,
            base_percentile: 99.0,
            calibration: "1 0 0  0 1 0  0 0 1".into(),
            flat_field: String::new(),
            cast_removal: default_half(),
            cast_fit: None,
        }
    }
}

/// The routes a photograph can take through the stages, upstream
/// experimental's `WorkflowParams.route` spelling.
pub const ROUTE_PRINT: &str = "input > film > print > scan";
/// A scan of a real colour negative, read back to film density and printed.
pub const ROUTE_CONVERT_PRINT: &str = "input > convert-film > print > scan";

/// `workflow`, upstream experimental's `WorkflowParams`. Negs reads one
/// convert route from it; the filmed routes stay `io.scan_film`'s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkflowParams {
    pub route: String,
}

impl Default for WorkflowParams {
    fn default() -> Self {
        Self { route: ROUTE_PRINT.into() }
    }
}

impl WorkflowParams {
    /// The photograph is a scan of a real negative: converting replaces
    /// filming. Only the printed convert route is supported so far.
    pub fn converts_film(&self) -> bool {
        self.route == ROUTE_CONVERT_PRINT
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrintRenderingParams {
    /// Development time (minutes) for B&W print stocks (e.g. kodak_2302) —
    /// same semantics as `FilmRenderingParams::development_time`.
    #[serde(default)]
    pub development_time: Option<f64>,
    #[serde(default)]
    pub glare: GlareParams,
    #[serde(default)]
    pub density_curves_morph: CurvesMorphParams,
    #[serde(default)]
    pub base: PrintBaseParams,
}

impl Default for PrintRenderingParams {
    fn default() -> Self {
        Self {
            development_time: None,
            glare: GlareParams::default(),
            density_curves_morph: CurvesMorphParams::default(),
            base: PrintBaseParams::default(),
        }
    }
}

/// User-facing controls for the s023 density-curve morph (see
/// `crate::print_morph`), shared by the film and print curves. Kept in f64 —
/// the morph is a parity-sensitive f64 computation. `active` defaults to
/// `false`, matching upstream 0.3.4 — but note that (also matching upstream)
/// the print develop always evaluates the profile's fitted
/// `density_curves_model` when one is present; `active` only enables the
/// coupled-gamma morphing of that model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurvesMorphParams {
    #[serde(default)]
    pub active: bool,
    #[serde(default = "default_one_f64")]
    pub gamma_factor: f64,
    #[serde(default = "default_one_f64")]
    pub gamma_factor_fast: f64,
    #[serde(default = "default_one_f64")]
    pub gamma_factor_slow: f64,
    #[serde(default = "default_one_f64")]
    pub gamma_factor_red: f64,
    #[serde(default = "default_one_f64")]
    pub gamma_factor_green: f64,
    #[serde(default = "default_one_f64")]
    pub gamma_factor_blue: f64,
    #[serde(default)]
    pub developer_exhaustion: f64,
}

impl Default for CurvesMorphParams {
    fn default() -> Self {
        Self {
            active: false,
            gamma_factor: 1.0,
            gamma_factor_fast: 1.0,
            gamma_factor_slow: 1.0,
            gamma_factor_red: 1.0,
            gamma_factor_green: 1.0,
            gamma_factor_blue: 1.0,
            developer_exhaustion: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IoParams {
    /// Input RAW development only; independent of scanner white correction.
    #[serde(default)]
    pub raw_white_balance: spektrafilm_io::RawWhiteBalance,
    /// The RAW's embedded lens corrections. Off unless set: params from before
    /// it keep their geometry, so their crops stay where they were.
    #[serde(default)]
    pub lens_correction: spektrafilm_io::LensCorrection,
    /// How the loaders read a non-RAW file's values (see
    /// `spektrafilm_io::colour`). Params JSON without it, but with either
    /// field below, is read as manual: see [`infer_input_interpretation`].
    #[serde(default)]
    pub input_interpretation: spektrafilm_io::InputInterpretation,
    /// The colour space of the pipeline's input values, and whether they
    /// still carry its transfer function. A loaded file sets these to the
    /// engine's representation (linear sRGB) unless the interpretation is
    /// manual; see [`IoParams::apply_input_colour`].
    #[serde(default = "default_prophoto")]
    pub input_color_space: String,
    #[serde(default)]
    pub input_cctf_decoding: bool,
    #[serde(default = "default_srgb")]
    pub output_color_space: String,
    #[serde(default = "default_true")]
    pub output_cctf_encoding: bool,
    #[serde(default)]
    pub crop: bool,
    #[serde(default = "default_crop_center")]
    pub crop_center: [f32; 2],
    #[serde(default = "default_crop_size")]
    pub crop_size: [f32; 2],
    /// The legacy working-resolution factor. 1 unless `photo_long_side_px`
    /// is unset; never combined with it.
    #[serde(default = "default_one")]
    pub upscale_factor: f32,
    /// Image Size's Longest side: the cropped photograph's longest side in
    /// pixels, before borders and export reductions. The source is resized
    /// before the film so grain and halation develop at this size. `None`
    /// uses `upscale_factor`. See `spektrafilm_io::image_size`.
    #[serde(default)]
    pub photo_long_side_px: Option<u32>,
    #[serde(default)]
    pub scan_film: bool,
    #[serde(default)]
    pub output_gamut_compress: OutputGamutCompressParams,
    #[serde(default)]
    pub input_gamut_compress: InputGamutCompressParams,
    /// User-requested rotation in 90° clockwise steps (mod 4), applied
    /// to the final output image after the pipeline runs. This is on
    /// top of the EXIF orientation, which the loaders apply at decode
    /// time so the pipeline always sees an upright image.
    #[serde(default)]
    pub rotate_cw: i32,
    /// Mirrored left to right, after the crop and before `rotate_cw`, as a
    /// negative photographed from its base side needs. The crop stays in
    /// the unmirrored photograph's frame. A mirror top to bottom is this
    /// with a half turn.
    #[serde(default)]
    pub flip: bool,
}

impl Default for IoParams {
    fn default() -> Self {
        Self {
            raw_white_balance: spektrafilm_io::RawWhiteBalance::default(),
            lens_correction: spektrafilm_io::LensCorrection::default(),
            input_interpretation: spektrafilm_io::InputInterpretation::default(),
            input_color_space: "ProPhoto RGB".into(),
            input_cctf_decoding: false,
            output_color_space: "sRGB".into(),
            output_cctf_encoding: true,
            crop: false,
            crop_center: [0.5, 0.5],
            crop_size: [0.1, 0.1],
            upscale_factor: 1.0,
            photo_long_side_px: None,
            scan_film: false,
            output_gamut_compress: OutputGamutCompressParams::default(),
            input_gamut_compress: InputGamutCompressParams::default(),
            rotate_cw: 0,
            flip: false,
        }
    }
}

impl IoParams {
    /// Sets the pipeline's input fields for an image the loader read as
    /// `colour`: the engine's representation (linear sRGB, unclamped), unless
    /// the values were passed through for these fields (manual mode).
    pub fn apply_input_colour(&mut self, colour: &spektrafilm_io::InputColour) {
        if colour.linear_srgb {
            self.input_color_space = "sRGB".into();
            self.input_cctf_decoding = false;
        }
    }
}

/// Params JSON (a whole params object, or one with an `io` object) from
/// before `io.input_interpretation`: if it sets `io.input_color_space` or
/// `io.input_cctf_decoding`, those described its input files, so it keeps
/// that meaning (manual); otherwise files are read automatically. Params
/// that state an interpretation are left alone. The apps always send one
/// (the defaults carry it), so their saved sessions read files
/// automatically.
pub fn infer_input_interpretation(params: &mut serde_json::Value) {
    let Some(io) = params.get_mut("io").and_then(|io| io.as_object_mut()) else { return };
    if !io.contains_key("input_interpretation")
        && (io.contains_key("input_color_space") || io.contains_key("input_cctf_decoding"))
    {
        io.insert(
            "input_interpretation".into(),
            serde_json::to_value(spektrafilm_io::InputInterpretation::manual()).expect("serializable"),
        );
    }
}

/// Input gamut compression config — mirrors upstream `InputGamutCompressSpec`.
/// Baked into the tc_lut at build time, so the per-pixel path stays
/// compression-agnostic. `"xy"` applies the ACES-RGC-style radial compression
/// toward the boundary; `algorithm = "off"` passes input chromaticities
/// through unchanged. The defaults are experimental 28bf883's: the inscribed
/// hull at detail 5, a D65 center and the ACES RGC knee `(0.815, 1, 1.2)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InputGamutCompressParams {
    #[serde(default = "default_xy")]
    pub algorithm: String,
    #[serde(default = "default_input_gamut_knee")]
    pub knee: [f32; 3],
    /// `"inscribed_hull"`, a smooth hull inside the spectral locus, or
    /// `"locus"`, the raw locus polygon (upstream main's boundary).
    #[serde(default = "default_gamut_boundary")]
    pub boundary: String,
    /// Gaussian Fourier width (modes kept) for the inscribed hull.
    #[serde(default = "default_hull_detail")]
    pub hull_detail: f64,
    /// `"D65"`, experimental's fixed compression center, or `"reference"`,
    /// the upsampler's reference white (upstream main).
    #[serde(default = "default_gamut_center")]
    pub center: String,
}

impl Default for InputGamutCompressParams {
    fn default() -> Self {
        Self {
            algorithm: "xy".into(),
            knee: default_input_gamut_knee(),
            boundary: default_gamut_boundary(),
            hull_detail: default_hull_detail(),
            center: default_gamut_center(),
        }
    }
}

/// Output gamut compression config — mirrors upstream `OutputGamutCompressSpec`.
/// `"oklch"` (the default, as in experimental 28bf883) applies the OkLCh
/// chroma knee + one-sided lightness roll-off; `"off"` passes RGB through
/// unchanged.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputGamutCompressParams {
    #[serde(default = "default_oklch")]
    pub algorithm: String,
    #[serde(default = "default_output_gamut_knee")]
    pub knee: [f32; 3],
    #[serde(default = "default_gamut_lightness")]
    pub lightness_compression: Option<[f32; 3]>,
}

impl Default for OutputGamutCompressParams {
    fn default() -> Self {
        Self {
            algorithm: default_oklch(),
            knee: default_output_gamut_knee(),
            lightness_compression: default_gamut_lightness(),
        }
    }
}

fn default_xy() -> String {
    "xy".into()
}
fn default_gamut_boundary() -> String {
    "inscribed_hull".into()
}
fn default_hull_detail() -> f64 {
    5.0
}
fn default_gamut_center() -> String {
    "D65".into()
}
fn default_oklch() -> String {
    "oklch".into()
}
fn default_input_gamut_knee() -> [f32; 3] {
    [0.815, 1.0, 1.2]
}
fn default_output_gamut_knee() -> [f32; 3] {
    [0.95, 1.0, 1.6]
}
fn default_gamut_lightness() -> Option<[f32; 3]> {
    Some([0.95, 1.0, 1.6])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SettingsParams {
    #[serde(default = "default_hanatos")]
    pub rgb_to_raw_method: String,
    #[serde(default = "default_true")]
    pub apply_hanatos2025_adaptation_window: bool,
    #[serde(default)]
    pub apply_hanatos2025_adaptation_surface: bool,
    #[serde(default)]
    pub spectral_gaussian_blur: f32,
    #[serde(default)]
    pub use_enlarger_lut: bool,
    #[serde(default)]
    pub use_scanner_lut: bool,
    /// Process CPU grain channels sequentially to reduce peak memory.
    /// The GUI applies this only to exports; previews keep parallel grain.
    #[serde(default)]
    pub serial_grain: bool,
    #[serde(default = "default_17")]
    pub lut_resolution: u32,
    #[serde(default)]
    pub use_fast_stats: bool,
    #[serde(default = "default_640")]
    pub preview_max_size: u32,
    #[serde(default)]
    pub preview_mode: bool,
    #[serde(default = "default_true")]
    pub neutral_print_filters_from_database: bool,
    /// Use CAT16 (instead of CAT02) for the input RGB→tc chromatic adaptation
    /// that feeds the Hanatos spectral upsampling. Default true matches
    /// upstream 0.3.4 (`_rgb_to_tc_b` hard-codes CAT16); false restores the
    /// CAT02 0.3.2 behavior.
    #[serde(default = "default_true")]
    pub use_cat16: bool,
    /// How the scan's white reaches an output colour space whose white is
    /// not D65 (ProPhoto RGB, DCI-P3, ACES); see [`OutputAdaptation`].
    #[serde(default)]
    pub output_adaptation: OutputAdaptation,
    /// Input values no light can produce, at the spectral model's input; see
    /// [`SpectralBoundary`].
    #[serde(default)]
    pub spectral_boundary: SpectralBoundary,
}

/// The engine's input is linear and unclamped, so it can hold colours beyond
/// the xy triangle (wide camera gamuts such as V-Gamut or DaVinci Wide
/// Gamut, and noise) and no light at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpectralBoundary {
    /// No exposure for X + Y + Z <= 0 or non-finite values; a chromaticity
    /// beyond the triangle moves toward the white onto it at the same
    /// X + Y + Z (see `spektrafilm_math::spectral::adapted_xyz_to_tc_b`).
    /// Values with no negative X, Y or Z are unaffected.
    #[default]
    Guard,
    /// Upstream's arithmetic, which folds x > 1 back inside the triangle. For
    /// reference comparisons.
    Upstream,
}

/// The scan is adapted from its viewing illuminant's white with CAT02 (as
/// upstream does), and is then encoded in the output colour space.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputAdaptation {
    /// CAT02 to D65, the white the photograph is judged in, then Bradford to
    /// the output space's white, as an ICC-managed viewer undoes it: the same
    /// edit looks the same in every output space (within each gamut). Outputs
    /// with a D65 white (sRGB, Display P3, Adobe RGB, Rec. 2020) are
    /// unaffected.
    #[default]
    ViaD65,
    /// Upstream: CAT02 straight to the output space's white. A ProPhoto RGB
    /// file then differs from the sRGB one by up to ~1.4 ΔE00 once a viewer
    /// adapts it back to D65. For reference comparisons.
    Direct,
}

impl Default for SettingsParams {
    fn default() -> Self {
        Self {
            rgb_to_raw_method: "hanatos2025".into(),
            apply_hanatos2025_adaptation_window: true,
            apply_hanatos2025_adaptation_surface: false,
            spectral_gaussian_blur: 0.0,
            use_enlarger_lut: false,
            use_scanner_lut: false,
            serial_grain: false,
            lut_resolution: 17,
            use_fast_stats: false,
            preview_max_size: 640,
            preview_mode: false,
            neutral_print_filters_from_database: true,
            use_cat16: true,
            output_adaptation: OutputAdaptation::ViaD65,
            spectral_boundary: SpectralBoundary::Guard,
        }
    }
}

/// Top-level runtime parameters. Combines all sub-parameter groups.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeParams {
    /// Scene preparation before the film model; see [`crate::prep`].
    #[serde(default)]
    pub prep: crate::prep::PrepParams,
    #[serde(default)]
    pub camera: CameraParams,
    #[serde(default)]
    pub enlarger: EnlargerParams,
    #[serde(default)]
    pub scanner: ScannerParams,
    #[serde(default)]
    pub film_render: FilmRenderingParams,
    #[serde(default)]
    pub print_render: PrintRenderingParams,
    #[serde(default)]
    pub io: IoParams,
    #[serde(default)]
    pub settings: SettingsParams,
    /// Finishing edits on the scan; see [`crate::post`].
    #[serde(default)]
    pub post: crate::post::PostParams,
    /// Finishing post-crop vignette; see [`spektrafilm_io::vignette`].
    #[serde(default)]
    pub vignette: spektrafilm_io::vignette::VignetteParams,
    #[serde(default)]
    pub workflow: WorkflowParams,
    /// Direct lab-scanner output (bypassing paper printing); see [`crate::lab_scan`].
    #[serde(default)]
    pub lab_scan: LabScanParams,
}

/// Which lab scanner look renders the developed film when `lab_scan.active` is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabScannerModel {
    #[default]
    Frontier,
    Noritsu,
    Neutral,
}

impl LabScannerModel {
    pub const ALL: [Self; 3] = [Self::Frontier, Self::Noritsu, Self::Neutral];

    pub fn id(self) -> &'static str {
        match self {
            Self::Frontier => "frontier",
            Self::Noritsu => "noritsu",
            Self::Neutral => "neutral",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Frontier => "Frontier",
            Self::Noritsu => "Noritsu",
            Self::Neutral => "Neutral",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "frontier" => Some(Self::Frontier),
            "noritsu" => Some(Self::Noritsu),
            "neutral" => Some(Self::Neutral),
            _ => None,
        }
    }
}

/// Per-frame auto metering mode for lab scans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabAutoBalance {
    /// No automatic per-frame metering; preserve the film's exposure as-is.
    #[default]
    Off,
    /// Auto-meter frame density only; keep scene colour temperature and casts.
    Density,
    /// Auto-meter both density and colour cast (foliage/sky-safe).
    Color,
}

impl LabAutoBalance {
    pub fn id(self) -> &'static str {
        match self {
            Self::Density => "density",
            Self::Color => "color",
            Self::Off => "off",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "density" => Some(Self::Density),
            "color" | "colour" => Some(Self::Color),
            "off" | "none" => Some(Self::Off),
            _ => None,
        }
    }
}

/// Minilab operator keypad offsets in clicks (stored as floats so neutral
/// pickers and smooth scrubbing stay exact).
///
/// Sign matches a real minilab console (e.g. SP-3000): `+c/+m/+y` turns the
/// photograph more cyan/magenta/yellow (removing red/green/blue light), and
/// `+d` makes the photograph darker (more density).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LabKeysParams {
    #[serde(default)]
    pub c: f32,
    #[serde(default)]
    pub m: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub d: f32,
}

impl LabKeysParams {
    pub fn is_zero(&self) -> bool {
        self.c == 0.0 && self.m == 0.0 && self.y == 0.0 && self.d == 0.0
    }
}

/// Optional per-parameter overrides on top of the selected scanner's look.
/// `None` inherits the scanner's own value for the current film type.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LabTuningParams {
    #[serde(default)]
    pub gamma: Option<f32>,
    #[serde(default)]
    pub white: Option<f32>,
    #[serde(default)]
    pub black: Option<f32>,
    #[serde(default)]
    pub shoulder: Option<f32>,
    #[serde(default)]
    pub toe: Option<f32>,
    /// Subtractive colour saturation (`1.0` = neutral, `0.0..=2.0`).
    #[serde(default)]
    pub saturation: Option<f32>,
    /// Density-space saturation damping / vibrance (`0.0..=1.0`).
    #[serde(default)]
    pub sat_damping: Option<f32>,
    /// Skin-tone saturation protection (`0.0..=1.0`).
    #[serde(default)]
    pub skin_protect: Option<f32>,
    /// Blue/violet saturation protection (`0.0..=1.0`).
    #[serde(default)]
    pub blue_protect: Option<f32>,
    /// Deep-shadow colour drain toward neutral (`0.0..=1.0`).
    #[serde(default)]
    pub shadow_desat: Option<f32>,
    /// Near-white highlight colour drain toward neutral (`0.0..=1.0`).
    #[serde(default)]
    pub highlight_desat: Option<f32>,
    /// Apply subtractive saturation before the soft-clip curve so saturated
    /// highlights roll off smoothly into creamy pastels.
    #[serde(default)]
    pub sat_in_film: Option<bool>,
    #[serde(default)]
    pub shadow_tint: Option<[f32; 3]>,
    #[serde(default)]
    pub midtone_tint: Option<[f32; 3]>,
    #[serde(default)]
    pub highlight_tint: Option<[f32; 3]>,
}

impl LabTuningParams {
    pub fn is_modified(&self) -> bool {
        self.gamma.is_some()
            || self.white.is_some()
            || self.black.is_some()
            || self.shoulder.is_some()
            || self.toe.is_some()
            || self.saturation.is_some()
            || self.sat_damping.is_some()
            || self.skin_protect.is_some()
            || self.blue_protect.is_some()
            || self.shadow_desat.is_some()
            || self.highlight_desat.is_some()
            || self.sat_in_film.is_some()
            || self.shadow_tint.is_some()
            || self.midtone_tint.is_some()
            || self.highlight_tint.is_some()
    }
}

/// Direct lab-scanner output settings. When `active` is true, lab scanning
/// takes precedence over `io.scan_film` and paper printing is skipped.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LabScanParams {
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub scanner: LabScannerModel,
    #[serde(default)]
    pub keys: LabKeysParams,
    /// Overall contrast clicks (Soft ↔ Hard, `1.08^contrast` on γ).
    #[serde(default)]
    pub contrast: f32,
    /// Midtone contrast clicks (`-5..=5`, variable-gamma punch pinned at
    /// mid-grey so blacks and whites stay anchored).
    #[serde(default)]
    pub midtone_contrast: f32,
    /// Highlight shoulder clicks (Soft ↔ Hard, `1.25^highlights` on `p_s`).
    #[serde(default)]
    pub highlights: f32,
    /// Shadow toe clicks (Soft ↔ Hard, `1.25^shadows` on `p_t`).
    #[serde(default)]
    pub shadows: f32,
    /// Local dynamic-range compression strength (`0..=1`); `None` uses the
    /// scanner's default for the film type.
    #[serde(default)]
    pub hypertone: Option<f32>,
    #[serde(default)]
    pub auto: LabAutoBalance,
    #[serde(default)]
    pub tuning: LabTuningParams,
}

impl Default for RuntimeParams {
    fn default() -> Self {
        Self {
            prep: crate::prep::PrepParams::default(),
            camera: CameraParams::default(),
            enlarger: EnlargerParams::default(),
            scanner: ScannerParams::default(),
            film_render: FilmRenderingParams::default(),
            print_render: PrintRenderingParams::default(),
            io: IoParams::default(),
            settings: SettingsParams::default(),
            post: crate::post::PostParams::default(),
            vignette: spektrafilm_io::vignette::VignetteParams::default(),
            workflow: WorkflowParams::default(),
            lab_scan: LabScanParams::default(),
        }
    }
}

/// Fields that hold `null` but default to a value, so the dotted paths
/// below don't find them in the default params: a Langmuir knee of `null`
/// is infinity (the linear law), and `null` lightness compression is off.
/// `[*]` stands for every element of an array.
const NULLABLE_WITH_VALUE: [&str; 3] = [
    "film_render.dir_couplers.langmuir_donor_k_rgb[*]",
    "film_render.dir_couplers.langmuir_receiver_k_rgb[*]",
    "io.output_gamut_compress.lightness_compression",
];

impl RuntimeParams {
    /// Every path where `null` is a value rather than "missing", as dotted
    /// paths: the fields that default to `null` (stock presets, development
    /// times, Image Size) and [`NULLABLE_WITH_VALUE`]. The apps keep a saved
    /// `null` there when they restore a session over newer defaults.
    pub fn nullable_paths() -> Vec<String> {
        fn walk(value: &serde_json::Value, path: &str, out: &mut Vec<String>) {
            match value {
                serde_json::Value::Null => out.push(path.to_owned()),
                serde_json::Value::Object(map) => {
                    for (key, child) in map {
                        let path = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                        walk(child, &path, out);
                    }
                }
                _ => {}
            }
        }
        let defaults = serde_json::to_value(Self::default()).expect("RuntimeParams serializes");
        let mut paths = Vec::new();
        walk(&defaults, "", &mut paths);
        paths.extend(NULLABLE_WITH_VALUE.iter().map(|path| path.to_string()));
        paths.sort();
        paths
    }
}

// Default value helpers
fn default_bpm() -> String {
    "black_pro_mist".into()
}
fn default_half() -> f32 {
    0.5
}
fn default_one() -> f32 {
    1.0
}
fn default_true() -> bool {
    true
}
fn default_center_weighted() -> String {
    "center_weighted".into()
}
fn default_35() -> f32 {
    35.0
}
fn default_no_color_filter() -> String {
    crate::color_filters::NO_COLOR_FILTER.into()
}
fn default_th_kg3() -> String {
    "TH-KG3".into()
}
fn default_55() -> f32 {
    55.0
}
fn default_65() -> f32 {
    65.0
}
fn default_098() -> f32 {
    0.98
}
fn default_001() -> f32 {
    0.01
}
fn default_unsharp() -> [f32; 2] {
    [0.7, 0.7]
}
/// 40 µm: on 400-speed grain at 24 MP it leaves about a fifth of the colour
/// (`tests/chroma_denoise.rs`, `measure_grain`) without visible bleeding
/// at colour edges; larger radii take more but grey small colourful
/// details sooner.
fn default_chroma_noise_radius_um() -> f32 {
    40.0
}
fn default_03() -> f32 {
    0.3
}
fn default_4() -> f32 {
    4.0
}
fn default_3i() -> u32 {
    3
}
fn default_003() -> f32 {
    0.03
}
fn default_07() -> f32 {
    0.7
}
fn default_prophoto() -> String {
    "ProPhoto RGB".into()
}
fn default_srgb() -> String {
    "sRGB".into()
}
fn default_crop_center() -> [f32; 2] {
    [0.5, 0.5]
}
fn default_crop_size() -> [f32; 2] {
    [0.1, 0.1]
}
fn default_hanatos() -> String {
    "hanatos2025".into()
}
fn default_17() -> u32 {
    17
}
fn default_640() -> u32 {
    640
}

#[cfg(test)]
mod input_interpretation_tests {
    use super::*;
    use serde_json::json;
    use spektrafilm_io::InputMode;

    fn parse(mut value: serde_json::Value) -> RuntimeParams {
        infer_input_interpretation(&mut value);
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn legacy_input_fields_keep_their_meaning() {
        let p = parse(json!({"io": {"input_color_space": "sRGB", "input_cctf_decoding": false}}));
        assert_eq!(p.io.input_interpretation.mode, InputMode::Manual);
        assert_eq!(p.io.input_color_space, "sRGB");
        assert_eq!(parse(json!({"io": {"input_cctf_decoding": true}})).io.input_interpretation.mode, InputMode::Manual);
    }

    #[test]
    fn params_without_input_fields_read_files_automatically() {
        assert_eq!(parse(json!({})).io.input_interpretation.mode, InputMode::Auto);
        assert_eq!(parse(json!({"io": {"scan_film": true}})).io.input_interpretation.mode, InputMode::Auto);
        assert_eq!(RuntimeParams::default().io.input_interpretation.mode, InputMode::Auto);
    }

    #[test]
    fn a_stated_interpretation_wins() {
        // What the apps send: their defaults carry an interpretation, and an
        // old session's input fields come along without effect.
        let p = parse(json!({"io": {
            "input_interpretation": {"mode": "auto", "color_space": "sRGB", "linear": false},
            "input_color_space": "ProPhoto RGB", "input_cctf_decoding": false,
        }}));
        assert_eq!(p.io.input_interpretation.mode, InputMode::Auto);
        let p = parse(json!({"io": {"input_interpretation": {"mode": "assume", "color_space": "Display P3"}}}));
        assert_eq!(p.io.input_interpretation, spektrafilm_io::InputInterpretation::assume("Display P3", false));
    }

    #[test]
    fn lens_correction_is_off_for_params_without_it() {
        let io: IoParams = serde_json::from_str("{}").unwrap();
        assert!(!io.lens_correction.enabled);
        let io: IoParams = serde_json::from_str(r#"{"lens_correction": {"enabled": true}}"#).unwrap();
        assert!(io.lens_correction.enabled);
    }

    #[test]
    fn loaded_colour_sets_the_pipeline_input() {
        let mut io = IoParams::default();
        io.apply_input_colour(&spektrafilm_io::InputColour::raw("rawler"));
        assert_eq!((io.input_color_space.as_str(), io.input_cctf_decoding), ("sRGB", false));
        // Manual pass-through leaves the fields to the params.
        let dir = std::env::temp_dir().join(format!("negs-io-manual-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("in.tiff");
        let img = spektrafilm_math::image::ImageBuf::new(2, 2);
        spektrafilm_io::save::save_image(&img, &path, None).unwrap();
        let loaded = spektrafilm_io::load_image_colour(
            &path,
            spektrafilm_io::Formats::Any,
            Default::default(),
            Default::default(),
            &spektrafilm_io::InputInterpretation::manual(),
        )
        .unwrap();
        let mut io = IoParams { input_color_space: "ACES2065-1".into(), input_cctf_decoding: true, ..IoParams::default() };
        io.apply_input_colour(&loaded.colour);
        assert_eq!((io.input_color_space.as_str(), io.input_cctf_decoding), ("ACES2065-1", true));
        std::fs::remove_dir_all(&dir).ok();
    }
}
