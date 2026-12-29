// Stochastic grain generation: upstream experimental's multilayer model.
//
// Port of `spektrafilm/model/grain.py` (`apply_grain` and its helpers) and
// `apply_multiplicative_unsharp_mask` (`model/diffusion.py`) at experimental
// 28bf883. Every emulsion sub-layer of every channel draws a compound
// Poisson-binomial grain field from its own density, blurred by its dye
// clouds; the layers sum to the channel's density. The sum then gets the
// lognormal micro-structure, the pixel blur and the mass-conserving
// multiplicative unsharp mask, and the density floor is removed. A
// single-layer density model is the one-sub-layer case.
//
// Grain is random, so Rust can't match Python pixel for pixel: experimental
// draws from numba's per-thread RNG (`use_fast_stats=True`). The samplers here
// are numpy's exact `rk_poisson` / `rk_binomial` on MT19937 streams seeded
// `ch + 10·sub-layer`, as Python's `use_fast_stats=False` path seeds them.
// `tests/grain_statistics.rs` (spektrafilm-core) checks the statistics against
// Python.

use rayon::prelude::*;
use spektrafilm_math::gaussian;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::numpy_rng::{GaussRng, rk_binomial, rk_poisson};
use spektrafilm_math::precision::{Scalar, ZERO, from_f64, to_f64};
use web_time::Instant;

fn stage_timings_enabled() -> bool {
    std::env::var_os("SPEKTRAFILM_STAGE_TIMINGS").is_some()
}

fn print_stage_timing(enabled: bool, stage: &str, start: Instant) {
    if enabled {
        eprintln!("stage {stage}: {} ms", start.elapsed().as_millis());
    }
}

/// Sub-layers the GPU passes support. Upstream's profiles have three; the
/// Negs-only `kodak_trix400_d76_8min` has four.
pub const MAX_SUB_LAYERS: usize = 4;

/// "RMS granularity" is σ_D × 1000 through a 48 µm circular aperture at net
/// density 1.0 (ISO 6328), upstream `_RMS_APERTURE_*`.
pub const RMS_APERTURE_DIAMETER_UM: f64 = 48.0;
pub const RMS_APERTURE_AREA_UM2: f64 =
    std::f64::consts::PI * (RMS_APERTURE_DIAMETER_UM / 2.0) * (RMS_APERTURE_DIAMETER_UM / 2.0);

/// Grain parameters with every per-stock value resolved (the stock preset
/// applied, B&W stocks broadcast from channel 0). Mirrors upstream
/// `GrainParams` after `digest_params`.
#[derive(Debug, Clone, PartialEq)]
pub struct GrainSettings {
    /// Per channel, σ_D × 1000 at the 48 µm aperture, net density 1.0.
    pub rms_granularity: [f64; 3],
    pub density_min: [f64; 3],
    pub uniformity: [f64; 3],
    /// Relative particle area per sub-layer, coarsest = 1.
    pub particle_scale_sublayers: [f64; 3],
    /// Pixel blur σ in pixels.
    pub blur: f64,
    pub mult_usm_sigma: f64,
    pub mult_usm_amount: f64,
    pub blur_dye_clouds_um: f64,
    /// (blur in µm, clump size in nm).
    pub micro_structure: [f64; 2],
    /// Opt-in physical hexagonal/tabular silver halide crystal lattice model.
    pub crystal_grain: bool,
    /// Overall grain strength multiplier (`0..=2`, default `1.0`).
    pub amount: f64,
    /// Cross-channel grain coupling fraction in `[0, 1]`; `0` is upstream's
    /// independent per-channel streams. Ignored on monochrome (B&W) stocks.
    pub luma_grain: f64,
    /// Multi-scale clumping spread in `[0, 1]`; `0` is off (upstream).
    pub clump_spread: f64,
    /// Coarse clump blur radius as a multiple of grain blur (`1.5..=16.0`,
    /// default `4.0`). Only used while `clump_spread > 0`.
    pub clump_range: f64,
    /// Share of grain variance shifted into sparse neutral bright specks
    /// (`[0, 1]`; `0` is off).
    pub sparkle: f64,
    /// Active scanner unsharp mask `(sigma_px, amount)` if on, so clumping
    /// weights preserve RMS after both grain USM and scanner USM.
    pub scan_usm: Option<[f64; 2]>,
    /// The scanner's lens blur σ, 0 when off. Only a reduced frame's noise
    /// reads it.
    pub scan_blur: f64,
    /// The frame's size over the export's ([`crate::preview_scale`]); the pixel
    /// lengths above are the export's.
    pub pixel_scale: f64,
}

impl GrainSettings {
    /// The pixel blur σ in this frame's pixels.
    fn blur_px(&self) -> f64 {
        crate::preview_scale::sigma(self.blur, self.pixel_scale)
    }

    /// The multiplicative unsharp mask's σ in this frame's pixels.
    fn mult_usm_px(&self) -> f64 {
        crate::preview_scale::sigma(self.mult_usm_sigma, self.pixel_scale)
    }
}

/// The density curves the grain reads.
#[derive(Debug, Clone)]
pub struct GrainCurves {
    /// The normalized total curves `develop` maps exposure through
    /// (`density_curves - nanmin`), `[sample][channel]`.
    pub total: Vec<[f64; 3]>,
    pub n_layers: usize,
    /// Per-sub-layer curves, `[sample][sub-layer][channel]` flattened as
    /// `sample * n_layers + layer` (upstream `density_curves_layers`).
    pub layers: Vec<[f64; 3]>,
}

impl GrainCurves {
    /// `layers[sample][sub-layer]`, one entry per sample of `total`.
    pub fn new(total: Vec<[f64; 3]>, layers: &[Vec<[f64; 3]>]) -> Self {
        assert_eq!(layers.len(), total.len(), "one layer row per curve sample");
        let n_layers = layers.first().map_or(0, Vec::len);
        assert!(n_layers > 0 && layers.iter().all(|row| row.len() == n_layers));
        Self { total, n_layers, layers: layers.concat() }
    }

    /// A single-layer density model: the total curve is the only sub-layer
    /// (upstream `density_curves[:, None, :]`).
    pub fn single_layer(total: Vec<[f64; 3]>) -> Self {
        let layers = total.clone();
        Self { total, n_layers: 1, layers }
    }

    pub fn layer(&self, sample: usize, layer: usize) -> [f64; 3] {
        self.layers[sample * self.n_layers + layer]
    }

    pub fn n_samples(&self) -> usize {
        self.total.len()
    }
}

/// Per (sub-layer, channel) grain parameters (upstream `_layer_grain_params`).
#[derive(Debug, Clone, PartialEq)]
pub struct LayerGrainParams {
    /// Density floor per sub-layer, `fraction · density_min`.
    pub density_min_layers: Vec<[f64; 3]>,
    /// Absolute (floor-inclusive) maximum density per sub-layer.
    pub density_max_layers: Vec<[f64; 3]>,
    /// Grains per pixel. Infinite when the channel's RMS granularity is 0:
    /// the noise-free limit, which develops the layer's mean density.
    pub n_particles_per_pixel: Vec<[f64; 3]>,
    /// Coarsest-sub-layer particle area in µm² (upstream
    /// `_coarsest_area_from_curves`).
    pub coarsest_area_um2: [f64; 3],
    pub particle_scale_sublayers: Vec<f64>,
    /// In a reduced frame, what `n_particles_per_pixel` was multiplied by to
    /// give its noise the averaged export's RMS ([`crate::preview_scale`]).
    pub preview_particles: Option<Vec<[f64; 3]>>,
}

impl LayerGrainParams {
    pub fn n_layers(&self) -> usize {
        self.density_max_layers.len()
    }

    /// Optical density of one grain, `Dmax / N`.
    pub fn od_particle(&self, layer: usize, ch: usize) -> f64 {
        let npp = self.n_particles_per_pixel[layer][ch];
        if npp.is_finite() && npp > 0.0 {
            self.density_max_layers[layer][ch] / npp
        } else {
            0.0
        }
    }

    /// Dye-cloud blur σ in pixels. Upstream blurs each sub-layer by
    /// `blur_dye_clouds_um · sqrt(od_particle)` (as written there, in pixels).
    pub fn dye_cloud_sigma(&self, blur_dye_clouds_um: f64, layer: usize, ch: usize) -> f64 {
        let od = self.od_particle(layer, ch) * self.preview_particles.as_ref().map_or(1.0, |p| p[layer][ch]);
        blur_dye_clouds_um * od.sqrt()
    }

    /// [`Self::dye_cloud_sigma`] in the export's pixels.
    fn dye_cloud_sigma_export(&self, settings: &GrainSettings, layer: usize, ch: usize) -> f64 {
        let sigma = self.dye_cloud_sigma(settings.blur_dye_clouds_um, layer, ch);
        if settings.pixel_scale < 1.0 { sigma / settings.pixel_scale } else { sigma }
    }
}

/// Upstream truncates `particle_scale_sublayers` to the model's sub-layers.
/// For models with more sub-layers than the three scales (the Negs-only
/// four-layer Tri-X), the extra layers repeat the finest scale.
pub fn sublayer_scales(scales: [f64; 3], n_layers: usize) -> Vec<f64> {
    (0..n_layers).map(|l| scales[l.min(2)]).collect()
}

fn nan_to_num(v: f64) -> f64 {
    if v.is_nan() {
        0.0
    } else if v == f64::INFINITY {
        f64::MAX
    } else if v == f64::NEG_INFINITY {
        f64::MIN
    } else {
        v
    }
}

/// Upstream `_coarsest_area_from_curves`: the coarsest-sub-layer particle
/// area for which the realised multilayer peak RMS, maximised over the
/// curves, equals `rms_granularity`.
fn coarsest_area_from_curves(
    curves: &GrainCurves,
    density_min_layers: &[[f64; 3]],
    density_max_layers: &[[f64; 3]],
    fractions: &[[f64; 3]],
    scales: &[f64],
    uniformity: [f64; 3],
    rms_granularity: [f64; 3],
) -> [f64; 3] {
    let mut area = [0.0; 3];
    for ch in 0..3 {
        let mut peak = f64::NEG_INFINITY;
        for k in 0..curves.n_samples() {
            let mut s = 0.0;
            for l in 0..curves.n_layers {
                // A sub-layer without density has no grain (upstream would
                // produce NaN here; no shipped profile has one).
                if fractions[l][ch] == 0.0 {
                    continue;
                }
                let d_abs = nan_to_num(curves.layer(k, l)[ch]) + density_min_layers[l][ch];
                let weight = scales[l] / fractions[l][ch];
                s += weight * d_abs * (density_max_layers[l][ch] - uniformity[ch] * d_abs);
            }
            if s > peak {
                peak = s;
            }
        }
        let sigma_in = rms_granularity[ch] / 1000.0;
        area[ch] = sigma_in * sigma_in * RMS_APERTURE_AREA_UM2 / peak.max(1e-9);
    }
    area
}

