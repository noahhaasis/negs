//! L1 33³ tetrahedral lookup table: developed film dye densities (CMY) →
//! Status M net density above film base → per-channel grey-axis inverse →
//! scene exposure in stops relative to film mid-grey (`0.0` at 18% grey).
//!
//! Pinning each film's grey axis through Status M guarantees that neutral greys
//! render neutral on every film stock in the catalogue with zero third-party
//! calibration scans.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use rayon::prelude::*;
use spektrafilm_math::tetra3d::tetrahedral_interp;

use super::status_m::StatusM;
use crate::negative::NeutralAxis;
use crate::params::RuntimeParams;
use crate::pipeline::Pipeline;
use crate::profile::Profile;

/// LUT resolution per axis (`33³ = 35,937` nodes).
pub const LUT_STEPS: usize = 33;

/// Grey-axis sampling bounds matching `crate::negative::STOPS` (`-6..=+6` stops, 0.25 step).
const AXIS_MIN_STOP: f64 = -6.0;
const AXIS_STEP: f64 = 0.25;

/// Cached `CMY -> scene stops` 3D lookup table for one film + development setup.
#[derive(Debug, Clone)]
pub struct LabExposureLut {
    /// Flat `steps³ × 3` f64 table (cyan slowest, yellow fastest).
    table: Vec<f64>,
    pub steps: usize,
    pub data_min: [f64; 3],
    pub data_max: [f64; 3],
    pub inv: [f64; 3],
}

fn f64_bits(v: f64) -> u64 {
    if v.is_nan() {
        u64::MAX
    } else if v == 0.0 {
        0
    } else {
        v.to_bits()
    }
}

/// Stable hash of everything that affects the film's `CMY -> stops` mapping:
/// film stock, curves/development, base tuning, DIR couplers, and halation equilibrium,
/// and how a grey reaches the film (camera filter, input colour, spectral method).
fn lut_cache_key(film: &Profile, params: &RuntimeParams) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    film.info.name.hash(&mut h);
    film.info.viewing_illuminant.hash(&mut h);
    params.film_render.development_time.map(f64_bits).hash(&mut h);
    params.film_render.base.active.hash(&mut h);
    for v in [
        params.film_render.base.scale,
        params.film_render.base.tilt,
        params.film_render.base.cyan,
        params.film_render.base.magenta,
        params.film_render.base.yellow,
    ] {
        f64_bits(v).hash(&mut h);
    }
    params.film_render.dir_couplers.active.hash(&mut h);
    f64_bits(params.film_render.dir_couplers.amount).hash(&mut h);
    f64_bits(params.film_render.dir_couplers.inhibition_samelayer).hash(&mut h);
    f64_bits(params.film_render.dir_couplers.inhibition_interlayer).hash(&mut h);
    params.film_render.halation.active.hash(&mut h);
    f64_bits(params.film_render.halation.scatter_amount).hash(&mut h);
    f64_bits(params.film_render.halation.halation_amount).hash(&mut h);
    // Include density curve morph (all fields).
    let m = &params.film_render.density_curves_morph;
    m.active.hash(&mut h);
    if m.active {
        if let Ok(s) = serde_json::to_string(m) {
            s.hash(&mut h);
        }
    }
    // The table's grey axis is filmed through the camera's filter, from the
    // input colour space, by the chosen spectral method.
    params.camera.color_filter.hash(&mut h);
    params.io.input_color_space.hash(&mut h);
    for part in [serde_json::to_string(&params.io.input_gamut_compress), serde_json::to_string(&params.settings)] {
        part.ok().hash(&mut h);
    }
    // Include grain density_min since it sets the lower LUT bound.
    for v in crate::grain::density_min(film, params) {
        f64_bits(v).hash(&mut h);
    }
    // Include profile dye density fingerprint so distinct profiles with the same
    // name (e.g. unit test fixtures) never collide.
    for row in &film.data.channel_density {
        for &v in row {
            f64_bits(v).hash(&mut h);
        }
    }
    h.finish()
}

fn cache() -> &'static Mutex<HashMap<u64, Arc<LabExposureLut>>> {
    static CACHE: OnceLock<Mutex<HashMap<u64, Arc<LabExposureLut>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Invert a monotone 1D table `net_curve[i]` sampled at `AXIS_MIN_STOP + i * AXIS_STEP`
