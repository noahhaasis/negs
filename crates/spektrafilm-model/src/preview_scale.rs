//! Pixel lengths in a frame rendered smaller than its export.
//!
//! The grain's blur, unsharp mask and clumps, the glare's blur and the
//! scanner's blur and unsharp mask are set in pixels of the export. A reduced
//! frame (a slider's, a limited preview) predicts the export area-averaged to
//! its size, so there each length shrinks by `scale`, the frame's size over
//! the export's. At 1 nothing here changes a number.
//!
//! Shrinking the lengths is right for the picture, but leaves the noise too
//! strong: a blur well under a pixel does almost nothing to noise drawn per
//! pixel, while at export size it took out part of what the averaging would
//! have kept. [`noise_gain`] is the ratio, worked out from the kernels.

use std::f64::consts::PI;

/// A pixel length of the export in a frame `scale` its size.
pub fn sigma(sigma: f64, scale: f64) -> f64 {
    if scale >= 1.0 { sigma } else { sigma * scale }
}

/// What per-pixel noise passes through, σ in the export's pixels.
#[derive(Debug, Clone)]
pub struct NoiseFilters {
    /// Gaussian blurs, one after another.
    pub blurs: Vec<f64>,
    /// Unsharp masks `[σ, amount]`, to first order.
    pub unsharp: Vec<[f64; 2]>,
    /// Parallel copies of the noise, summed, each its weight and the blurs it
    /// passes: the grain's clumps.
    pub bands: Vec<(f64, Vec<f64>)>,
}

/// Frequencies per axis, the midpoints of equal steps from 0 to Nyquist.
const FREQUENCIES: usize = 512;

fn frequency(i: usize) -> f64 {
    (i as f64 + 0.5) / (2 * FREQUENCIES) as f64
}

/// The response of `spektrafilm_math::gaussian`'s kernel: sampled and cut at
/// 3σ below σ = 3, recursive (as good as continuous) above.
fn response(sigma: f64) -> Vec<f64> {
    if sigma >= 3.0 {
        return (0..FREQUENCIES).map(|i| (-2.0 * (PI * sigma * frequency(i)).powi(2)).exp()).collect();
    }
    let radius = if sigma > 0.0 { (3.0 * sigma + 0.5) as usize } else { 0 };
    let taps: Vec<f64> = (1..=radius).map(|x| (-((x * x) as f64) / (2.0 * sigma * sigma)).exp()).collect();
    let sum = 1.0 + 2.0 * taps.iter().sum::<f64>();
    (0..FREQUENCIES)
        .map(|i| {
            let w = 2.0 * PI * frequency(i);
            (1.0 + 2.0 * taps.iter().enumerate().map(|(x, k)| k * (w * (x + 1) as f64).cos()).sum::<f64>()) / sum
        })
        .collect()
}

/// The power response of averaging the export's pixels down to one pixel of a
/// frame `scale` its size (`preview::downsample_area`), over the positions an
/// output pixel takes on the export's grid.
fn averaging_power(scale: f64) -> Vec<f64> {
    const POSITIONS: usize = 60;
    let width = 1.0 / scale;
    let lags = width.ceil() as usize + 1;
    let mut correlation = vec![0.0; lags + 1];
    for i in 0..POSITIONS {
        let start = (i as f64 * width).fract();
        let end = start + width;
        // An end that only rounding puts past a pixel adds an empty weight.
        let weights: Vec<f64> =
            (0..end.ceil() as usize).map(|j| (end.min(j as f64 + 1.0) - start.max(j as f64)).max(0.0) / width).collect();
        for (lag, c) in correlation.iter_mut().enumerate() {
            *c += weights.iter().zip(weights.iter().skip(lag)).map(|(a, b)| a * b).sum::<f64>() / POSITIONS as f64;
        }
    }
    (0..FREQUENCIES)
        .map(|i| {
            let w = 2.0 * PI * frequency(i);
            correlation[0] + 2.0 * correlation[1..].iter().enumerate().map(|(t, c)| c * (w * (t + 1) as f64).cos()).sum::<f64>()
        })
        .collect()
}

