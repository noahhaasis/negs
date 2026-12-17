//! Per-frame lab scanner metering: center-weighted trimmed linear-luminance
//! density balance, foliage/sky-safe chroma-gated colour cast estimate, and a
//! downsampled blurred-luma HyperTone guide.
//!
//! Computed once per frame on the CPU in f64 (with grain off) and passed into
//! both full-frame and tiled renders via `Pipeline::with_lab_meter`, so
//! preview, single-pass export, and tiled export are identical by construction.

use spektrafilm_math::image::ImageBuf;

use crate::params::LabAutoBalance;

/// Long-edge limit for the HyperTone blurred-luma guide.
const GUIDE_MAX_LONG: u32 = 192;

/// HyperTone blur radius as a fraction of the guide's short edge (soft
/// photographic contrast mask without sharp halo rings).
const GUIDE_SIGMA_FRAC: f64 = 0.08;

/// Share of the metered frame exposure departure corrected by `Density`/`Color`
/// auto balance (matching `negative::auto_print`'s Bartleson–Huboi partial
/// correction so dark/moody and high-key scenes keep their intent while
/// under/overexposed frames are still rescued).
const DENSITY_CORRECTION: f64 = 0.75;

/// Gentle center-weighting floor and Gaussian radius (in normalized coordinates
/// where the long edge spans `[-0.5, 0.5]`) for density metering.
const CENTER_WEIGHT_FLOOR: f64 = 0.40;
const CENTER_WEIGHT_SIGMA: f64 = 0.30;

/// Quantile trim bounds for linear-luminance density metering so specular
/// highlights (sun, lamps) and dead-black edges/rebates don't skew the meter.
const TRIM_LO_FRAC: f64 = 0.05;
const TRIM_HI_FRAC: f64 = 0.95;

/// Maximum per-channel colour cast correction in stops.
const MAX_COLOR_CAST_STOPS: f64 = 1.2;

/// Minimum surviving neutral weight fraction to trust an auto-colour estimate.
const MIN_NEUTRAL_FRACTION: f64 = 0.10;

/// Metering result for one frame, independent of scanner look / operator keys.
#[derive(Debug, Clone, PartialEq)]
pub struct LabMeter {
    /// Metered frame luminance offset in stops (0.0 = already at mid-grey).
    pub density_stops: f64,
    /// Zero-mean per-channel colour cast offset in stops (`[dr, dg, db]`).
    pub color_stops: [f64; 3],
    /// Blurred luminance guide width.
    pub guide_w: u32,
    /// Blurred luminance guide height.
    pub guide_h: u32,
    /// Blurred luminance guide in stops (`guide_w * guide_h`).
    pub guide: Vec<f32>,
    /// Guide mid-level in stops (the frame's metered luminance).
    pub guide_mid: f32,
}

impl Default for LabMeter {
    fn default() -> Self {
        Self {
            density_stops: 0.0,
            color_stops: [0.0; 3],
            guide_w: 1,
            guide_h: 1,
            guide: vec![0.0],
            guide_mid: 0.0,
        }
    }
}

impl LabMeter {
    /// Neutral identity meter (no density shift, no cast shift, flat zero guide).
    pub fn identity() -> Self {
        Self::default()
    }

    /// Resolve the per-channel balance offset in stops for the chosen auto mode.
    ///
    /// Positive / slide films already carry their final reversal exposure on the
    /// transparency, so `Density` leaves their calibrated exposure untouched
    /// (preventing high-contrast slide shadows from lifting highlights) while
    /// `Color` removes only the zero-mean colour cast.
    pub fn effective_balance(&self, auto: LabAutoBalance, is_bw: bool, is_positive: bool) -> [f64; 3] {
        let d = if is_positive { 0.0 } else { DENSITY_CORRECTION * self.density_stops };
        match auto {
            LabAutoBalance::Off => [0.0; 3],
            LabAutoBalance::Density => [d; 3],
            LabAutoBalance::Color => {
                if is_bw {
                    [d; 3]
                } else {
                    [
                        d + self.color_stops[0],
                        d + self.color_stops[1],
                        d + self.color_stops[2],
                    ]
                }
            }
        }
    }