/// Upstream `_layer_grain_params` on the curve-based path (`apply_grain`
/// always passes `density_curves_layers`).
pub fn layer_grain_params(
    curves: &GrainCurves,
    settings: &GrainSettings,
    pixel_size_um: f64,
) -> LayerGrainParams {
    let n_layers = curves.n_layers;
    // np.nanmax over the curve samples.
    let mut dmax_curves = vec![[f64::NEG_INFINITY; 3]; n_layers];
    for k in 0..curves.n_samples() {
        for (l, dmax) in dmax_curves.iter_mut().enumerate() {
            let v = curves.layer(k, l);
            for ch in 0..3 {
                if !v[ch].is_nan() && v[ch] > dmax[ch] {
                    dmax[ch] = v[ch];
                }
            }
        }
    }
    let mut total = [0.0; 3];
    for dmax in &dmax_curves {
        for ch in 0..3 {
            total[ch] += dmax[ch];
        }
    }
    let fractions: Vec<[f64; 3]> = dmax_curves
        .iter()
        .map(|d| std::array::from_fn(|ch| d[ch] / total[ch]))
        .collect();
    let density_min_layers: Vec<[f64; 3]> = fractions
        .iter()
        .map(|f| std::array::from_fn(|ch| f[ch] * settings.density_min[ch]))
        .collect();
    let density_max_layers: Vec<[f64; 3]> = dmax_curves
        .iter()
        .zip(&density_min_layers)
        .map(|(d, m)| std::array::from_fn(|ch| d[ch] + m[ch]))
        .collect();
    let scales = sublayer_scales(settings.particle_scale_sublayers, n_layers);
    let coarsest = coarsest_area_from_curves(
        curves,
        &density_min_layers,
        &density_max_layers,
        &fractions,
        &scales,
        settings.uniformity,
        settings.rms_granularity,
    );
    let pixel_area = pixel_size_um * pixel_size_um;
    let n_particles_per_pixel = fractions
        .iter()
        .zip(&scales)
        .map(|(f, &scale)| std::array::from_fn(|ch| pixel_area * f[ch] / (coarsest[ch] * scale)))
        .collect();
    let mut lp = LayerGrainParams {
        density_min_layers,
        density_max_layers,
        n_particles_per_pixel,
        coarsest_area_um2: coarsest,
        particle_scale_sublayers: scales,
        preview_particles: None,
    };
    if settings.pixel_scale < 1.0 {
        let particles = preview_particles(settings, &lp);
        for (n, p) in lp.n_particles_per_pixel.iter_mut().zip(&particles) {
            for ch in 0..3 {
                n[ch] *= p[ch];
            }
        }
        lp.preview_particles = Some(particles);
    }
    lp
}

/// The particle counts of a reduced frame over its film area's, `1 / gain²`:
/// its noise then has the RMS of the export's averaged down, after every
/// filter from the dye clouds to the scanner's sharpening. Finer grains, not a
/// weaker residual, so a frame without the grain mods stays on the plain path.
fn preview_particles(settings: &GrainSettings, lp: &LayerGrainParams) -> Vec<[f64; 3]> {
    let clump = export_clump_plan(settings, lp);
    let usm_grain = (settings.mult_usm_amount > 0.0 && settings.mult_usm_sigma > 0.0)
        .then_some([settings.mult_usm_sigma, settings.mult_usm_amount]);
    (0..lp.n_layers())
        .map(|l| {
            std::array::from_fn(|ch| {
                let filters = crate::preview_scale::NoiseFilters {
                    blurs: vec![
                        lp.dye_cloud_sigma_export(settings, l, ch),
                        settings.blur.max(0.0),
                        settings.scan_blur,
                    ],
                    unsharp: usm_grain.into_iter().chain(settings.scan_usm).collect(),
                    bands: clump.map_or(Vec::new(), |(ms, step_s, w)| {
                        let w = w[ch];
                        vec![(w[0], vec![]), (w[1], vec![ms]), (w[2], vec![ms, step_s])]
                    }),
                };
                crate::preview_scale::noise_gain(&filters, settings.pixel_scale).powi(-2)
            })
        })
        .collect()
}

/// Maps a channel's density onto its sub-layer densities: upstream
/// `interp_density_cmy_layers_channel`, a `fast_interp` from the total curve
/// (negated for positives, so it rises) to each sub-layer curve.
pub struct LayerInterp {
    xs: Vec<f64>,
    inv_dx: Vec<f64>,
    sign: f64,
}

/// Where a density falls on the total curve.
#[derive(Clone, Copy)]
pub enum CurvePosition {
    First,
    Last,
    Between(usize, f64),
}

impl LayerInterp {
    pub fn new(curves: &GrainCurves, ch: usize, positive: bool) -> Self {
        let sign = if positive { -1.0 } else { 1.0 };
        let xs: Vec<f64> = curves.total.iter().map(|row| sign * row[ch]).collect();
        let inv_dx = xs
            .windows(2)
            .map(|w| {
                let dx = w[1] - w[0];
                if dx != 0.0 { 1.0 / dx } else { 0.0 }
            })
            .collect();
        Self { xs, inv_dx, sign }
    }

    pub fn locate(&self, density: f64) -> CurvePosition {
        let x = self.sign * density;
        let k = self.xs.len();
        if x <= self.xs[0] {
            CurvePosition::First
        } else if x >= self.xs[k - 1] {
            CurvePosition::Last
        } else {
            // np.searchsorted(xs, x, side='right') - 1
            let low = self.xs.partition_point(|&v| v <= x) - 1;
            CurvePosition::Between(low, (x - self.xs[low]) * self.inv_dx[low])
        }
    }
}

/// The sub-layer density at a located position.
pub fn layer_density(
    curves: &GrainCurves,
    position: CurvePosition,
    layer: usize,
    ch: usize,
) -> f64 {
    match position {
        CurvePosition::First => curves.layer(0, layer)[ch],
        CurvePosition::Last => curves.layer(curves.n_samples() - 1, layer)[ch],
        CurvePosition::Between(low, t) => {
            let y0 = curves.layer(low, layer)[ch];
            let y1 = curves.layer(low + 1, layer)[ch];
            y0 + t * (y1 - y0)
        }
    }
}

/// Blur one plane in place (upstream `fast_gaussian_filter`; σ ≤ 0 is a copy).
fn blur_plane(plane: &mut Vec<Scalar>, width: u32, height: u32, sigma: f64) {
    if sigma > 0.0 {
        *plane = gaussian::gaussian_blur_channel(plane, width, height, sigma as f32);
    }
}

/// One sub-layer's grain from its absolute (floor-inclusive) density, in
/// place: upstream `layer_particle_model`, then the dye-cloud blur.
///
/// The compound Poisson-binomial draw: N_s ~ Poisson(N / sat) sensitised
/// grains, each developed with probability D / Dmax, scaled back by the
/// grain's optical density and the saturation factor. Like numpy, every
/// Poisson count of the plane is drawn before any binomial count.
#[allow(clippy::too_many_arguments)]
pub fn layer_particle_model(
    density: Vec<Scalar>,
    width: u32,
    height: u32,
    density_max: f64,
    n_particles_per_pixel: f64,
    grain_uniformity: f64,
    seed: u32,
    dye_cloud_sigma_px: f64,
) -> Vec<Scalar> {
    layer_particle_model_coupled(
        density,
        width,
        height,
        density_max,
        n_particles_per_pixel,
        grain_uniformity,
        seed,
        dye_cloud_sigma_px,
        0.0,
        0,
        0,
    )
}

/// [`layer_particle_model`] with optional cross-channel luma coupling:
/// uncoupled pixels keep the exact MT19937 Poisson-binomial draw (so nudging
/// luma grain from 0% to 1% only changes ~1% of pixels), while masked pixels
/// (`hash_uniform(idx, base_seed + 500 + 10·layer) < coupling`) draw from a
/// shared uniform via comonotonic inverse-CDF Poisson thinning.
#[allow(clippy::too_many_arguments)]
fn layer_particle_model_coupled(
    mut density: Vec<Scalar>,
    width: u32,
    height: u32,
    density_max: f64,
    n_particles_per_pixel: f64,
    grain_uniformity: f64,
    seed: u32,
    dye_cloud_sigma_px: f64,
    coupling: f64,
    layer_idx: u32,
    base_seed: u32,
) -> Vec<Scalar> {
    let dmax = density_max;
    let npp = n_particles_per_pixel;
    let probability_and_saturation = |d: Scalar| {
        let p = (to_f64(d) / dmax).clamp(1e-6, 1.0 - 1e-6);
        (p, 1.0 - p * grain_uniformity * (1.0 - 1e-6))
    };
    if !(npp.is_finite() && npp > 0.0) {
        // RMS granularity 0: infinitely many grains develop the mean exactly.
        for d in &mut density {
            *d = from_f64(probability_and_saturation(*d).0 * dmax);
        }
        return density;
    }
    let od_particle = dmax / npp;
    let mut rng = rand_mt::Mt::new(seed);
    let mask_key = base_seed.wrapping_add(500 + layer_idx * 10);
    let shared_key = base_seed.wrapping_add(300 + layer_idx * 10);
    // Counts stay far below u32::MAX (λ is at most a few thousand).
    let seeds: Vec<u32> = density
        .iter()
        .map(|&d| {
            let (_, sat) = probability_and_saturation(d);
            rk_poisson(&mut rng, npp / sat).min(u32::MAX as u64) as u32
        })
        .collect();
    for (idx, (d, &n)) in density.iter_mut().zip(&seeds).enumerate() {
        let (p, sat) = probability_and_saturation(*d);
        // Always advance the MT stream so uncoupled pixels never shift when
        // coupling moves off 0.
        let developed = rk_binomial(&mut rng, n as u64, p);
        if coupling > 0.0 && hash_uniform(idx as u32, mask_key) < coupling {
            let u = hash_uniform(idx as u32, shared_key);
            let coupled = poisson_icdf(u, npp * p / sat);
            *d = from_f64(coupled * od_particle * sat);
        } else {
            *d = from_f64((developed as f64) * od_particle * sat);
        }
    }
    drop(seeds);
    blur_plane(&mut density, width, height, dye_cloud_sigma_px);
    density
}

/// Upstream `add_micro_structure` on one channel: multiplicative lognormal
/// clumping with mean 1, when the clumps are at least 5 % of a pixel.
fn add_micro_structure(
    plane: &mut [Scalar],
    width: u32,
    height: u32,
    micro_structure: [f64; 2],
    pixel_size_um: f64,
    seed: u32,
) {
    let Some((sigma, blur_px)) = micro_structure_on(micro_structure, pixel_size_um) else {
        return;
    };
    let sigma2 = (sigma * sigma).ln_1p();
    let s = sigma2.sqrt();
    let mut rng = GaussRng::new(seed);
    let mut clumping: Vec<Scalar> = (0..plane.len())
        .map(|_| from_f64((rng.gauss() * s - 0.5 * sigma2).exp()))
        .collect();
    if blur_px > 0.4 {
        blur_plane(&mut clumping, width, height, blur_px);
    }
    for (v, c) in plane.iter_mut().zip(&clumping) {
        *v *= *c;
    }
}

/// A parallel f64 sum whose rounding doesn't depend on rayon's work
/// splitting: fixed chunks, then their sums in order. (A plain `par_iter().sum()`
/// regroups the additions from run to run.)
fn deterministic_sum(values: &[Scalar]) -> f64 {
    let chunks: Vec<f64> = values.par_chunks(1 << 14).map(|c| c.iter().map(|&v| to_f64(v)).sum::<f64>()).collect();
    chunks.iter().sum()
}