/// with smooth linear slope extrapolation outside the tabulated range.
fn invert_monotone_axis(net: f64, axis: &[f64]) -> f64 {
    let n = axis.len();
    debug_assert!(n >= 2);
    if !net.is_finite() {
        return net;
    }
    if net <= axis[0] {
        // Find a meaningful positive slope near the low end to extrapolate cleanly.
        let mut slope = 0.0;
        for j in 1..n {
            if axis[j] > axis[0] + 1e-4 {
                slope = (axis[j] - axis[0]) / (j as f64 * AXIS_STEP);
                break;
            }
        }
        if slope > 1e-4 {
            return (AXIS_MIN_STOP + (net - axis[0]) / slope).max(-12.0);
        }
        return AXIS_MIN_STOP;
    }
    let last = n - 1;
    let max_stop = AXIS_MIN_STOP + last as f64 * AXIS_STEP;
    if net >= axis[last] {
        let mut slope = 0.0;
        for j in (0..last).rev() {
            if axis[last] > axis[j] + 1e-4 {
                slope = (axis[last] - axis[j]) / ((last - j) as f64 * AXIS_STEP);
                break;
            }
        }
        if slope > 1e-4 {
            return (max_stop + (net - axis[last]) / slope).min(14.0);
        }
        return max_stop;
    }
    let i = axis.partition_point(|&v| v < net).clamp(1, last);
    let (v0, v1) = (axis[i - 1], axis[i]);
    let t = if v1 > v0 { (net - v0) / (v1 - v0) } else { 0.0 };
    AXIS_MIN_STOP + (i as f64 - 1.0 + t) * AXIS_STEP
}

impl LabExposureLut {
    /// Get or build the cached L1 exposure LUT for `pipeline`'s film and settings.
    pub fn for_pipeline(pipeline: &Pipeline) -> Arc<Self> {
        let key = lut_cache_key(&pipeline.film, &pipeline.params);
        {
            let guard = cache().lock().expect("lab lut cache mutex");
            if let Some(hit) = guard.get(&key) {
                return Arc::clone(hit);
            }
        }

        let built = Arc::new(Self::build(pipeline));
        {
            let mut guard = cache().lock().expect("lab lut cache mutex");
            if guard.len() > 64 {
                guard.clear();
            }
            guard.insert(key, Arc::clone(&built));
        }
        built
    }