    /// Bilinearly sample the HyperTone guide at normalized full-frame UV `[0, 1]`.
    #[inline]
    pub fn sample_guide(&self, u: f64, v: f64) -> f64 {
        if self.guide.is_empty() || self.guide_w == 0 || self.guide_h == 0 {
            return self.guide_mid as f64;
        }
        let gw = self.guide_w as f64;
        let gh = self.guide_h as f64;
        let x = (u * gw - 0.5).clamp(0.0, (gw - 1.0).max(0.0));
        let y = (v * gh - 0.5).clamp(0.0, (gh - 1.0).max(0.0));
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(self.guide_w as usize - 1);
        let y1 = (y0 + 1).min(self.guide_h as usize - 1);
        let fx = x - x0 as f64;
        let fy = y - y0 as f64;
        let w = self.guide_w as usize;
        let g00 = self.guide[y0 * w + x0] as f64;
        let g10 = self.guide[y0 * w + x1] as f64;
        let g01 = self.guide[y1 * w + x0] as f64;
        let g11 = self.guide[y1 * w + x1] as f64;
        let top = g00 * (1.0 - fx) + g10 * fx;
        let bot = g01 * (1.0 - fx) + g11 * fx;
        top * (1.0 - fy) + bot * fy
    }

    /// Compute `LabMeter` from an image of scene-exposure stops (`[r, g, b]`
    /// per pixel, already inverted for negatives or `log2(rgb/0.18)` for slides).
    /// Pixels that aren't finite are no part of the picture (a scanned
    /// negative's holder and rebate) and aren't metered.
    pub fn from_stops_image(stops: &ImageBuf, is_bw: bool) -> Self {
        let w = stops.width as usize;
        let h = stops.height as usize;
        if w == 0 || h == 0 {
            return Self::identity();
        }

        // Compute Rec.709 luminance per pixel in stops via linear light so
        // saturated colours keep their true perceived brightness.
        let mut luma = vec![0.0f64; w * h];
        for (i, px) in stops.data.chunks_exact(3).enumerate() {
            let r = px[0] as f64;
            let g = px[1] as f64;
            let b = px[2] as f64;
            if r.is_finite() && g.is_finite() && b.is_finite() {
                let y_lin = 0.2126 * r.clamp(-12.0, 14.0).exp2()
                    + 0.7152 * g.clamp(-12.0, 14.0).exp2()
                    + 0.0722 * b.clamp(-12.0, 14.0).exp2();
                luma[i] = y_lin.max(1e-12).log2();
            } else {
                luma[i] = f64::NAN;
            }
        }

        // 1. Center-weighted 5%–95% trimmed linear-luminance metering:
        //    averaging in linear light matches camera/enlarger exposure metering
        //    (avoiding the log-space Jensen's-inequality brightness lift and
        //    sky-penalising texture bias), while trimming the top/bottom 5%
        //    prevents specular highlights or black edges from skewing the frame.
        let max_dim = w.max(h) as f64;
        let inv_2sigma2 = 1.0 / (2.0 * CENTER_WEIGHT_SIGMA * CENTER_WEIGHT_SIGMA);
        let mut samples: Vec<(f64, f64)> = Vec::with_capacity(w * h);
        for y in 0..h {
            let ny = ((y as f64 + 0.5) / h as f64 - 0.5) * (h as f64 / max_dim);
            let ny2 = ny * ny;
            for x in 0..w {
                if luma[y * w + x].is_nan() {
                    continue;
                }
                let nx = ((x as f64 + 0.5) / w as f64 - 0.5) * (w as f64 / max_dim);
                let weight = CENTER_WEIGHT_FLOOR
                    + (1.0 - CENTER_WEIGHT_FLOOR) * (-(nx * nx + ny2) * inv_2sigma2).exp();
                samples.push((luma[y * w + x], weight));
            }
        }
        let density_stops =
            weighted_trimmed_linear_stops(&mut samples, TRIM_LO_FRAC, TRIM_HI_FRAC).clamp(-5.0, 5.0);

        // 2. Iterative chroma-gated colour cast estimate, explicitly rejecting
        //    green/yellow foliage and blue sky hues.
        let color_stops = if is_bw {
            [0.0; 3]
        } else {
            estimate_color_cast(stops, &luma, density_stops)
        };

        // 3. Downsampled blurred luminance guide for HyperTone; what isn't
        //    picture is as bright as the picture, so its edge isn't dodged.
        luma.iter_mut().filter(|v| v.is_nan()).for_each(|v| *v = density_stops);
        let (guide_w, guide_h, mut guide_f64) = downsample_luma(&luma, w, h, GUIDE_MAX_LONG as usize);
        let sigma = (guide_w.min(guide_h) as f64 * GUIDE_SIGMA_FRAC).max(1.0);
        gaussian_blur_2d(&mut guide_f64, guide_w, guide_h, sigma);
        let guide: Vec<f32> = guide_f64.into_iter().map(|v| v as f32).collect();

        Self {
            density_stops,
            color_stops,
            guide_w: guide_w as u32,
            guide_h: guide_h as u32,
            guide,
            guide_mid: density_stops as f32,
        }
    }
}