/// Upstream `apply_multiplicative_unsharp_mask` on one channel, in place:
/// `D' = D · (D / G_σ*D)^amount`, then one scale factor so the channel's
/// total density (its dye mass) is unchanged. The sums are image-global.
pub fn multiplicative_unsharp_mask(
    plane: &mut Vec<Scalar>,
    width: u32,
    height: u32,
    sigma: f64,
    amount: f64,
) {
    if sigma <= 0.0 || amount <= 0.0 {
        return;
    }
    const EPS: f64 = 1e-6;
    for v in plane.iter_mut() {
        *v = v.max(ZERO);
    }
    let mut blur = plane.clone();
    blur_plane(&mut blur, width, height, sigma);
    let mass = deterministic_sum(plane);
    let (eps, a, a1) = (from_f64(EPS), from_f64(amount), from_f64(1.0 + amount));
    blur.par_iter_mut().zip(plane.par_iter()).for_each(|(g, &d)| {
        *g = if d <= ZERO { ZERO } else { d.max(eps).powf(a1) / g.max(eps).powf(a) };
    });
    let sharpened = deterministic_sum(&blur);
    if sharpened > 0.0 {
        let scale = from_f64(mass / sharpened);
        blur.par_iter_mut().for_each(|v| *v *= scale);
    }
    *plane = blur;
}

const COS16: [f32; 16] = [
    1.0,
    0.980_785_28,
    0.923_879_53,
    0.831_469_61,
    0.707_106_78,
    0.555_570_23,
    0.382_683_43,
    0.195_090_32,
    0.0,
    -0.195_090_32,
    -0.382_683_43,
    -0.555_570_23,
    -0.707_106_78,
    -0.831_469_61,
    -0.923_879_53,
    -0.980_785_28,
];

const SIN16: [f32; 16] = [
    0.0,
    0.195_090_32,
    0.382_683_43,
    0.555_570_23,
    0.707_106_78,
    0.831_469_61,
    0.923_879_53,
    0.980_785_28,
    1.0,
    0.980_785_28,
    0.923_879_53,
    0.831_469_61,
    0.707_106_78,
    0.555_570_23,
    0.382_683_43,
    0.195_090_32,
];

/// Physical crystal-cluster lattice cell pitch in µm scaled to the stock's
/// granularity (`coarsest_area_um2 * sublayer_scale`).
#[inline]
pub fn crystal_cluster_um(coarsest_area_um2: f64, scale: f64) -> f32 {
    let area = (coarsest_area_um2 * scale).max(0.01);
    (area.sqrt() * 38.0).clamp(9.5, 30.0) as f32
}

/// Evaluates the jittered 3×3 anisotropic hexagonal crystal-cluster mosaic at
/// physical film coordinate `(x_um, y_um)` — transcendental-free CPU twin of
/// `grain_crystal.wgsl` with exact `E[z] = 0` and `Var(z) = 1`.
#[inline]
pub fn crystal_field(
    x_um: f32,
    y_um: f32,
    cell_um: f32,
    gu: f32,
    seed: u32,
    mono: bool,
) -> f32 {
    let inv_cell = 1.0 / cell_um.max(1.0);
    let u = x_um * inv_cell;
    let v = y_um * inv_cell;
    let ix = u.floor() as i32;
    let iy = v.floor() as i32;
    let spread = (1.0 - gu).clamp(0.03, 0.85);

    let mut w_g_sum = 0.0f32;
    let mut w2_sum = 0.0f32;
    let mut best_dist = 1e9f32;
    let mut best_g = 0.0f32;

    for dy in -1..=1 {
        for dx in -1..=1 {
            let cx = ix + dx;
            let cy = iy + dy;
            let h0 = splitmix32(
                seed ^ (cx as u32).wrapping_mul(0x9e37_79b1) ^ (cy as u32).wrapping_mul(0x85eb_ca77),
            );
            let jx = 0.14 + 0.72 * (((h0 & 0xffff) as f32 + 0.5) * (1.0 / 65536.0));
            let jy = 0.14 + 0.72 * (((h0 >> 16) as f32 + 0.5) * (1.0 / 65536.0));
            let rx = u - (cx as f32 + jx);
            let ry = v - (cy as f32 + jy);
            if rx.abs() > 1.50 || ry.abs() > 1.50 {
                continue;
            }

            let h1 = splitmix32(h0 ^ 0x27d4_eb2f);
            let size_u = (((h1 & 0xffff) as f32 + 0.5) * (1.0 / 65536.0)) - 0.5;
            let radius = (0.76 * (1.0 + size_u * spread * 1.35)).clamp(0.42, 1.15);

            let rot_idx = ((h1 >> 16) & 15) as usize;
            let ct = COS16[rot_idx];
            let st = SIN16[rot_idx];
            let lx = rx * ct + ry * st;
            let ly = -rx * st + ry * ct;
            let aspect = 1.0 + 0.42 * ((((h1 >> 20) & 0x0fff) as f32 + 0.5) * (1.0 / 4096.0));
            let ax = lx.abs();
            let ay = (ly * aspect).abs();
            let hex_d = (ax * 0.866_025_4 + ay * 0.5).max(ay);
            let dist = hex_d / radius;

            let h2 = splitmix32(h1 ^ 0x1656_67b1);
            let h3 = splitmix32(h2 ^ 0xd3a2_646c);
            let u0 = ((h2 & 0xffff) as f32 + 0.5) * (1.0 / 65536.0);
            let u1 = ((h2 >> 16) as f32 + 0.5) * (1.0 / 65536.0);
            let u2 = ((h3 & 0xffff) as f32 + 0.5) * (1.0 / 65536.0);
            let u3 = ((h3 >> 16) as f32 + 0.5) * (1.0 / 65536.0);
            let g_k = (u0 + u1 + u2 + u3 - 2.0) * 1.732_050_8;

            if dist < best_dist {
                best_dist = dist;
                best_g = g_k;
            }
            if dist < 1.0 {
                let t = 1.0 - dist;
                let w = if mono { t * t } else { t * t * (3.0 - 2.0 * t) };
                w_g_sum += w * g_k;
                w2_sum += w * w;
            }
        }
    }
    if w2_sum > 1e-12 {
        w_g_sum / w2_sum.sqrt()
    } else {
        best_g
    }
}

/// Computes the pre-filter variance-matching gain for one `(layer, ch)` of the
/// crystal-cluster mosaic so its post-filter RMS matches the default model's
/// white-noise RMS after dye-cloud blur, grain blur, unsharp mask, and clumps.
///
/// Exploits exact scale invariance of `crystal_field(x, y, cell)` by measuring
/// the universal autocorrelation curve `R(r)` in normalized cell coordinates
/// `r = lag / cluster_px` over 16 independent 1-D strips (zero small-grid bias
/// even when `cluster_px` is large, e.g. at 1.5 µm pixels), then passing
/// `acf_1d[lag] = R(lag / cluster_px)` through [`preview_scale::correlated_noise_gain`].
pub fn crystal_layer_gain(
    lp: &LayerGrainParams,
    settings: &GrainSettings,
    pixel_size_um: f64,
    monochrome: bool,
    layer_idx: usize,
    ch: usize,
) -> f32 {
    let gu = settings.uniformity[ch].clamp(0.0, 1.0) as f32;
    let cell_um = crystal_cluster_um(
        lp.coarsest_area_um2[ch],
        lp.particle_scale_sublayers[layer_idx],
    ) as f64;
    let cluster_px = (cell_um / pixel_size_um.max(0.01)).max(0.05);
    let clump = clump_plan(settings, lp);
    let usm_grain = (settings.mult_usm_amount > 0.0 && settings.mult_usm_sigma > 0.0)
        .then_some([settings.mult_usm_px(), settings.mult_usm_amount]);
    let filters = crate::preview_scale::NoiseFilters {
        blurs: vec![
            lp.dye_cloud_sigma(settings.blur_dye_clouds_um, layer_idx, ch),
            settings.blur_px().max(0.0),
        ],
        unsharp: usm_grain.into_iter().collect(),
        bands: clump.map_or(Vec::new(), |(ms, step_s, w)| {
            let w = w[ch];
            vec![(w[0], vec![]), (w[1], vec![ms]), (w[2], vec![ms, step_s])]
        }),
    };

    // Universal ACF R(r) sampled at step `dr = 0.25` cells up to `r_max = 2.75` cells.
    const DR: f64 = 0.25;
    const N_BINS: usize = 12; // 0.00, 0.25, ..., 2.75 cells
    const STRIP_LEN: usize = 256; // 64 cells per strip
    const N_STRIPS: usize = 16; // 1024 total cells
    let mut row = [0.0f64; STRIP_LEN];
    let mut corr_sum = [0.0f64; N_BINS];
    let mut var_sum = 0.0f64;
    let mut var_cnt = 0usize;
    for s in 0..N_STRIPS {
        let seed = splitmix32(0x91e1_0da5u32 ^ (s as u32).wrapping_mul(0x9e37_79b9));
        let y = 10.37 + (s as f32) * 7.13;
        for (i, slot) in row.iter_mut().enumerate() {
            let v = crystal_field((i as f32) * (DR as f32) + 0.13, y, 1.0, gu, seed, monochrome) as f64;
            *slot = v;
            var_sum += v * v;
            var_cnt += 1;
        }
        for b in 1..N_BINS {
            let mut cs = 0.0f64;
            for i in 0..(STRIP_LEN - b) {
                cs += row[i] * row[i + b];
            }
            corr_sum[b] += cs / (STRIP_LEN - b) as f64;
        }
    }
    let var = var_sum / var_cnt as f64;
    if var <= 1e-12 {
        return 1.0;
    }
    let mut r_tab = [0.0f64; N_BINS];
    r_tab[0] = 1.0;
    for b in 1..N_BINS {
        r_tab[b] = ((corr_sum[b] / N_STRIPS as f64) / var).clamp(0.0, 0.999);
    }
    // Enforce monotonic decay so tiny Monte Carlo ripples never bump the tail.
    for b in 1..N_BINS {
        r_tab[b] = r_tab[b].min(r_tab[b - 1]);
    }
    let max_lag = (((N_BINS - 1) as f64 * DR * cluster_px).ceil() as usize).clamp(1, 32);
    let mut acf_1d = vec![0.0f64; max_lag + 1];
    acf_1d[0] = 1.0;
    for (lag, slot) in acf_1d.iter_mut().enumerate().skip(1) {
        let r_pos = (lag as f64 / cluster_px) / DR;
        if r_pos >= (N_BINS - 1) as f64 {
            *slot = 0.0;
        } else {
            let i0 = r_pos.floor() as usize;
            let frac = r_pos - i0 as f64;
            *slot = r_tab[i0] + frac * (r_tab[i0 + 1] - r_tab[i0]);
        }
    }
    crate::preview_scale::correlated_noise_gain(&filters, &acf_1d) as f32
}

