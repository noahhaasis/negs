//! single-channel highlight reconstruction, clipping
//! statistics, and the per-image confidence score.
//!
//! ## Why this exists
//!
//! When one channel of a photosite saturates, that channel carries no
//! information. Demosaicing propagates the saturated value, and the camera
//! matrix then mixes it into every output channel, so a clipped warm highlight
//! renders as a cyan or magenta fringe. This module estimates what the clipped
//! channel *would* have read, using the local ratio between channels taken from
//! nearby pixels that did not clip.
//!
//! ## Why the ratio approach, and why it needs headroom
//!
//! Reconstruction only means something if the buffer can hold the answer. A
//! clipped red channel at a specular highlight was reading 1.4, maybe 3.0; if the
//! buffer stops at 1.0 there is nothing to reconstruct *to*, and the only options
//! left are cosmetic - desaturate the highlight and hope. So this runs on
//! scene-referred linear data whose ceiling is not 1.0.
//!
//! The ratios are taken from a coarse block grid rather than a per-pixel window
//! so that a highlight containing no unclipped neighbours of the clipped channel
//! still has a usable estimate, while the estimate stays local enough to follow
//! a colour gradient across the frame.

/// A channel is treated as clipped at or above this value. The mosaic is
/// normalized to `[0, 1]` by the black and white levels, so 1.0 is saturation;
/// the small margin below it absorbs the demosaic's interpolation overshoot,
/// which is exactly what makes a highlight fringe in the first place.
pub const CLIP_THRESHOLD: f32 = 0.995;

/// Signals below this are treated as noise and excluded from ratio estimates.
const MIN_SIGNAL: f32 = 0.02;

/// Ratio grid resolution: `RATIO_GRID x RATIO_GRID` blocks over the frame.
const RATIO_GRID: usize = 16;

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ClipStats {
    /// Photosites (here: post-demosaic pixels) with at least one clipped channel.
    pub clipped_pixels: usize,
    /// Clipped pixels where every channel was clipped, so no ratio could be
    /// taken and nothing could be reconstructed.
    pub unreconstructable: usize,
    /// Per-channel clipped counts, R/G/B.
    pub per_channel: [usize; 3],
    pub total_pixels: usize,
}

impl ClipStats {
    pub fn clipped_fraction(&self) -> f32 {
        if self.total_pixels == 0 {
            0.0
        } else {
            self.clipped_pixels as f32 / self.total_pixels as f32
        }
    }

    pub fn unreconstructable_fraction(&self) -> f32 {
        if self.total_pixels == 0 {
            0.0
        } else {
            self.unreconstructable as f32 / self.total_pixels as f32
        }
    }
}

/// Count clipped pixels without changing anything.
pub fn analyze_clipping(rgb: &[f32], width: usize, height: usize) -> ClipStats {
    let mut s = ClipStats {
        total_pixels: width * height,
        ..ClipStats::default()
    };
    for px in rgb.chunks_exact(3) {
        let mut any = false;
        let mut all = true;
        for (c, v) in px.iter().enumerate() {
            if *v >= CLIP_THRESHOLD {
                s.per_channel[c] += 1;
                any = true;
            } else {
                all = false;
            }
        }
        if any {
            s.clipped_pixels += 1;
            if all {
                s.unreconstructable += 1;
            }
        }
    }
    s
}

/// Per-pixel sensor clipping mask: 1 where any camera channel reached [`CLIP_THRESHOLD`].
///
/// This is the input the display transform needs to tell a blown highlight from a
/// saturated colour that merely sits at white level (docs/highlight-clipping.md). It must be
/// taken **before** reconstruction, which rewrites the clipped values.
pub fn clipping_mask(rgb: &[f32]) -> Vec<u8> {
    rgb.chunks_exact(3)
        .map(|px| u8::from(px.iter().any(|v| *v >= CLIP_THRESHOLD)))
        .collect()
}