    fn build(pipeline: &Pipeline) -> Self {
        let film = &pipeline.film;
        let params = &pipeline.params;
        let status_m = StatusM::global();

        let channel_density: Vec<[f64; 3]> = film
            .data
            .channel_density
            .iter()
            .map(|r| [0, 1, 2].map(|c| r.get(c).copied().unwrap_or(0.0)))
            .collect();
        let base = crate::bases::film_base_density(film, params);
        let bare = status_m.density([0.0; 3], &channel_density, &base);

        // Build the film's grey axis in dye CMY (from -6 to +6 stops at 0.25 step)
        // and push each grey through Status M to get monotone net-density axes.
        let axis = NeutralAxis::new(pipeline);
        let n_stops = ((-AXIS_MIN_STOP * 2.0) / AXIS_STEP).round() as usize + 1;
        let mut net_axes: [Vec<f64>; 3] = [
            Vec::with_capacity(n_stops),
            Vec::with_capacity(n_stops),
            Vec::with_capacity(n_stops),
        ];
        for i in 0..n_stops {
            let stop = AXIS_MIN_STOP + i as f64 * AXIS_STEP;
            let cmy = axis.density([stop; 3]);
            let d = status_m.density(cmy, &channel_density, &base);
            for c in 0..3 {
                let net = (d[c] - bare[c]).max(0.0);
                let prev = net_axes[c].last().copied().unwrap_or(0.0);
                // Ensure strict non-decreasing monotonicity for clean inversion.
                net_axes[c].push(net.max(prev));
            }
        }

        // LUT domain bounds: from below zero (grain troughs) to slightly above dmax.
        let curves = film.density_curves_f64();
        let mut dmax_curves = [f64::NEG_INFINITY; 3];
        for row in &curves {
            for c in 0..3 {
                if row[c].is_finite() && row[c] > dmax_curves[c] {
                    dmax_curves[c] = row[c];
                }
            }
        }
        let gmin = crate::grain::density_min(film, params);
        let mut data_min = [0.0; 3];
        let mut data_max = [0.0; 3];
        for c in 0..3 {
            data_min[c] = (-gmin[c] - 0.05).min(-0.05);
            let mx = if dmax_curves[c].is_finite() { dmax_curves[c] } else { 3.0 };
            // Give a little headroom above the curve top for grain peaks.
            data_max[c] = (mx + 0.25).max(data_min[c] + 1.0);
        }

        let steps = LUT_STEPS;
        let step_inv = (steps - 1) as f64;
        let total = steps * steps * steps;
        let mut table = vec![0.0f64; total * 3];

        table.par_chunks_exact_mut(3).enumerate().for_each(|(idx, out)| {
            let k = idx % steps;
            let j = (idx / steps) % steps;
            let i = idx / (steps * steps);
            let cmy = [
                data_min[0] + (data_max[0] - data_min[0]) * (i as f64) / step_inv,
                data_min[1] + (data_max[1] - data_min[1]) * (j as f64) / step_inv,
                data_min[2] + (data_max[2] - data_min[2]) * (k as f64) / step_inv,
            ];
            let d = status_m.density(cmy, &channel_density, &base);
            for c in 0..3 {
                let net = d[c] - bare[c];
                out[c] = invert_monotone_axis(net, &net_axes[c]);
            }
        });

        let inv = [0, 1, 2].map(|c| step_inv / (data_max[c] - data_min[c]));
        let mut lut = Self { table, steps, data_min, data_max, inv };

        // Pin exact mid-grey CMY to [0.0, 0.0, 0.0] stops so interpolation
        // rounding never introduces a tint on mid-grey.
        let mid_cmy = axis.density([0.0; 3]);
        let residual = lut.stops(mid_cmy);
        if residual.iter().all(|v| v.is_finite()) {
            for px in lut.table.chunks_exact_mut(3) {
                px[0] -= residual[0];
                px[1] -= residual[1];
                px[2] -= residual[2];
            }
        }
        lut
    }

    /// Evaluate scene exposure stops for dye densities `cmy`.
    #[inline]
    pub fn stops(&self, cmy: [f64; 3]) -> [f64; 3] {
        let q = [0, 1, 2].map(|c| (cmy[c] - self.data_min[c]) * self.inv[c]);
        tetrahedral_interp(&self.table, self.steps, q[0], q[1], q[2])
    }

    /// Flat `[r, g, b, 0.0]` f32 table for GPU storage buffer upload.
    pub fn to_gpu_rgba_f32(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity((self.table.len() / 3) * 4);
        for px in self.table.chunks_exact(3) {
            out.push(px[0] as f32);
            out.push(px[1] as f32);
            out.push(px[2] as f32);
            out.push(0.0);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A setting changed in a running app gets its own table, not the one
    /// cached for the settings before it.
    #[test]
    fn a_changed_setting_gets_its_own_table() {
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let table = |change: &dyn Fn(&mut RuntimeParams)| {
            let mut params = RuntimeParams::default();
            params.lab_scan.active = true;
            change(&mut params);
            let load = |name| crate::profile::load_profile_by_name(&data, name).unwrap();
            let pipeline = Pipeline::new_with_spectral(load("kodak_portra_400"), load("kodak_portra_endura"), params, &data).unwrap();
            let cached = LabExposureLut::for_pipeline(&pipeline);
            assert_eq!(cached.table, LabExposureLut::build(&pipeline).table);
            cached
        };
        let plain = table(&|_| {});
        let filtered = table(&|p| p.camera.color_filter = "hoya_r1".into());
        assert_ne!(plain.table, filtered.table);
        table(&|p| p.settings.rgb_to_raw_method = "mallett2019".into());
        table(&|p| p.settings.apply_hanatos2025_adaptation_window = false);
        table(&|p| p.settings.use_cat16 = false);
        table(&|p| p.io.input_color_space = "Adobe RGB (1998)".into());
        table(&|p| p.io.input_gamut_compress.algorithm = "off".into());
        table(&|p| p.film_render.development_time = Some(5.0));
        table(&|p| p.film_render.dir_couplers.gamma_samelayer_rgb = Some([0.1; 3]));
        // Back to the first settings, the first table.
        assert_eq!(plain.table, table(&|_| {}).table);
    }
}