/// Pure-Rust rayon-parallel crystal-cluster mosaic draw for one `(channel, sub-layer)`.
/// Matches `grain_crystal.wgsl` and tiles seamlessly across `(tile_origin_x, tile_origin_y)`.
#[allow(clippy::too_many_arguments)]
pub fn crystal_layer_draw(
    density_cmy: &ImageBuf,
    curves: &GrainCurves,
    interp: &LayerInterp,
    lp: &LayerGrainParams,
    settings: &GrainSettings,
    pixel_size_um: f64,
    monochrome: bool,
    ch: usize,
    layer_idx: usize,
    tile_origin: (u32, u32, u32),
) -> Vec<Scalar> {
    let w = density_cmy.width;
    let h = density_cmy.height;
    let (ox, oy, full_w) = tile_origin;
    let dmin_l = lp.density_min_layers[layer_idx][ch] as f32;
    let dmax = lp.density_max_layers[layer_idx][ch] as f32;
    let npp = lp.n_particles_per_pixel[layer_idx][ch] as f32;
    let gu = settings.uniformity[ch] as f32;
    let coupling = if monochrome || !settings.luma_grain.is_finite() {
        0.0
    } else {
        settings.luma_grain.clamp(0.0, 1.0)
    };
    let mask_key = 500u32 + (layer_idx as u32) * 10;
    let psize = pixel_size_um.max(0.01) as f32;
    let cell_for = |c: usize| -> f32 {
        crystal_cluster_um(
            lp.coarsest_area_um2[c],
            lp.particle_scale_sublayers[layer_idx],
        )
    };
    let gain = crystal_layer_gain(lp, settings, pixel_size_um, monochrome, layer_idx, ch);
    let mut plane: Vec<Scalar> = density_cmy
        .data
        .par_chunks_exact(3)
        .enumerate()
        .map(|(idx, px)| {
            let pos = interp.locate(to_f64(px[ch]));
            let d_in = layer_density(curves, pos, layer_idx, ch) as f32 + dmin_l;
            let p = (d_in / dmax).clamp(1e-6, 1.0 - 1e-6);
            if !(npp.is_finite() && npp > 0.0) {
                return from_f64((p * dmax) as f64);
            }
            let lx = (idx as u32) % w;
            let ly = (idx as u32) / w;
            let gx = lx + ox;
            let gy = ly + oy;
            let gidx = gy.wrapping_mul(full_w).wrapping_add(gx);
            let use_shared = coupling > 0.0 && !monochrome && hash_uniform(gidx, mask_key) < coupling;
            let seed_ch = if monochrome || use_shared { 0 } else { ch };
            let layer_seed = splitmix32((seed_ch + layer_idx * 10) as u32 + 0x41a7);
            let cell = cell_for(seed_ch);
            let x_um = (gx as f32 + 0.5) * psize;
            let y_um = (gy as f32 + 0.5) * psize;
            let z = crystal_field(x_um, y_um, cell, gu, layer_seed, monochrome);
            let sat = 1.0 - p * gu * (1.0 - 1e-6);
            let sigma = (p * sat / npp).max(0.0).sqrt() * dmax;
            from_f64((p * dmax + z * gain * sigma).max(0.0) as f64)
        })
        .collect();
    blur_plane(&mut plane, w, h, lp.dye_cloud_sigma(settings.blur_dye_clouds_um, layer_idx, ch));
    plane
}

/// Apply experimental's grain to a normalized density image (upstream
/// `apply_grain`).
///
/// `curves` are the film's total and per-sub-layer curves; `positive`
/// reverses the interpolation axis. `monochrome` (B&W, upstream's
/// single-channel emulsion) grains channel 0 and copies it to all three
/// lanes. Every sub-layer of every channel draws from its own MT19937
/// stream, so they all run at once; `serial_channels` instead grains one
/// sub-layer at a time, holding only a channel's running sum and the
/// current sub-layer, to lower peak memory. The result is identical.
#[allow(clippy::too_many_arguments)]
pub fn apply_grain(
    density_cmy: ImageBuf,
    pixel_size_um: f64,
    settings: &GrainSettings,
    curves: &GrainCurves,
    positive: bool,
    monochrome: bool,
    serial_channels: bool,
) -> ImageBuf {
    let stage_timings = stage_timings_enabled();
    let (w, h) = (density_cmy.width, density_cmy.height);
    let lp = layer_grain_params(curves, settings, pixel_size_um);
    let interps: Vec<LayerInterp> =
        (0..3).map(|ch| LayerInterp::new(curves, ch, positive)).collect();

    let coupling = if monochrome || !settings.luma_grain.is_finite() {
        0.0
    } else {
        settings.luma_grain.clamp(0.0, 1.0)
    };
    let clump = clump_plan(settings, &lp);

    let sub_layer = |ch: usize, l: usize| -> Vec<Scalar> {
        let t = Instant::now();
        let interp = &interps[ch];
        if settings.crystal_grain {
            let g = crystal_layer_draw(
                &density_cmy,
                curves,
                interp,
                &lp,
                settings,
                pixel_size_um,
                monochrome,
                ch,
                l,
                (0, 0, w),
            );
            print_stage_timing(stage_timings, "grain.crystal_layer_draw", t);
            return g;
        }
        // Sub-layer density offset by its floor, built straight from the
        // shared image so no copy of the channel is held.
        let dmin_l = from_f64(lp.density_min_layers[l][ch]);
        let layer: Vec<Scalar> = density_cmy
            .data
            .par_chunks_exact(3)
            .map(|px| {
                let pos = interp.locate(to_f64(px[ch]));
                from_f64(layer_density(curves, pos, l, ch)) + dmin_l
            })
            .collect();
        let g = layer_particle_model_coupled(
            layer,
            w,
            h,
            lp.density_max_layers[l][ch],
            lp.n_particles_per_pixel[l][ch],
            settings.uniformity[ch],
            (ch + 10 * l) as u32,
            lp.dye_cloud_sigma(settings.blur_dye_clouds_um, l, ch),
            coupling,
            l as u32,
            0,
        );
        print_stage_timing(stage_timings, "grain.layer_particle_model", t);
        g
    };

    // The sub-layers sum in order, so the rounding is the same whichever
    // way they were scheduled.
    let finalize_channel = |ch: usize, layers: &mut dyn Iterator<Item = Vec<Scalar>>| -> Vec<Scalar> {
        let mut grain = layers.next().expect("at least one sub-layer");
        for g in layers {
            grain.iter_mut().zip(&g).for_each(|(s, v)| *s += *v);
        }

        // Sparkle, strength scaling, and multi-scale clumping operate on the
        // raw grain residual before `_finalize_grain` (micro-structure, pixel
        // blur, multiplicative USM).
        let t = Instant::now();
        apply_grain_mods_channel(
            &mut grain,
            &density_cmy,
            curves,
            &interps[ch],
            &lp,
            settings,
            pixel_size_um,
            positive,
            ch,
            (0, 0, w),
            clump,
        );
        add_micro_structure(
            &mut grain,
            w,
            h,
            settings.micro_structure,
            pixel_size_um,
            100 + ch as u32,
        );
        blur_plane(&mut grain, w, h, settings.blur_px());
        if settings.mult_usm_amount > 0.0 && settings.mult_usm_sigma > 0.0 {
            multiplicative_unsharp_mask(
                &mut grain,
                w,
                h,
                settings.mult_usm_px(),
                settings.mult_usm_amount,
            );
        }
        let dmin = from_f64(settings.density_min[ch]);
        grain.par_iter_mut().for_each(|v| *v -= dmin);
        print_stage_timing(stage_timings, "grain.finalize", t);
        grain
    };

    let channels: Vec<usize> = if monochrome { vec![0] } else { vec![0, 1, 2] };
    let n_layers = lp.n_layers();
    // wasm can't spawn the parallel path's OS threads (the browser's CPU
    // engine panicked on any grain); the paths are bit-identical.
    let mut out_planes: Vec<(usize, Vec<Scalar>)> = if serial_channels || cfg!(target_arch = "wasm32") {
        channels
            .iter()
            .map(|&ch| (ch, finalize_channel(ch, &mut (0..n_layers).map(|l| sub_layer(ch, l)))))
            .collect()
    } else {
        // One OS thread per stream, not a rayon task: a rayon worker waiting
        // on a stream's inner parallel work steals whole other streams and
        // can't resume its own until they finish, which doubled the slowest.
        let sub_layer = &sub_layer;
        let mut layers: Vec<Vec<Scalar>> = std::thread::scope(|scope| {
            let streams: Vec<_> = channels
                .iter()
                .flat_map(|&ch| (0..n_layers).map(move |l| scope.spawn(move || sub_layer(ch, l))))
                .collect();
            streams.into_iter().map(|s| s.join().expect("grain sub-layer")).collect()
        });
        let mut per_channel: Vec<Vec<Vec<Scalar>>> = Vec::with_capacity(channels.len());
        while !layers.is_empty() {
            let rest = layers.split_off(n_layers);
            per_channel.push(std::mem::replace(&mut layers, rest));
        }
        channels
            .par_iter()
            .zip(per_channel)
            .map(|(&ch, ch_layers)| (ch, finalize_channel(ch, &mut ch_layers.into_iter())))
            .collect()
    };
    // Every channel worker has finished reading the density; reuse it.
    let mut out = density_cmy;
    if monochrome {
        let (_, plane) = out_planes.pop().expect("channel 0");
        for ch in 0..3 {
            out.write_channel(ch, &plane);
        }
    } else {
        for (ch, plane) in out_planes {
            out.write_channel(ch, &plane);
        }
    }
    out
}

/// SplitMix32 finalizer matching `grain.wgsl` / `grain_micro.wgsl`.
#[inline]
fn splitmix32(mut z: u32) -> u32 {
    z = (z ^ (z >> 16)).wrapping_mul(0x85eb_ca6b);
    z = (z ^ (z >> 13)).wrapping_mul(0xc2b2_ae35);
    z ^ (z >> 16)
}

/// Stateless hashed uniform strictly in `(0, 1)`, matching `grain_micro.wgsl`
/// and `grain.wgsl`'s coupled-luma path. Clamped at `1 - 2⁻²⁴` (`0.99999994`,
/// exact in f32) because `(16777215.0f32 + 0.5) / 16777216.0` rounds to `1.0`.
#[inline]
fn hash_uniform(gidx: u32, key: u32) -> f64 {
    let raw = ((splitmix32(gidx ^ splitmix32(key)) >> 8) as f32 + 0.5) * (1.0 / 16_777_216.0);
    raw.min(0.999_999_94_f32) as f64
}