/// The strongest of the channels *other than* `c`, used as the reference level
/// for `c`. Excluding `c` is the whole point: a channel's ratio to the overall
/// maximum is 1.0 whenever it is the maximum, which is exactly the case where it
/// clips and where a ratio is most needed.
fn reference_for(px: &[f32], c: usize) -> f32 {
    (0..3)
        .filter(|o| *o != c)
        .map(|o| px[o])
        .fold(0.0f32, f32::max)
}

fn block_index(x: usize, y: usize, w: usize, h: usize) -> usize {
    let bx = (x * RATIO_GRID / w.max(1)).min(RATIO_GRID - 1);
    let by = (y * RATIO_GRID / h.max(1)).min(RATIO_GRID - 1);
    by * RATIO_GRID + bx
}

/// Median of a slice, using `select_nth_unstable` so it stays O(n).
fn median(v: &mut [f32]) -> Option<f32> {
    if v.is_empty() {
        return None;
    }
    let mid = v.len() / 2;
    let (_, m, _) = v.select_nth_unstable_by(mid, |a, b| {
        a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
    });
    Some(*m)
}

/// Reconstruct single-channel clipping in interleaved RGB, in place.
///
/// Intended to run on **demosaiced camera RGB, before the colour matrix**, because
/// that is where the clipping physically happened. Values may be written above
/// 1.0, which is the point: the buffer is scene-referred and the highlight
/// rolloff downstream is what compresses them.
///
/// `strength` in `[0, 1]` blends between leaving the pixel alone (0) and taking
/// the ratio estimate fully (1).
///
/// Returns the clipping statistics measured **before** reconstruction.
pub fn reconstruct_highlights(
    rgb: &mut [f32],
    width: usize,
    height: usize,
    strength: f32,
) -> ClipStats {
    let stats = analyze_clipping(rgb, width, height);
    if stats.clipped_pixels == 0 {
        return stats;
    }
    let strength = strength.clamp(0.0, 1.0);
    if strength == 0.0 {
        return stats;
    }

    // ── Pass 1: per-block, per-channel ratio to the strongest unclipped channel.
    // Ratios are collected into buckets and reduced by median, which is robust to
    // a few outlying pixels (specular glints, dust) in a way a mean is not.
    let mut buckets: Vec<[Vec<f32>; 3]> = (0..RATIO_GRID * RATIO_GRID)
        .map(|_| [Vec::new(), Vec::new(), Vec::new()])
        .collect();
    for (i, px) in rgb.chunks_exact(3).enumerate() {
        let (x, y) = (i % width.max(1), i / width.max(1));
        let b = block_index(x, y, width, height);
        for c in 0..3 {
            // A clipped channel carries no ratio information.
            if px[c] >= CLIP_THRESHOLD {
                continue;
            }
            // The reference for channel `c` must be a *different* channel. Using
            // the maximum over all three would make the ratio of the brightest
            // channel exactly 1.0 by definition - and the brightest channel is
            // usually the one that clips, so nothing would ever be reconstructed.
            let guide = reference_for(px, c);
            if guide > MIN_SIGNAL && guide < CLIP_THRESHOLD {
                buckets[b][c].push(px[c] / guide);
            }
        }
    }
    let mut ratios = vec![[1.0f32; 3]; RATIO_GRID * RATIO_GRID];
    let mut have = vec![[false; 3]; RATIO_GRID * RATIO_GRID];
    for (b, bkt) in buckets.iter_mut().enumerate() {
        for c in 0..3 {
            if let Some(m) = median(&mut bkt[c]) {
                // A channel that is never clipped in this block has ratio 1.0 by
                // construction when it *is* the guide, so clamping the estimate
                // into a sane band keeps a stray value from inventing a colour.
                ratios[b][c] = m.clamp(0.0, 4.0);
                have[b][c] = true;
            }
        }
    }

    // A large clipped region has no unclipped sample of that channel *anywhere*
    // inside it, so the interior blocks would fall back to a ratio of 1.0 and stay
    // wrong. Grow known ratios outward from the boundary blocks until nothing
    // changes, then fall back to the frame-wide median for a channel that clipped
    // everywhere.
    for c in 0..3 {
        let mut known: Vec<f32> = (0..RATIO_GRID * RATIO_GRID)
            .filter(|b| have[*b][c])
            .map(|b| ratios[b][c])
            .collect();
        let fallback = median(&mut known).unwrap_or(1.0);
        for _ in 0..(RATIO_GRID * 2) {
            let snapshot = ratios.clone();
            let filled = have.clone();
            let mut changed = false;
            for by in 0..RATIO_GRID {
                for bx in 0..RATIO_GRID {
                    let b = by * RATIO_GRID + bx;
                    if filled[b][c] {
                        continue;
                    }
                    let mut sum = 0.0f32;
                    let mut n = 0u32;
                    for (dx, dy) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                        let nx = bx as isize + dx;
                        let ny = by as isize + dy;
                        if nx < 0
                            || ny < 0
                            || nx >= RATIO_GRID as isize
                            || ny >= RATIO_GRID as isize
                        {
                            continue;
                        }
                        let nb = ny as usize * RATIO_GRID + nx as usize;
                        if filled[nb][c] {
                            sum += snapshot[nb][c];
                            n += 1;
                        }
                    }
                    if n > 0 {
                        ratios[b][c] = sum / n as f32;
                        have[b][c] = true;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for b in 0..RATIO_GRID * RATIO_GRID {
            if !have[b][c] {
                ratios[b][c] = fallback;
            }
        }
    }

    // ── Pass 2: repair each clipped pixel from its block's ratios.
    for (i, px) in rgb.chunks_exact_mut(3).enumerate() {
        if !(0..3).any(|c| px[c] >= CLIP_THRESHOLD) {
            continue;
        }
        let (x, y) = (i % width.max(1), i / width.max(1));
        let b = block_index(x, y, width, height);
        for c in 0..3 {
            if px[c] < CLIP_THRESHOLD {
                continue;
            }
            // The same reference Pass 1 used. If it is itself clipped there is
            // nothing trustworthy to anchor to, so the pixel is left alone and the
            // confidence score reports it as unreconstructable.
            let guide = reference_for(px, c);
            if guide <= MIN_SIGNAL || guide >= CLIP_THRESHOLD {
                continue;
            }
            // A clipped reading is a *lower bound* on the truth: the channel read
            // at least this much before it saturated. So the estimate may raise
            // the channel but must never lower it. Without this floor, a block
            // whose unclipped pixels sit at a lower channel ratio than the
            // clipped core would pull the highlight *down* below what was
            // measured - strictly worse than leaving it alone. The gradient
            // fixture in these tests is exactly that case.
            let estimate = (ratios[b][c] * guide).max(px[c]);
            px[c] = px[c] + (estimate - px[c]) * strength;
        }
    }
    stats
}

/// The per-image confidence score described in decode & recovery: driven by the
/// clipped pixel fraction, the demosaic streak score, and - on the JPEG path -
/// the Clarity magnitude, which is the one stage with no clean inverse.
/// `Default` means **not computed**, not "perfectly good": `score` comes out 0.0
/// and `reasons` is empty. Paths that reload a neutral buffer for rendering do
/// not recompute it, and a 0.0 there must not be read as a quality claim.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize)]
pub struct Confidence {
    /// `0.0` (do not trust this neutral) to `1.0` (nothing known to be wrong).
    pub score: f32,
    pub clipped_fraction: f32,
    pub unreconstructable_fraction: f32,
    pub demosaic_streak_score: f32,
    /// Clarity magnitude on the JPEG path; `None` for RAF input.
    pub clarity: Option<i32>,
    /// Human-readable reasons, most significant first. Empty means nothing
    /// degraded the score.
    pub reasons: Vec<String>,
}

impl Confidence {
    /// Below this the UI shows the persistent banner (decode & recovery).
    pub const BANNER_THRESHOLD: f32 = 0.6;

    pub fn warrants_banner(&self) -> bool {
        self.score < Self::BANNER_THRESHOLD
    }

    pub fn compute(
        clip: &ClipStats,
        demosaic_streak_score: f32,
        clarity: Option<i32>,
        streak_threshold: f32,
    ) -> Self {
        let mut score = 1.0f32;
        let mut reasons = Vec::new();

        // Clipping is the dominant driver: it is information that was destroyed
        // rather than merely corrupted. Weighted on the *unreconstructable*
        // fraction hardest, because those pixels are guesses at best.
        let cf = clip.clipped_fraction();
        let uf = clip.unreconstructable_fraction();
        let clip_penalty = (cf * 3.0).min(0.5) + (uf * 6.0).min(0.5);
        if clip_penalty > 0.0 {
            score -= clip_penalty;
            reasons.push(format!(
                "{:.2}% of pixels clipped ({:.2}% in every channel)",
                cf * 100.0,
                uf * 100.0
            ));
        }

        // Demosaicing artifacts poison every downstream colour measurement, so a
        // frame over the gate's threshold is discounted proportionally.
        if demosaic_streak_score > streak_threshold {
            let over = (demosaic_streak_score / streak_threshold).clamp(1.0, 3.0) - 1.0;
            score -= (0.30 * over).min(0.35);
            reasons.push(format!(
                "demosaic streak score {demosaic_streak_score:.4} is above the {streak_threshold:.4} threshold"
            ));
        }

        // Clarity has no clean inverse, so a JPEG shot with it cannot be
        // neutralized faithfully. It does not apply to RAF input.
        if let Some(c) = clarity {
            if c != 0 {
                let over = (c.abs() as f32 / 5.0).clamp(0.0, 1.0);
                score -= 0.35 * over;
                reasons.push(format!("Clarity {c} has no clean inverse"));
            }
        }

        Confidence {
            score: score.clamp(0.0, 1.0),
            clipped_fraction: cf,
            unreconstructable_fraction: uf,
            demosaic_streak_score,
            clarity,
            reasons,
        }
    }

    /// Confidence for a JPEG-only derivation.
    ///
    /// A JPEG has already been through the camera's rendered pipeline (film LUT,
    /// tone curves, Clarity/NR, 8-bit quantisation). Undoing it is an
    /// approximation at best, so the score starts below 1.0 for structural
    /// reasons and is then discounted by the losses that are actually visible.
    /// `inverse_calibrated` is false until a fitted inverse artifact exists
    /// (Task 7); it is a parameter rather than a constant so the day the artifact
    /// arrives this call site does not have to be rediscovered.
    pub fn derived_from_jpeg(
        clip: &ClipStats,
        clarity: Option<i32>,
        recipe_known: bool,
        inverse_calibrated: bool,
    ) -> Self {
        let mut score = 1.0f32;
        let mut reasons = Vec::new();

        // Structural: an sRGB JPEG is not a RAW measurement.
        score -= 0.20;
        reasons.push(
            "derived from an 8-bit sRGB JPEG: this is an approximate inverse, not a RAF-level reconstruction"
                .to_string(),
        );
        if !recipe_known {
            score -= 0.15;
            reasons.push(
                "the recipe is unknown, so the camera's rendered stages cannot be undone"
                    .to_string(),
            );
        } else {
            reasons.push(
                "recipe recovered from EXIF; the rendered stages are still analytic approximations"
                    .to_string(),
            );
        }
        if !inverse_calibrated {
            score -= 0.10;
            reasons.push("no calibrated inverse artifact is installed (Task 7)".to_string());
        }

        let cf = clip.clipped_fraction();
        let uf = clip.unreconstructable_fraction();
        let clip_penalty = (cf * 3.0).min(0.4) + (uf * 6.0).min(0.4);
        if clip_penalty > 0.0 {
            score -= clip_penalty;
            reasons.push(format!(
                "{:.2}% of pixels clipped ({:.2}% in every channel)",
                cf * 100.0,
                uf * 100.0
            ));
        }
        if let Some(c) = clarity {
            if c != 0 {
                let over = (c.abs() as f32 / 5.0).clamp(0.0, 1.0);
                score -= 0.15 * over;
                reasons.push(format!("Clarity {c} has no clean inverse"));
            }
        }

        Confidence {
            score: score.clamp(0.0, 1.0),
            clipped_fraction: cf,
            unreconstructable_fraction: uf,
            demosaic_streak_score: 0.0,
            clarity,
            reasons,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a smooth test image from a per-pixel "true" value function, then
    /// clip it, so the tests know the answer they are reconstructing *to*.
    fn synthetic(w: usize, h: usize) -> Vec<f32> {
        let mut v = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                // A warm gradient: red rises fastest, blue slowest, so red is the
                // channel that clips. Background stays well below saturation.
                let t = (x + y) as f32 / (w + h) as f32;
                v.push(0.25 + t * 1.5); // R: exceeds 1.0 past t ~= 0.5
                v.push(0.30 + t * 0.10); // G
                v.push(0.28 + t * 0.05); // B
            }
        }
        v
    }

    fn clip_in_place(v: &mut [f32]) {
        for x in v.iter_mut() {
            if *x > 1.0 {
                *x = 1.0;
            }
        }
    }

    #[test]
    fn analyze_finds_nothing_in_an_unclipped_image() {
        let v: Vec<f32> = (0..9 * 9 * 3).map(|i| (i % 97) as f32 / 200.0).collect();
        let s = analyze_clipping(&v, 9, 9);
        assert_eq!(s.clipped_pixels, 0);
        assert_eq!(s.total_pixels, 81);
        assert_eq!(s.clipped_fraction(), 0.0);
    }

    #[test]
    fn analyze_counts_per_channel_and_unreconstructable_correctly() {
        // One pixel with red clipped, one with all three, one clean.
        let v = vec![
            1.0, 0.5, 0.5, // red only
            1.0, 1.0, 1.0, // everything
            0.2, 0.3, 0.4, // clean
        ];
        let s = analyze_clipping(&v, 3, 1);
        assert_eq!(s.clipped_pixels, 2);
        assert_eq!(s.unreconstructable, 1);
        assert_eq!(s.per_channel, [2, 1, 1]);
        assert_eq!(s.total_pixels, 3);
    }

    /// A bright blob of **constant chromaticity** on a dark neutral background.
    ///
    /// Constant chromaticity across a block is the assumption ratio-based
    /// reconstruction rests on, so the fixture is built to satisfy it and the
    /// algorithm can then be checked against a known answer. `blob_ratio_is_
    /// the_answer_the_estimator_should_find` pins that assumption numerically.
    fn blob(w: usize, h: usize) -> Vec<f32> {
        const K_R: f32 = 1.6; // the blob's true R/G
        const K_B: f32 = 0.9; // and B/G
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        let mut v = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let d = (((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt())
                    / (w.min(h) as f32 / 2.0);
                // G rises toward the centre; at the core R = 1.44, so red clips.
                let g = 0.1 + 0.8 * (1.0 - d).clamp(0.0, 1.0);
                v.push(g * K_R);
                v.push(g);
                v.push(g * K_B);
            }
        }
        v
    }

    #[test]
    fn reconstruction_recovers_ratio_and_headroom() {
        let (w, h) = (64usize, 64usize);
        let truth = blob(w, h);
        let mut work = truth.clone();
        clip_in_place(&mut work);

        // Confirm the problem exists before claiming to fix it.
        let before = analyze_clipping(&work, w, h);
        assert!(before.clipped_pixels > 0, "the fixture must clip something");
        assert_eq!(before.per_channel[1], 0, "only red should clip here");
        assert_eq!(before.per_channel[2], 0, "only red should clip here");

        let stats = reconstruct_highlights(&mut work, w, h, 1.0);
        assert_eq!(stats.clipped_pixels, before.clipped_pixels);

        // Red must now exceed 1.0 again where the truth did - the headroom the
        // old [0,1] clamp made impossible.
        let recovered_above_one = work.iter().filter(|v| **v > 1.0).count();
        assert!(
            recovered_above_one > 0,
            "reconstruction must be able to write above 1.0"
        );

        // And it must land on the truth, not merely move in its direction. The
        // clipped channel is where the error used to be, so check it hardest.
        let mut worst = 0.0f32;
        for (i, (got, want)) in work.iter().zip(truth.iter()).enumerate() {
            worst = worst.max((got - want).abs());
            assert!(
                (got - want).abs() < 0.15,
                "index {i}: reconstructed {got} vs true {want}"
            );
        }
        assert!(worst < 0.15, "worst error {worst}");
        // The unclipped channels must be untouched.
        for (i, (got, want)) in work.iter().zip(truth.iter()).enumerate() {
            if i % 3 != 0 {
                assert_eq!(got, want, "channel {} at {i} must not change", i % 3);
            }
        }
    }

    #[test]
    fn a_clipped_channel_is_never_lowered_below_its_reading() {
        // The boundary of the algorithm, pinned so it cannot regress. When a
        // block's unclipped pixels sit at a much *lower* channel ratio than the
        // clipped core - the `synthetic` gradient is exactly that - the blockwise
        // estimate undershoots. A clipped reading is a lower bound on the truth,
        // so the result must never fall below it: undershooting to 0.7 where 1.0
        // was measured would be worse than doing nothing.
        let (w, h) = (32usize, 32usize);
        let truth = synthetic(w, h);
        let mut work = truth.clone();
        clip_in_place(&mut work);
        let measured = work.clone();

        reconstruct_highlights(&mut work, w, h, 1.0);
        for (i, (got, was)) in work.iter().zip(measured.iter()).enumerate() {
            assert!(
                *got >= *was - 1e-6,
                "index {i}: reconstruction lowered a channel from {was} to {got}"
            );
        }
    }

    #[test]
    fn reconstruction_is_a_noop_when_nothing_is_clipped() {
        let v: Vec<f32> = (0..16 * 16 * 3).map(|i| (i % 53) as f32 / 100.0).collect();
        let original = v.clone();
        let mut work = v.clone();
        let s = reconstruct_highlights(&mut work, 16, 16, 1.0);
        assert_eq!(s.clipped_pixels, 0);
        assert_eq!(work, original, "an unclipped image must be untouched");
    }

    #[test]
    fn zero_strength_changes_nothing_and_full_strength_changes_something() {
        // Uses the constant-chromaticity blob, because on the gradient fixture the
        // floor in `reconstruct_highlights` correctly declines to change anything
        // (its blockwise estimate undershoots), which is covered separately by
        // `a_clipped_channel_is_never_lowered_below_its_reading`.
        let (w, h) = (64usize, 64usize);
        let truth = blob(w, h);
        let mut base = truth.clone();
        clip_in_place(&mut base);

        let mut untouched = base.clone();
        reconstruct_highlights(&mut untouched, w, h, 0.0);
        assert_eq!(untouched, base, "strength 0 must be an exact no-op");

        let mut fixed = base.clone();
        reconstruct_highlights(&mut fixed, w, h, 1.0);
        assert_ne!(fixed, base, "strength 1 must change the clipped pixels");
        // Partial strength lands between the two.
        let mut half = base.clone();
        reconstruct_highlights(&mut half, w, h, 0.5);
        for (i, (bp, hp)) in base.iter().zip(half.iter()).enumerate() {
            let fp = fixed[i];
            assert!(
                (hp - bp).abs() <= (fp - bp).abs() + 1e-5,
                "half strength must not overshoot full strength at {i}"
            );
        }
    }

    #[test]
    fn fully_clipped_pixels_are_reported_not_invented() {
        // A small image that is entirely saturated: there is no unclipped pixel
        // anywhere to take a ratio from, so every clipped pixel is
        // unreconstructable and must be counted as such rather than guessed at.
        let mut v = vec![1.0f32; 8 * 8 * 3];
        let s = reconstruct_highlights(&mut v, 8, 8, 1.0);
        assert_eq!(s.clipped_pixels, 64);
        assert_eq!(s.unreconstructable, 64);
        assert!(
            v.iter().all(|x| (*x - 1.0).abs() < 1e-6),
            "a fully saturated image must be left alone"
        );
    }

    #[test]
    fn reconstruction_handles_a_mismatched_or_tiny_buffer_without_panicking() {
        let mut v = vec![1.0f32, 0.5, 0.5];
        let s = reconstruct_highlights(&mut v, 1, 1, 1.0);
        assert_eq!(s.total_pixels, 1);
        // Empty buffer is legal.
        let mut empty: Vec<f32> = Vec::new();
        let s = reconstruct_highlights(&mut empty, 0, 0, 1.0);
        assert_eq!(s.clipped_pixels, 0);
    }

    #[test]
    fn confidence_is_full_when_nothing_is_wrong() {
        let clip = ClipStats {
            total_pixels: 100,
            ..ClipStats::default()
        };
        let c = Confidence::compute(&clip, 0.01, None, 0.05);
        assert!((c.score - 1.0).abs() < 1e-6, "{c:?}");
        assert!(c.reasons.is_empty());
        assert!(!c.warrants_banner());
    }

    #[test]
    fn confidence_degrades_monotonically_with_clipping() {
        let make = |frac: usize| ClipStats {
            clipped_pixels: frac,
            total_pixels: 100,
            ..ClipStats::default()
        };
        let a = Confidence::compute(&make(1), 0.0, None, 0.05).score;
        let b = Confidence::compute(&make(10), 0.0, None, 0.05).score;
        let c = Confidence::compute(&make(40), 0.0, None, 0.05).score;
        assert!(
            a > b && b > c,
            "more clipping must mean less confidence: {a} {b} {c}"
        );
    }

    #[test]
    fn unreconstructable_clipping_costs_more_than_reconstructable() {
        let recoverable = ClipStats {
            clipped_pixels: 20,
            unreconstructable: 0,
            total_pixels: 100,
            ..ClipStats::default()
        };
        let hopeless = ClipStats {
            clipped_pixels: 20,
            unreconstructable: 20,
            total_pixels: 100,
            ..ClipStats::default()
        };
        let a = Confidence::compute(&recoverable, 0.0, None, 0.05).score;
        let b = Confidence::compute(&hopeless, 0.0, None, 0.05).score;
        assert!(
            b < a,
            "unreconstructable clipping must score lower: {a} vs {b}"
        );
    }

    #[test]
    fn confidence_reacts_to_streaks_and_clarity() {
        let clip = ClipStats {
            total_pixels: 100,
            ..ClipStats::default()
        };
        let clean = Confidence::compute(&clip, 0.01, None, 0.05);
        let streaky = Confidence::compute(&clip, 0.15, None, 0.05);
        assert!(
            streaky.score < clean.score,
            "a failing demosaic must reduce confidence"
        );
        assert!(streaky.reasons.iter().any(|r| r.contains("streak")));

        let clear = Confidence::compute(&clip, 0.01, Some(5), 0.05);
        assert!(clear.score < clean.score, "Clarity must reduce confidence");
        assert!(clear.reasons.iter().any(|r| r.contains("Clarity")));
        // Clarity 0 is the neutral value and must be free.
        let zero = Confidence::compute(&clip, 0.01, Some(0), 0.05);
        assert!((zero.score - clean.score).abs() < 1e-6);
    }

    #[test]
    fn confidence_never_leaves_its_range_and_banner_fires() {
        let awful = ClipStats {
            clipped_pixels: 100,
            unreconstructable: 100,
            total_pixels: 100,
            ..ClipStats::default()
        };
        let c = Confidence::compute(&awful, 1.0, Some(-5), 0.05);
        assert!((0.0..=1.0).contains(&c.score), "{c:?}");
        assert!(
            c.warrants_banner(),
            "a hopeless image must raise the banner: {c:?}"
        );
        assert!(!c.reasons.is_empty());
    }

    #[test]
    fn clip_stats_tolerate_an_empty_image() {
        let s = ClipStats::default();
        assert_eq!(s.clipped_fraction(), 0.0);
        assert_eq!(s.unreconstructable_fraction(), 0.0);
    }
}