fn weighted_trimmed_linear_stops(samples: &mut [(f64, f64)], lo_frac: f64, hi_frac: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    let total_w: f64 = samples.iter().map(|&(_, w)| w).sum();
    if total_w <= 0.0 {
        return 0.0;
    }
    let lo_w = total_w * lo_frac;
    let hi_w = total_w * hi_frac;
    let mut acc_w = 0.0;
    let mut sum_lw = 0.0;
    let mut kept_w = 0.0;
    for &(v, w) in samples.iter() {
        let next_w = acc_w + w;
        let start = acc_w.max(lo_w);
        let end = next_w.min(hi_w);
        if end > start {
            let take = end - start;
            sum_lw += v.clamp(-12.0, 14.0).exp2() * take;
            kept_w += take;
        }
        acc_w = next_w;
    }
    if kept_w > 0.0 { (sum_lw / kept_w).max(1e-12).log2() } else { 0.0 }
}

/// Estimate zero-mean `[dr, dg, db]` colour cast in stops from near-neutral
/// midtone pixels, rejecting green/yellow foliage and azure/blue sky.
fn estimate_color_cast(stops: &ImageBuf, luma: &[f64], mid_luma: f64) -> [f64; 3] {
    let n = luma.len();
    if n == 0 {
        return [0.0; 3];
    }

    // Two-pass iterative estimate: pass 0 centres on [0, 0, 0], pass 1 refines
    // around the pass-0 estimate so strong global tungsten/daylight casts aren't
    // rejected as high-chroma objects.
    let mut est = [0.0f64; 3];
    for iter in 0..2 {
        let mut sum = [0.0f64; 3];
        let mut total_w = 0.0f64;
        let mut valid_n = 0usize;
        // Wider gate on pass 0 to capture genuine global light casts; tighter on pass 1.
        let chroma_sigma = if iter == 0 { 0.85 } else { 0.45 };

        for (i, px) in stops.data.chunks_exact(3).enumerate() {
            let y = luma[i];
            // Ignore extreme clipped highlights or deep blocked shadows.
            if y.is_nan() || (y - mid_luma).abs() > 2.8 {
                continue;
            }
            let r = px[0] as f64;
            let g = px[1] as f64;
            let b = px[2] as f64;
            if !(r.is_finite() && g.is_finite() && b.is_finite()) {
                continue;
            }
            valid_n += 1;

            let mean = (r + g + b) / 3.0;
            let d = [r - mean, g - mean, b - mean];
            // Residual relative to current cast estimate.
            let res = [d[0] - est[0], d[1] - est[1], d[2] - est[2]];
            let chroma = (res[0] * res[0] + res[1] * res[1] + res[2] * res[2]).sqrt();

            // Hue angle in RG/B opponent plane (relative to current estimate):
            // x = R - G (red positive, green negative)
            // y = B - (R+G)/2 (blue positive, yellow negative)
            let rg = res[0] - res[1];
            let by = res[2] - 0.5 * (res[0] + res[1]);
            let hue_deg = by.atan2(rg).to_degrees();

            // Reject saturated green/yellow foliage (rg < 0 or yellow-green sector)
            // and saturated azure/blue sky (blue sector).
            let is_foliage = (-170.0..=-55.0).contains(&hue_deg) && chroma > 0.14;
            let is_sky = (65.0..=165.0).contains(&hue_deg) && chroma > 0.22;
            if is_foliage || is_sky {
                continue;
            }

            let w_chroma = 1.0 / (1.0 + (chroma / chroma_sigma).powi(2));
            let w_luma = 1.0 / (1.0 + ((y - mid_luma) / 1.8).powi(2));
            let w = w_chroma * w_luma;
            sum[0] += d[0] * w;
            sum[1] += d[1] * w;
            sum[2] += d[2] * w;
            total_w += w;
        }

        if valid_n == 0 || total_w < MIN_NEUTRAL_FRACTION * (valid_n as f64) * 0.25 {
            return [0.0; 3];
        }

        let mut next = [sum[0] / total_w, sum[1] / total_w, sum[2] / total_w];
        let m = (next[0] + next[1] + next[2]) / 3.0;
        for v in &mut next {
            *v = (*v - m).clamp(-MAX_COLOR_CAST_STOPS, MAX_COLOR_CAST_STOPS);
        }
        est = next;
    }

    est
}