/// Acklam's rational approximation to the standard normal inverse CDF `Φ⁻¹(p)`,
/// matching `grain.wgsl` (accurate to `< 1.15e-9` in f64, `< 1e-6` in f32).
fn norm_inv_cdf(p: f64) -> f64 {
    const A: [f64; 6] = [
        -3.969_683_028_665_376e1,
        2.209_460_984_245_205e2,
        -2.759_285_104_469_687e2,
        1.383_577_518_672_690e2,
        -3.066_479_806_614_716e1,
        2.506_628_277_459_239e0,
    ];
    const B: [f64; 5] = [
        -5.447_609_879_822_406e1,
        1.615_858_368_580_409e2,
        -1.556_989_798_598_866e2,
        6.680_131_188_771_972e1,
        -1.328_068_155_288_572e1,
    ];
    const C: [f64; 6] = [
        -7.784_894_002_430_293e-3,
        -3.223_964_580_411_365e-1,
        -2.400_758_277_161_838e0,
        -2.549_732_539_343_734e0,
        4.374_664_141_464_968e0,
        2.938_163_982_698_783e0,
    ];
    const D: [f64; 4] = [
        7.784_695_709_041_462e-3,
        3.224_671_290_700_398e-1,
        2.445_134_137_142_996e0,
        3.754_408_661_907_416e0,
    ];
    const P_LOW: f64 = 0.02425;
    const P_HIGH: f64 = 1.0 - P_LOW;
    let p = p.clamp(1e-7, 1.0 - 1e-7);
    if p < P_LOW {
        let q = (-2.0 * p.ln()).sqrt();
        (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    } else if p <= P_HIGH {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        let q = (-2.0 * (1.0 - p).ln()).sqrt();
        -(((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
            / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
    }
}

/// Comonotonic inverse-CDF Poisson sampler (`Poisson.ppf(u, lam)`), matching
/// `grain.wgsl`. Exact discrete CDF walk below `lam = 30` (with f32-safe
/// plateau/tail stopping so `u → 1` never produces runaway hot specks),
/// 2nd-order Cornish-Fisher expansion from `30` on (seamless across the
/// boundary, correlation > 0.998 even across `lam = 29.5` vs `30.5`).
pub fn poisson_icdf(u: f64, lam: f64) -> f64 {
    if lam <= 0.0 {
        return 0.0;
    }
    let u = u.clamp(1e-7, 0.999_999_94);
    if lam < 30.0 {
        let mut p = (-lam).exp();
        let mut cdf = p;
        let mut k = 0.0;
        let max_k = (lam + 6.0 * lam.sqrt() + 10.0).ceil();
        while cdf < u && k < max_k {
            k += 1.0;
            p *= lam / k;
            cdf += p;
            if k >= lam && p < cdf * 6e-8 {
                break;
            }
        }
        return k;
    }
    let z = norm_inv_cdf(u);
    let slam = lam.sqrt();
    let z2 = z * z;
    // 2nd-order Cornish-Fisher expansion for Poisson(λ) (γ₁ = λ⁻¹/², γ₂ = λ⁻¹):
    //   z + (z² - 1)/(6√λ) + (z - z³)/(72λ), scaled by √λ + λ.
    let cf = lam + slam * z + (z2 - 1.0) / 6.0 + (z - z * z2) / (72.0 * slam);
    (cf + 0.5).floor().max(0.0)
}

/// Effective clump blur scale in pixels: `max(blur, 0.0445)` (`0.89 × 0.05`,
/// matching danktable's `grain_blur_base * SF_GRAIN_BLUR_MIN` continuously).
fn effective_clump_sigma(blur: f64) -> f64 {
    blur.max(0.0445)
}

fn clump_mix_var(c: &[f64; 12], x: &[f64; 12]) -> f64 {
    let mut v = 0.0;
    for i in 0..12 {
        let xi2 = x[i] * x[i];
        for j in 0..12 {
            v += c[i] * c[j] * 2.0 / (xi2 + x[j] * x[j]);
        }
    }
    v
}

/// Analytical multi-scale clump weights `[k_fine, k_medium, k_coarse]` matching
/// danktable's `_sf_clump_weights()`: allocates energy `{1 - 2s/3, s/3, s/3}`
/// across the fine, medium (`sqrt(range) * clump_sigma`), and coarse
/// (`range * clump_sigma`) bands, then normalizes overall variance through
/// both the grain blur and active unsharp masks (`usm_grain`, `usm_scan`).
pub fn clump_weights(
    spread: f64,
    clump_range: f64,
    blur_sigma: f64,
    clump_sigma: f64,
    dye_sigma: f64,
    usm_grain: Option<[f64; 2]>,
    usm_scan: Option<[f64; 2]>,
) -> [f64; 3] {
    let spread = spread.clamp(0.0, 1.0);
    if spread <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let range = clump_range.clamp(1.5, 16.0);
    let s0sq = 1.0 / (4.0 * std::f64::consts::PI) + dye_sigma * dye_sigma + blur_sigma * blur_sigma;
    let ms = range.sqrt() * clump_sigma;
    let cs = range * clump_sigma;
    let sd = [s0sq.sqrt(), (s0sq + ms * ms).sqrt(), (s0sq + cs * cs).sqrt()];
    let share = [1.0 - spread * 2.0 / 3.0, spread / 3.0, spread / 3.0];
    let w = [
        share[0].sqrt() * sd[0] / sd[0],
        share[1].sqrt() * sd[1] / sd[0],
        share[2].sqrt() * sd[2] / sd[0],
    ];
    let unpack = |u: Option<[f64; 2]>| -> (f64, f64) {
        match u {
            Some([sig, amt]) if sig > 0.0 && amt > 0.0 => (amt, sig * sig),
            _ => (0.0, 0.0),
        }
    };
    let (a, u2) = unpack(usm_grain);
    let (b, v2) = unpack(usm_scan);
    let mut c = [0.0; 12];
    let mut x = [0.0; 12];
    let mut c_ref = [0.0; 12];
    for i in 0..3 {
        let s2 = sd[i] * sd[i];
        let cf = [(1.0 + a) * (1.0 + b), -a * (1.0 + b), -(1.0 + a) * b, a * b];
        let xf = [sd[i], (s2 + u2).sqrt(), (s2 + v2).sqrt(), (s2 + u2 + v2).sqrt()];
        for t in 0..4 {
            x[4 * i + t] = xf[t];
            c[4 * i + t] = w[i] * cf[t];
            c_ref[4 * i + t] = if i == 0 { cf[t] } else { 0.0 };
        }
    }
    let norm = (clump_mix_var(&c_ref, &x) / clump_mix_var(&c, &x).max(1e-20)).sqrt();
    [norm * w[0], norm * w[1], norm * w[2]]
}

/// Resolved clumping cascade `(medium_sigma, coarse_step_sigma, weights[ch])`
/// when `settings.clump_spread > 0`, in this frame's pixels.
///
/// The weights stay the export's: averaging an export down averages each of
/// its bands, it doesn't weigh them again. Weights that kept a reduced frame's
/// own RMS would leave its clumps too faint.
fn clump_plan(settings: &GrainSettings, lp: &LayerGrainParams) -> Option<(f64, f64, [[f64; 3]; 3])> {
    let (ms, step_s, weights) = export_clump_plan(settings, lp)?;
    let px = |sigma| crate::preview_scale::sigma(sigma, settings.pixel_scale);
    Some((px(ms), px(step_s), weights))
}

/// [`clump_plan`] in the export's pixels.
fn export_clump_plan(settings: &GrainSettings, lp: &LayerGrainParams) -> Option<(f64, f64, [[f64; 3]; 3])> {
    if !settings.clump_spread.is_finite() || settings.clump_spread <= 0.0 {
        return None;
    }
    let spread = settings.clump_spread.clamp(0.0, 1.0);
    let range = if settings.clump_range.is_finite() {
        settings.clump_range.clamp(1.5, 16.0)
    } else {
        4.0
    };
    let blur_sigma = settings.blur.max(0.0);
    let clump_sigma = effective_clump_sigma(blur_sigma);
    let ms = range.sqrt() * clump_sigma;
    let cs = range * clump_sigma;
    let step_s = (cs * cs - ms * ms).sqrt();
    let usm_grain = (settings.mult_usm_amount > 0.0 && settings.mult_usm_sigma > 0.0)
        .then_some([settings.mult_usm_sigma, settings.mult_usm_amount]);
    let weights = std::array::from_fn(|ch| {
        let dye_sigma = lp.dye_cloud_sigma_export(settings, 0, ch);
        clump_weights(spread, range, blur_sigma, clump_sigma, dye_sigma, usm_grain, settings.scan_usm)
    });
    Some((ms, step_s, weights))
}

/// Sparkle specks per square micrometre of film (matching danktable's
/// `SF_SPARKLE_PER_UM2` / `SF_SPARKLE_LAM_MIN`).
pub const SPARKLE_PER_UM2: f64 = 0.003;
pub const SPARKLE_LAM_MIN: f64 = 0.01;

/// Apply sparkle, grain amount scaling, and multi-scale clumping to one
/// channel in place before `_finalize_grain` (micro-structure, pixel blur,
/// multiplicative USM). Strict no-op when `amount == 1`, `sparkle == 0`, and
/// `clump.is_none()`.
///
/// `clean` is the exact noise-free mean the sub-layer sampler targeted
/// (`Σ layer_density(pos, l, ch) + density_min[ch]`), so `delta` is strictly
/// zero-mean even on stocks whose raw curve minimum is non-zero or at clamped
/// curve ends.
#[allow(clippy::too_many_arguments)]
fn apply_grain_mods_channel(
    grain: &mut [Scalar],
    density_cmy: &ImageBuf,
    curves: &GrainCurves,
    interp: &LayerInterp,
    lp: &LayerGrainParams,
    settings: &GrainSettings,
    pixel_size_um: f64,
    positive: bool,
    ch: usize,
    tile_origin: (u32, u32, u32),
    clump: Option<(f64, f64, [[f64; 3]; 3])>,
) {
    let amount = if settings.amount.is_finite() {
        settings.amount.clamp(0.0, 2.0)
    } else {
        1.0
    };
    let sparkle = if settings.sparkle.is_finite() {
        settings.sparkle.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if sparkle <= 0.0 && amount == 1.0 && clump.is_none() {
        return;
    }

    let (w, h) = (density_cmy.width, density_cmy.height);
    let (ox, oy, full_w) = tile_origin;
    let dmin = settings.density_min[ch];
    let n_layers = curves.n_layers;
    let sparkle_lam = (SPARKLE_PER_UM2 * pixel_size_um * pixel_size_um).max(SPARKLE_LAM_MIN);
    let sparkle_inv_std = 1.0 / sparkle_lam.sqrt();
    let sparkle_sign = if positive { -1.0 } else { 1.0 };
    let keep = (1.0 - sparkle).sqrt();
    let s0 = 1.0 / (4.0 * std::f64::consts::PI);
    let dye_share: Vec<f64> = (0..n_layers)
        .map(|l| {
            let ds = lp.dye_cloud_sigma(settings.blur_dye_clouds_um, l, ch);
            s0 / (s0 + ds * ds)
        })
        .collect();
    let k0 = clump.map_or(1.0, |(_, _, weights)| weights[ch][0]);

    let compute_delta = |i: usize, g: &mut Scalar| -> f64 {
        let pos = interp.locate(to_f64(density_cmy.data[i * 3 + ch]));
        let mut layer_sum = 0.0;
        let mut var = 0.0;
        for l in 0..n_layers {
            let dl = layer_density(curves, pos, l, ch);
            layer_sum += dl;
            if sparkle > 0.0 {
                let npp = lp.n_particles_per_pixel[l][ch];
                if npp.is_finite() && npp > 0.0 {
                    let dmax = lp.density_max_layers[l][ch];
                    let d_abs = dl + lp.density_min_layers[l][ch];
                    let p = (d_abs / dmax).clamp(1e-6, 1.0 - 1e-6);
                    let od = dmax / npp;
                    let sat = 1.0 - p * settings.uniformity[ch] * (1.0 - 1e-6);
                    var += p * dmax * od * sat * dye_share[l];
                }
            }
        }
        let clean = layer_sum + dmin;
        let mut delta = to_f64(*g) - clean;
        if sparkle > 0.0 {
            let lx = (i as u32) % w;
            let ly = (i as u32) / w;
            let gidx = (ly + oy).wrapping_mul(full_w).wrapping_add(lx + ox);
            let k = poisson_icdf(hash_uniform(gidx, 700), sparkle_lam);
            let x = (k - sparkle_lam) * sparkle_inv_std;
            delta = keep * delta + sparkle_sign * (sparkle * var).sqrt() * x;
        }
        delta *= amount;
        *g = from_f64(clean + k0 * delta);
        delta
    };

    if let Some((ms, step_s, weights)) = clump {
        let (k1, k2) = (from_f64(weights[ch][1]), from_f64(weights[ch][2]));
        let mut band: Vec<Scalar> = grain
            .par_iter_mut()
            .enumerate()
            .map(|(i, g)| from_f64(compute_delta(i, g)))
            .collect();
        band = gaussian::gaussian_blur_channel_exact(&band, w, h, ms as f32);
        for (g, &m) in grain.iter_mut().zip(&band) {
            *g += k1 * m;
        }
        band = gaussian::gaussian_blur_channel_exact(&band, w, h, step_s as f32);
        for (g, &c) in grain.iter_mut().zip(&band) {
            *g += k2 * c;
        }
    } else {
        grain.par_iter_mut().enumerate().for_each(|(i, g)| {
            let _ = compute_delta(i, g);
        });
    }
}

/// Per-pixel PCG32 matching `grain.wgsl`.
struct PixelPcg32 {
    state: u32,
    inc: u32,
}

impl PixelPcg32 {
    #[inline]
    fn new(layer_seed: u32, gidx: u32) -> Self {
        Self {
            state: splitmix32(layer_seed) ^ splitmix32(gidx),
            inc: (splitmix32(gidx ^ 0x9e37_79b9) << 1) | 1,
        }
    }

    #[inline]
    fn next_u32(&mut self) -> u32 {
        let s = self.state;
        self.state = s.wrapping_mul(747_796_405).wrapping_add(self.inc);
        let word = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277_803_737);
        (word >> 22) ^ word
    }

    #[inline]
    fn uniform01(&mut self) -> f64 {
        (((self.next_u32() >> 8) as f32 + 0.5) * (1.0 / 16_777_216.0)) as f64
    }
}

fn log_factorial_f64(k: f64) -> f64 {
    if k < 8.0 {
        let mut r = 1.0;
        let mut i = 2.0;
        while i <= k {
            r *= i;
            i += 1.0;
        }
        return r.ln();
    }
    let x = k + 1.0;
    (x - 0.5) * x.ln() - x + 0.918_938_533_204_672_7 + 1.0 / (12.0 * x) - 1.0 / (360.0 * x * x * x)
}

fn pcg_poisson(lam: f64, rng: &mut PixelPcg32) -> f64 {
    if lam <= 0.0 {
        return 0.0;
    }
    if lam < 10.0 {
        let enlam = (-lam).exp();
        let mut x = 0.0;
        let mut prod = 1.0;
        loop {
            prod *= rng.uniform01();
            if prod > enlam {
                x += 1.0;
            } else {
                return x;
            }
        }
    }
    let slam = lam.sqrt();
    let loglam = lam.ln();
    let b = 0.931 + 2.53 * slam;
    let a = -0.059 + 0.02483 * b;
    let invalpha = 1.1239 + 1.1328 / (b - 3.4);
    let vr = 0.9277 - 3.6224 / (b - 2.0);
    loop {
        let u = rng.uniform01() - 0.5;
        let v = rng.uniform01();
        let us = 0.5 - u.abs();
        let k = ((2.0 * a / us + b) * u + lam + 0.43).floor();
        if us >= 0.07 && v <= vr {
            return k;
        }
        if k < 0.0 || (us < 0.013 && v > us) {
            continue;
        }
        let lhs = v.ln() + invalpha.ln() - (a / (us * us) + b).ln();
        let rhs = -lam + k * loglam - log_factorial_f64(k);
        if lhs <= rhs {
            return k;
        }
    }
}

fn pcg_binomial_inversion(n: f64, p: f64, rng: &mut PixelPcg32) -> f64 {
    let q = 1.0 - p;
    let qn = (n * q.ln()).exp();
    let np = n * p;
    let bound = n.min(np + 10.0 * (np * q + 1.0).sqrt()).floor();
    let mut x = 0.0;
    let mut px = qn;
    let mut u = rng.uniform01();
    while u > px {
        x += 1.0;
        if x > bound {
            x = 0.0;
            px = qn;
            u = rng.uniform01();
        } else {
            u -= px;
            px = ((n - x + 1.0) * p * px) / (x * q);
        }
    }
    x
}

fn stirling_corr(x: f64) -> f64 {
    let x2 = x * x;
    (13680.0 - (462.0 - (132.0 - (99.0 - 140.0 / x2) / x2) / x2) / x2) / x / 166320.0
}

fn pcg_binomial_btpe(n: f64, p: f64, rng: &mut PixelPcg32) -> f64 {
    let r = p;
    let q = 1.0 - r;
    let fm = n * r + r;
    let m = fm.floor();
    let p1 = (2.195 * (n * r * q).sqrt() - 4.6 * q).floor() + 0.5;
    let xm = m + 0.5;
    let xl = xm - p1;
    let xr = xm + p1;
    let c = 0.134 + 20.5 / (15.3 + m);
    let a1 = (fm - xl) / (fm - xl * r);
    let laml = a1 * (1.0 + a1 / 2.0);
    let a2 = (xr - fm) / (xr * q);
    let lamr = a2 * (1.0 + a2 / 2.0);
    let p2 = p1 * (1.0 + 2.0 * c);
    let p3 = p2 + c / laml;
    let p4 = p3 + c / lamr;
    let nrq = n * r * q;
    loop {
        let u = rng.uniform01() * p4;
        let mut v = rng.uniform01();
        let y = if u <= p1 {
            return (xm - p1 * v + u).floor();
        } else if u <= p2 {
            let x = xl + (u - p1) / c;
            v = v * c + 1.0 - (m - x + 0.5).abs() / p1;
            if v > 1.0 { continue; }
            x.floor()
        } else if u <= p3 {
            let yy = (xl + v.ln() / laml).floor();
            if yy < 0.0 { continue; }
            v *= (u - p2) * laml;
            yy
        } else {
            let yy = (xr - v.ln() / lamr).floor();
            if yy > n { continue; }
            v *= (u - p3) * lamr;
            yy
        };
        let k = (y - m).abs();
        if k <= 20.0 || k >= nrq / 2.0 - 1.0 {
            let s = r / q;
            let a = s * (n + 1.0);
            let mut f = 1.0;
            if m < y {
                let mut i = m + 1.0;
                while i <= y { f *= a / i - s; i += 1.0; }
            } else if m > y {
                let mut i = y + 1.0;
                while i <= m { f /= a / i - s; i += 1.0; }
            }
            if v > f { continue; }
            return y;
        }
        let rho = (k / nrq) * ((k * (k / 3.0 + 0.625) + 1.0 / 6.0) / nrq + 0.5);
        let t = -k * k / (2.0 * nrq);
        let a_log = v.ln();
        if a_log < t - rho { return y; }
        if a_log > t + rho { continue; }
        let (x1, f1, z, w) = (y + 1.0, m + 1.0, n - m + 1.0, n - y + 1.0);
        let bound = xm * (f1 / x1).ln() + (n - m + 0.5) * (z / w).ln() + (y - m) * (w * r / (x1 * q)).ln()
            + stirling_corr(f1) + stirling_corr(z) + stirling_corr(x1) + stirling_corr(w);
        if a_log > bound { continue; }
        return y;
    }
}

fn pcg_binomial(n: f64, p: f64, rng: &mut PixelPcg32) -> f64 {
    if n <= 0.0 {
        return 0.0;
    }
    if p <= 0.5 {
        if p * n <= 30.0 { pcg_binomial_inversion(n, p, rng) } else { pcg_binomial_btpe(n, p, rng) }
    } else {
        let q = 1.0 - p;
        if q * n <= 30.0 { n - pcg_binomial_inversion(n, q, rng) } else { n - pcg_binomial_btpe(n, q, rng) }
    }
}

/// Tiled CPU grain using per-pixel PCG32 streams indexed by global coordinates
/// `(ox + lx, oy + ly)` (matching `grain.wgsl` and `grain_micro.wgsl`) so CPU
/// fallback tiles are seamless across tile boundaries. When
/// `mult_usm_sums_override` is `Some([Σbefore_rgb, Σafter_rgb])`, applies that
/// global renormalization ratio instead of a tile-local ratio.
#[allow(clippy::too_many_arguments)]
pub fn apply_grain_tiled(
    density_cmy: ImageBuf,
    pixel_size_um: f64,
    settings: &GrainSettings,
    curves: &GrainCurves,
    positive: bool,
    monochrome: bool,
    tile_origin: (u32, u32, u32),
    mult_usm_sums_override: Option<[f32; 6]>,
) -> ImageBuf {
    let (w, h) = (density_cmy.width, density_cmy.height);
    let (ox, oy, full_w) = tile_origin;
    let lp = layer_grain_params(curves, settings, pixel_size_um);
    let interps: Vec<LayerInterp> =
        (0..3).map(|ch| LayerInterp::new(curves, ch, positive)).collect();
    let n_layers = lp.n_layers();
    let channels: Vec<usize> = if monochrome { vec![0] } else { vec![0, 1, 2] };
    let coupling = if monochrome || !settings.luma_grain.is_finite() {
        0.0
    } else {
        settings.luma_grain.clamp(0.0, 1.0)
    };
    let clump = clump_plan(settings, &lp);

    let run_channel = |ch: usize| -> Vec<Scalar> {
        let interp = &interps[ch];
        let mut grain = vec![ZERO; (w as usize) * (h as usize)];
        for l in 0..n_layers {
            if settings.crystal_grain {
                let layer = crystal_layer_draw(
                    &density_cmy,
                    curves,
                    interp,
                    &lp,
                    settings,
                    pixel_size_um,
                    monochrome,
                    ch,
                    l,
                    tile_origin,
                );
                for (s, v) in grain.iter_mut().zip(&layer) {
                    *s += *v;
                }
                continue;
            }
            let dmin_l = lp.density_min_layers[l][ch];
            let dmax = lp.density_max_layers[l][ch];
            let npp = lp.n_particles_per_pixel[l][ch];
            let gu = settings.uniformity[ch];
            let seed_ch = if monochrome { 0 } else { ch };
            let layer_seed = (seed_ch + l * 10) as u32;
            let mask_key = 500u32 + (l as u32) * 10;
            let shared_key = 300u32 + (l as u32) * 10;
            let mut layer: Vec<Scalar> = density_cmy
                .data
                .par_chunks_exact(3)
                .enumerate()
                .map(|(idx, px)| {
                    let pos = interp.locate(to_f64(px[ch]));
                    let d = layer_density(curves, pos, l, ch) + dmin_l;
                    let p = (d / dmax).clamp(1e-6, 1.0 - 1e-6);
                    if !(npp.is_finite() && npp > 0.0) {
                        return from_f64(p * dmax);
                    }
                    let sat = 1.0 - p * gu * (1.0 - 1e-6);
                    let lx = (idx as u32) % w;
                    let ly = (idx as u32) / w;
                    let gidx = (ly + oy).wrapping_mul(full_w).wrapping_add(lx + ox);
                    let developed = if coupling > 0.0 && hash_uniform(gidx, mask_key) < coupling {
                        poisson_icdf(hash_uniform(gidx, shared_key), npp * p / sat)
                    } else {
                        let mut rng = PixelPcg32::new(layer_seed, gidx);
                        let n_seeds = pcg_poisson(npp / sat, &mut rng);
                        pcg_binomial(n_seeds, p, &mut rng)
                    };
                    from_f64(developed * (dmax / npp) * sat)
                })
                .collect();
            blur_plane(&mut layer, w, h, lp.dye_cloud_sigma(settings.blur_dye_clouds_um, l, ch));
            for (s, v) in grain.iter_mut().zip(&layer) {
                *s += *v;
            }
        }

        apply_grain_mods_channel(
            &mut grain,
            &density_cmy,
            curves,
            interp,
            &lp,
            settings,
            pixel_size_um,
            positive,
            ch,
            tile_origin,
            clump,
        );

        // Micro-structure (matching `grain_micro.wgsl`).
        if let Some((sigma, blur_px)) = micro_structure_on(settings.micro_structure, pixel_size_um) {
            let sigma2 = (sigma * sigma).ln_1p();
            let s = sigma2.sqrt();
            let lane = if monochrome { 0u32 } else { ch as u32 };
            let key = 1000u32 + lane * 2;
            let mut clumping: Vec<Scalar> = (0..(w as usize) * (h as usize))
                .into_par_iter()
                .map(|idx| {
                    let lx = (idx as u32) % w;
                    let ly = (idx as u32) / w;
                    let gidx = (ly + oy).wrapping_mul(full_w).wrapping_add(lx + ox);
                    let u1 = hash_uniform(gidx, key);
                    let u2 = hash_uniform(gidx, key + 1);
                    let z = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
                    from_f64((z * s - 0.5 * sigma2).exp())
                })
                .collect();
            if blur_px > 0.4 {
                blur_plane(&mut clumping, w, h, blur_px);
            }
            for (v, c) in grain.iter_mut().zip(&clumping) {
                *v *= *c;
            }
        }

        blur_plane(&mut grain, w, h, settings.blur_px());

        if settings.mult_usm_amount > 0.0 && settings.mult_usm_sigma > 0.0 {
            const EPS: f64 = 1e-6;
            for v in grain.iter_mut() {
                *v = v.max(ZERO);
            }
            let mut blur = grain.clone();
            blur_plane(&mut blur, w, h, settings.mult_usm_px());
            let (eps, a, a1) = (from_f64(EPS), from_f64(settings.mult_usm_amount), from_f64(1.0 + settings.mult_usm_amount));
            blur.par_iter_mut().zip(grain.par_iter()).for_each(|(g, &d)| {
                *g = if d <= ZERO { ZERO } else { d.max(eps).powf(a1) / g.max(eps).powf(a) };
            });
            let ratio = match mult_usm_sums_override {
                Some(sums) if sums[3 + ch] > 0.0 => (sums[ch] / sums[3 + ch]) as f64,
                Some(_) => 1.0,
                None => {
                    let mass = deterministic_sum(&grain);
                    let sharpened = deterministic_sum(&blur);
                    if sharpened > 0.0 { mass / sharpened } else { 1.0 }
                }
            };
            let scale = from_f64(ratio);
            blur.par_iter_mut().for_each(|v| *v *= scale);
            grain = blur;
        }

        let dmin = from_f64(settings.density_min[ch]);
        grain.par_iter_mut().for_each(|v| *v -= dmin);
        grain
    };

    let mut out_planes: Vec<(usize, Vec<Scalar>)> = channels.iter().map(|&ch| (ch, run_channel(ch))).collect();
    let mut out = density_cmy;
    if monochrome {
        let (_, plane) = out_planes.pop().expect("channel 0");
        for ch in 0..3 {
            out.write_channel(ch, &plane);
        }
    } else {
        for (ch, plane) in out_planes {
            out.write_channel(ch, &plane);
        }
    }
    out
}

/// Pass-1 CPU counterpart of `ChainOutput::GrainUsmSums`: runs tiled CPU grain
/// through USM combine and returns the exact 64-bit fixed-point (scale 2^16)
/// `[Σbefore_rgb, Σafter_rgb]` over `crop = (crop_x, crop_y, crop_w, crop_h)`.
#[allow(clippy::too_many_arguments)]
pub fn grain_usm_sums_tiled(
    density_cmy: &ImageBuf,
    pixel_size_um: f64,
    settings: &GrainSettings,
    curves: &GrainCurves,
    positive: bool,
    monochrome: bool,
    tile_origin: (u32, u32, u32),
    crop: (u32, u32, u32, u32),
) -> [u64; 6] {
    let (w, h) = (density_cmy.width, density_cmy.height);
    let (ox, oy, full_w) = tile_origin;
    let (cx, cy, cw, ch_h) = crop;
    let lp = layer_grain_params(curves, settings, pixel_size_um);
    let interps: Vec<LayerInterp> =
        (0..3).map(|ch| LayerInterp::new(curves, ch, positive)).collect();
    let n_layers = lp.n_layers();
    let channels: Vec<usize> = if monochrome { vec![0] } else { vec![0, 1, 2] };
    let coupling = if monochrome || !settings.luma_grain.is_finite() {
        0.0
    } else {
        settings.luma_grain.clamp(0.0, 1.0)
    };
    let clump = clump_plan(settings, &lp);
    let mut sums = [0u64; 6];
    let to_fixed = |v: f64| -> u64 { (v.clamp(0.0, 65535.0) * 65536.0).round_ties_even() as u64 };

    for &ch in &channels {
        let interp = &interps[ch];
        let mut grain = vec![ZERO; (w as usize) * (h as usize)];
        for l in 0..n_layers {
            if settings.crystal_grain {
                let layer = crystal_layer_draw(
                    &density_cmy,
                    curves,
                    interp,
                    &lp,
                    settings,
                    pixel_size_um,
                    monochrome,
                    ch,
                    l,
                    tile_origin,
                );
                for (s, v) in grain.iter_mut().zip(&layer) {
                    *s += *v;
                }
                continue;
            }
            let dmin_l = lp.density_min_layers[l][ch];
            let dmax = lp.density_max_layers[l][ch];
            let npp = lp.n_particles_per_pixel[l][ch];
            let gu = settings.uniformity[ch];
            let seed_ch = if monochrome { 0 } else { ch };
            let layer_seed = (seed_ch + l * 10) as u32;
            let mask_key = 500u32 + (l as u32) * 10;
            let shared_key = 300u32 + (l as u32) * 10;
            let mut layer: Vec<Scalar> = density_cmy
                .data
                .par_chunks_exact(3)
                .enumerate()
                .map(|(idx, px)| {
                    let pos = interp.locate(to_f64(px[ch]));
                    let d = layer_density(curves, pos, l, ch) + dmin_l;
                    let p = (d / dmax).clamp(1e-6, 1.0 - 1e-6);
                    if !(npp.is_finite() && npp > 0.0) {
                        return from_f64(p * dmax);
                    }
                    let sat = 1.0 - p * gu * (1.0 - 1e-6);
                    let lx = (idx as u32) % w;
                    let ly = (idx as u32) / w;
                    let gidx = (ly + oy).wrapping_mul(full_w).wrapping_add(lx + ox);
                    let developed = if coupling > 0.0 && hash_uniform(gidx, mask_key) < coupling {
                        poisson_icdf(hash_uniform(gidx, shared_key), npp * p / sat)
                    } else {
                        let mut rng = PixelPcg32::new(layer_seed, gidx);
                        let n_seeds = pcg_poisson(npp / sat, &mut rng);
                        pcg_binomial(n_seeds, p, &mut rng)
                    };
                    from_f64(developed * (dmax / npp) * sat)
                })
                .collect();
            blur_plane(&mut layer, w, h, lp.dye_cloud_sigma(settings.blur_dye_clouds_um, l, ch));
            for (s, v) in grain.iter_mut().zip(&layer) {
                *s += *v;
            }
        }
        apply_grain_mods_channel(
            &mut grain,
            density_cmy,
            curves,
            interp,
            &lp,
            settings,
            pixel_size_um,
            positive,
            ch,
            tile_origin,
            clump,
        );
        if let Some((sigma, blur_px)) = micro_structure_on(settings.micro_structure, pixel_size_um) {
            let sigma2 = (sigma * sigma).ln_1p();
            let s = sigma2.sqrt();
            let lane = if monochrome { 0u32 } else { ch as u32 };
            let key = 1000u32 + lane * 2;
            let mut clumping: Vec<Scalar> = (0..(w as usize) * (h as usize))
                .into_par_iter()
                .map(|idx| {
                    let lx = (idx as u32) % w;
                    let ly = (idx as u32) / w;
                    let gidx = (ly + oy).wrapping_mul(full_w).wrapping_add(lx + ox);
                    let u1 = hash_uniform(gidx, key);
                    let u2 = hash_uniform(gidx, key + 1);
                    let z = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
                    from_f64((z * s - 0.5 * sigma2).exp())
                })
                .collect();
            if blur_px > 0.4 {
                blur_plane(&mut clumping, w, h, blur_px);
            }
            for (v, c) in grain.iter_mut().zip(&clumping) {
                *v *= *c;
            }
        }
        blur_plane(&mut grain, w, h, settings.blur_px());
        for v in grain.iter_mut() {
            *v = v.max(ZERO);
        }
        let mut blur = grain.clone();
        blur_plane(&mut blur, w, h, settings.mult_usm_px());
        let (eps, a, a1) = (from_f64(1e-6), from_f64(settings.mult_usm_amount), from_f64(1.0 + settings.mult_usm_amount));
        blur.par_iter_mut().zip(grain.par_iter()).for_each(|(g, &d)| {
            *g = if d <= ZERO { ZERO } else { d.max(eps).powf(a1) / g.max(eps).powf(a) };
        });
        let mut sa = 0u64;
        let mut sb = 0u64;
        for row in cy..(cy + ch_h) {
            let base = (row * w + cx) as usize;
            for col in 0..cw as usize {
                sa = sa.wrapping_add(to_fixed(to_f64(grain[base + col])));
                sb = sb.wrapping_add(to_fixed(to_f64(blur[base + col])));
            }
        }
        sums[ch] = sa;
        sums[3 + ch] = sb;
    }
    if monochrome {
        sums[1] = sums[0];
        sums[2] = sums[0];
        sums[4] = sums[3];
        sums[5] = sums[3];
    }
    sums
}

/// The micro-structure as `add_micro_structure` applies it: `(lognormal
/// sigma, blur σ px)` when the clumps are at least 5 % of a pixel.
fn micro_structure_on(micro_structure: [f64; 2], pixel_size_um: f64) -> Option<(f64, f64)> {
    let blur_px = micro_structure[0] / pixel_size_um;
    let sigma = micro_structure[1] * 0.001 / pixel_size_um;
    (sigma > 0.05).then_some((sigma, blur_px))
}

/// The GPU pass's parameters, with the same thresholds as `apply_grain`.
pub fn gpu_params(
    curves: &GrainCurves,
    settings: &GrainSettings,
    pixel_size_um: f64,
    positive: bool,
    monochrome: bool,
) -> spektrafilm_gpu::GrainGpuParams {
    let lp = layer_grain_params(curves, settings, pixel_size_um);
    let n = lp.n_layers();
    assert!(n <= MAX_SUB_LAYERS, "{n} sub-layers; the GPU grain supports {MAX_SUB_LAYERS}");
    let f32x3 = |v: [f64; 3]| v.map(|x| x as f32);
    let sign = if positive { -1.0 } else { 1.0 };
    let xs: Vec<[f64; 3]> = curves.total.iter().map(|r| r.map(|v| sign * v)).collect();
    let mut inv_dx: Vec<[f32; 3]> = xs
        .windows(2)
        .map(|w| {
            std::array::from_fn(|ch| {
                let dx = w[1][ch] - w[0][ch];
                if dx != 0.0 { (1.0 / dx) as f32 } else { 0.0 }
            })
        })
        .collect();
    inv_dx.push([0.0; 3]);
    let micro = micro_structure_on(settings.micro_structure, pixel_size_um).map(|(sigma, blur_px)| {
        let sigma2 = (sigma * sigma).ln_1p();
        [sigma2 as f32, if blur_px > 0.4 { blur_px as f32 } else { 0.0 }]
    });
    let amount = if settings.amount.is_finite() {
        settings.amount.clamp(0.0, 2.0) as f32
    } else {
        1.0
    };
    let luma_grain = if monochrome || !settings.luma_grain.is_finite() {
        0.0
    } else {
        settings.luma_grain.clamp(0.0, 1.0) as f32
    };
    let sparkle = if settings.sparkle.is_finite() {
        settings.sparkle.clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let sparkle_lam = (SPARKLE_PER_UM2 * pixel_size_um * pixel_size_um).max(SPARKLE_LAM_MIN) as f32;
    let clump = clump_plan(settings, &lp).map(|(ms, step_s, weights)| spektrafilm_gpu::GrainClumpGpuParams {
        medium_sigma_px: ms as f32,
        coarse_step_sigma_px: step_s as f32,
        weights: weights.map(f32x3),
    });
    spektrafilm_gpu::GrainGpuParams {
        interp_x: xs.into_iter().map(f32x3).collect(),
        positive,
        interp_inv_dx: inv_dx,
        curves_layers: curves.layers.iter().copied().map(f32x3).collect(),
        density_min_layers: lp.density_min_layers.iter().copied().map(f32x3).collect(),
        density_max_layers: lp.density_max_layers.iter().copied().map(f32x3).collect(),
        n_particles_per_pixel: lp
            .n_particles_per_pixel
            .iter()
            .map(|v| v.map(|x| if x.is_finite() && x > 0.0 { x as f32 } else { 0.0 }))
            .collect(),
        dye_cloud_sigma_px: (0..n)
            .map(|l| std::array::from_fn(|ch| lp.dye_cloud_sigma(settings.blur_dye_clouds_um, l, ch) as f32))
            .collect(),
        grain_uniformity: f32x3(settings.uniformity),
        density_min: f32x3(settings.density_min),
        micro_structure: micro,
        blur_px: settings.blur_px().max(0.0) as f32,
        mult_usm: (settings.mult_usm_amount > 0.0 && settings.mult_usm_sigma > 0.0)
            .then_some([settings.mult_usm_px() as f32, settings.mult_usm_amount as f32]),
        mult_usm_sums_override: None,
        base_seed: 0,
        monochrome,
        crystal_grain: settings.crystal_grain,
        pixel_size_um: pixel_size_um as f32,
        crystal_cell_um: if settings.crystal_grain {
            (0..n)
                .map(|l| {
                    std::array::from_fn(|ch| {
                        crystal_cluster_um(
                            lp.coarsest_area_um2[ch],
                            lp.particle_scale_sublayers[l],
                        )
                    })
                })
                .collect()
        } else {
            Vec::new()
        },
        crystal_gain: if settings.crystal_grain {
            (0..n)
                .map(|l| {
                    std::array::from_fn(|ch| {
                        crystal_layer_gain(&lp, settings, pixel_size_um, monochrome, l, ch)
                    })
                })
                .collect()
        } else {
            Vec::new()
        },
        amount,
        luma_grain,
        sparkle,
        sparkle_lam,
        clump,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curves() -> GrainCurves {
        // Three sigmoid sub-layers per channel on a 0.05-step grid.
        let xs: Vec<f64> = (0..121).map(|i| -3.0 + 0.05 * i as f64).collect();
        let cdf = |z: f64| 1.0 / (1.0 + (-1.7 * z).exp());
        let layers: Vec<Vec<[f64; 3]>> = xs
            .iter()
            .map(|&x| {
                (0..3)
                    .map(|l| {
                        let (c, a) = (-1.0 + 0.8 * l as f64, 0.8 - 0.15 * l as f64);
                        [a * cdf((x - c) / 0.4), a * cdf((x - c - 0.1) / 0.45), a * cdf((x - c + 0.1) / 0.5)]
                    })
                    .collect()
            })
            .collect();
        let total: Vec<[f64; 3]> = layers
            .iter()
            .map(|row| std::array::from_fn(|ch| row.iter().map(|v| v[ch]).sum()))
            .collect();
        GrainCurves::new(total, &layers)
    }

    fn settings() -> GrainSettings {
        GrainSettings {
            rms_granularity: [9.0, 13.0, 30.0],
            density_min: [0.03, 0.03, 0.03],
            uniformity: [0.97, 0.97, 0.97],
            particle_scale_sublayers: [1.0, 0.4, 0.25],
            blur: 0.89,
            mult_usm_sigma: 0.7,
            mult_usm_amount: 1.5,
            blur_dye_clouds_um: 2.0,
            micro_structure: [0.2, 30.0],
            crystal_grain: false,
            amount: 1.0,
            luma_grain: 0.0,
            clump_spread: 0.0,
            clump_range: 4.0,
            sparkle: 0.0,
            scan_usm: None,
            scan_blur: 0.0,
            pixel_scale: 1.0,
        }
    }

    #[test]
    fn serial_and_parallel_grain_are_bit_identical() {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(3).build().unwrap();
        let mut density = ImageBuf::new(11, 7);
        for (i, px) in density.pixels_mut().enumerate() {
            let v = from_f64((i % 17) as f64 * 0.12 - 0.1);
            px.copy_from_slice(&[v, v, v]);
        }
        let curves = curves();
        for monochrome in [false, true] {
            for positive in [false, true] {
                let render = |serial| {
                    apply_grain(density.clone(), 2.0, &settings(), &curves, positive, monochrome, serial)
                };
                let parallel = pool.install(|| render(false));
                let serial = pool.install(|| render(true));
                assert!(serial.data.iter().all(|v| v.is_finite()));
                assert_eq!(
                    parallel.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    serial.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "monochrome={monochrome}, positive={positive}",
                );
                if monochrome {
                    assert!(serial.pixels().all(|px| px[0] == px[1] && px[1] == px[2]));
                }
            }
        }
    }

    #[test]
    fn sub_layer_floors_and_maxima_add_up_to_the_channel() {
        let curves = curves();
        let lp = layer_grain_params(&curves, &settings(), 6.0);
        for ch in 0..3 {
            let floor: f64 = lp.density_min_layers.iter().map(|d| d[ch]).sum();
            assert!((floor - 0.03).abs() < 1e-15);
        }
        // The finer sub-layers hold more, smaller grains.
        assert!(lp.n_particles_per_pixel[2][0] > lp.n_particles_per_pixel[0][0]);
    }

    #[test]
    fn layer_interpolation_reproduces_the_curve_samples() {
        let curves = curves();
        for positive in [false, true] {
            let mut c = curves.clone();
            if positive {
                c.total.reverse();
                let n = c.n_layers;
                let rows: Vec<Vec<[f64; 3]>> =
                    c.layers.chunks(n).rev().map(|r| r.to_vec()).collect();
                c = GrainCurves::new(c.total.clone(), &rows);
            }
            let interp = LayerInterp::new(&c, 1, positive);
            for k in [5usize, 60, 100] {
                let pos = interp.locate(c.total[k][1]);
                let sum: f64 = (0..3).map(|l| layer_density(&c, pos, l, 1)).sum();
                assert!((sum - c.total[k][1]).abs() < 1e-12, "positive={positive} k={k}");
            }
        }
    }

    #[test]
    fn noise_free_limit_develops_the_mean() {
        let plane = vec![from_f64(0.5); 16];
        let out = layer_particle_model(plane, 4, 4, 2.0, f64::INFINITY, 0.97, 0, 0.0);
        assert!(out.iter().all(|&v| (to_f64(v) - 0.5).abs() < 1e-6));
    }

    #[test]
    fn multiplicative_unsharp_mask_keeps_the_mass() {
        let (w, h) = (9u32, 7u32);
        let mut plane: Vec<Scalar> =
            (0..w * h).map(|i| from_f64(0.2 + ((i * 7) % 11) as f64 * 0.1)).collect();
        let before: f64 = plane.iter().map(|&v| to_f64(v)).sum();
        multiplicative_unsharp_mask(&mut plane, w, h, 0.7, 1.5);
        let after: f64 = plane.iter().map(|&v| to_f64(v)).sum();
        assert!((after - before).abs() < 1e-5 * before);
        assert!(plane.iter().all(|&v| v > ZERO));
    }

    #[test]
    fn crystal_grain_conserves_mean_density_and_tiles_seamlessly() {
        let curves = curves();
        let s = GrainSettings { crystal_grain: true, blur: 0.0, mult_usm_amount: 0.0, ..settings() };
        let (w, h) = (32u32, 24u32);
        let mut full = ImageBuf::new(w, h);
        for px in full.pixels_mut() {
            px.copy_from_slice(&[from_f64(0.8), from_f64(1.0), from_f64(0.9)]);
        }
        let whole = apply_grain_tiled(full.clone(), 4.5, &s, &curves, false, false, (0, 0, w), None);
        let mut s_noblur = s.clone();
        s_noblur.blur_dye_clouds_um = 0.0;
        let whole_nb = apply_grain_tiled(full.clone(), 4.5, &s_noblur, &curves, false, false, (0, 0, w), None);
        let mut right_in = ImageBuf::new(16, h);
        for y in 0..h {
            for x in 0..16 {
                let v = full.get(x + 16, y);
                right_in.set(x, y, [v[0], v[1], v[2]]);
            }
        }
        let right_out = apply_grain_tiled(right_in, 4.5, &s_noblur, &curves, false, false, (16, 0, w), None);
        for y in 0..h {
            for x in 0..16 {
                let a = whole_nb.get(x + 16, y);
                let b = right_out.get(x, y);
                for ch in 0..3 {
                    assert!((to_f64(a[ch]) - to_f64(b[ch])).abs() < 1e-6);
                }
            }
        }
        for ch in 0..3 {
            let vals: Vec<f64> = whole.pixels().map(|p| to_f64(p[ch])).collect();
            let mean = vals.iter().sum::<f64>() / vals.len() as f64;
            let var = vals.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / vals.len() as f64;
            assert!(var > 1e-6, "expected crystal variance in ch {ch}");
            let expected = [0.8, 1.0, 0.9][ch];
            assert!((mean - expected).abs() < 0.08, "ch {ch}: mean={mean} vs expected={expected}");
        }
    }
}