/// The variance white noise of variance 1 keeps through `filters`, their
/// lengths times `scale`, and then `power`.
///
/// The chain isn't separable, but it is a sum of terms that are, and so is
/// the product of any two of them.
fn variance(filters: &NoiseFilters, scale: f64, power: &[f64]) -> f64 {
    let mut terms = vec![(1.0, power.iter().map(|p| p.max(0.0).sqrt()).collect::<Vec<f64>>())];
    for &blur in &filters.blurs {
        let r = response(blur * scale);
        for (_, t) in &mut terms {
            t.iter_mut().zip(&r).for_each(|(v, r)| *v *= r);
        }
    }
    let mut split = |parts: &[(f64, Vec<f64>)]| {
        let through = |blurs: &[f64]| {
            blurs.iter().map(|s| response(s * scale)).fold(vec![1.0; FREQUENCIES], |mut all, r| {
                all.iter_mut().zip(&r).for_each(|(v, r)| *v *= r);
                all
            })
        };
        let parts: Vec<(f64, Vec<f64>)> = parts.iter().map(|(k, blurs)| (*k, through(blurs))).collect();
        terms = terms
            .iter()
            .flat_map(|(c, t)| parts.iter().map(move |(k, r)| (c * k, t.iter().zip(r).map(|(v, r)| v * r).collect())))
            .collect();
    };
    for &[sigma, amount] in &filters.unsharp {
        split(&[(1.0 + amount, vec![]), (-amount, vec![sigma])]);
    }
    if !filters.bands.is_empty() {
        split(&filters.bands);
    }
    let mut total = 0.0;
    for (i, (a, x)) in terms.iter().enumerate() {
        for (j, (b, y)) in terms.iter().enumerate().skip(i) {
            let axis = x.iter().zip(y).map(|(x, y)| x * y).sum::<f64>() / FREQUENCIES as f64;
            total += if i == j { 1.0 } else { 2.0 } * a * b * axis * axis;
        }
    }
    total
}

/// What to multiply the noise of a frame `scale` its export's size by, before
/// `filters`, so its RMS after them is the area-averaged export's. The frame's
/// noise is taken as already averaged: `scale` times the export's per pixel,
/// as fewer, larger pixels of film have it.
pub fn noise_gain(filters: &NoiseFilters, scale: f64) -> f64 {
    if scale >= 1.0 {
        return 1.0;
    }
    let export = variance(filters, 1.0, &averaging_power(scale));
    let frame = variance(filters, scale, &[1.0; FREQUENCIES]) * scale * scale;
    if export > 0.0 && frame > 0.0 { (export / frame).sqrt() } else { 1.0 }
}

/// What to multiply unit-variance spatially correlated noise (characterized by
/// its 1-D axis autocorrelation `acf_1d`, `acf_1d[0] == 1`) by, before
/// `filters`, so its variance after `filters` matches unit-variance white
/// noise passed through the same `filters`.
pub(crate) fn correlated_noise_gain(filters: &NoiseFilters, acf_1d: &[f64]) -> f64 {
    if acf_1d.is_empty() {
        return 1.0;
    }
    let power: Vec<f64> = (0..FREQUENCIES)
        .map(|i| {
            let w = 2.0 * PI * frequency(i);
            let s = acf_1d[0]
                + 2.0
                    * acf_1d[1..]
                        .iter()
                        .enumerate()
                        .map(|(t, c)| c * (w * (t + 1) as f64).cos())
                        .sum::<f64>();
            s.max(0.0)
        })
        .collect();
    let white = variance(filters, 1.0, &[1.0; FREQUENCIES]);
    let corr = variance(filters, 1.0, &power);
    if white > 0.0 && corr > 0.0 { (white / corr).sqrt() } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> NoiseFilters {
        NoiseFilters { blurs: vec![], unsharp: vec![], bands: vec![] }
    }

    #[test]
    fn full_size_changes_nothing() {
        assert_eq!(sigma(0.89, 1.0).to_bits(), 0.89f64.to_bits());
        assert_eq!(noise_gain(&NoiseFilters { blurs: vec![0.89], ..none() }, 1.0), 1.0);
    }

    #[test]
    fn unfiltered_noise_needs_no_gain_at_whole_ratios() {
        for scale in [0.5, 0.25, 0.2] {
            let gain = noise_gain(&none(), scale);
            assert!((gain - 1.0).abs() < 1e-6, "{scale}: {gain}");
        }
    }

    #[test]
    fn variance_matches_the_kernels() {
        // Two taps each side of 1-D kernel k: the 2-D variance is (Σk²)².
        let s: f64 = 0.89;
        let k: Vec<f64> = (-3i32..=3).map(|x| (-(x * x) as f64 / (2.0 * s * s)).exp()).collect();
        let sum: f64 = k.iter().sum();
        let want = k.iter().map(|v| (v / sum).powi(2)).sum::<f64>().powi(2);
        let got = variance(&NoiseFilters { blurs: vec![s], ..none() }, 1.0, &[1.0; FREQUENCIES]);
        assert!((got / want - 1.0).abs() < 1e-6, "{got} {want}");
    }
}