fn downsample_luma(luma: &[f64], w: usize, h: usize, max_long: usize) -> (usize, usize, Vec<f64>) {
    let long = w.max(h);
    if long <= max_long {
        return (w, h, luma.to_vec());
    }
    let scale = max_long as f64 / long as f64;
    let dw = ((w as f64 * scale).round() as usize).max(1);
    let dh = ((h as f64 * scale).round() as usize).max(1);
    let mut out = vec![0.0f64; dw * dh];
    for y in 0..dh {
        let y0 = (y * h) / dh;
        let y1 = (((y + 1) * h) / dh).max(y0 + 1).min(h);
        for x in 0..dw {
            let x0 = (x * w) / dw;
            let x1 = (((x + 1) * w) / dw).max(x0 + 1).min(w);
            let mut sum = 0.0;
            let mut cnt = 0usize;
            for sy in y0..y1 {
                let row = sy * w;
                for sx in x0..x1 {
                    sum += luma[row + sx];
                    cnt += 1;
                }
            }
            out[y * dw + x] = if cnt > 0 { sum / cnt as f64 } else { 0.0 };
        }
    }
    (dw, dh, out)
}

fn gaussian_blur_2d(buf: &mut [f64], w: usize, h: usize, sigma: f64) {
    let radius = (sigma * 3.0).ceil().max(1.0) as usize;
    let mut kernel = Vec::with_capacity(radius * 2 + 1);
    let inv2s2 = 1.0 / (2.0 * sigma * sigma);
    let mut ksum = 0.0;
    for i in -(radius as isize)..=(radius as isize) {
        let v = (-(i * i) as f64 * inv2s2).exp();
        kernel.push(v);
        ksum += v;
    }
    for v in &mut kernel {
        *v /= ksum;
    }

    let mut tmp = vec![0.0f64; w * h];
    // Horizontal pass (clamp-to-edge).
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0;
            for (ki, &kv) in kernel.iter().enumerate() {
                let dx = ki as isize - radius as isize;
                let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                acc += buf[row + sx] * kv;
            }
            tmp[row + x] = acc;
        }
    }
    // Vertical pass (clamp-to-edge).
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0;
            for (ki, &kv) in kernel.iter().enumerate() {
                let dy = ki as isize - radius as isize;
                let sy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                acc += tmp[sy * w + x] * kv;
            }
            buf[y * w + x] = acc;
        }
    }
}
