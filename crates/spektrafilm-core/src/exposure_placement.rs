//! One-shot scene exposure placement through the currently selected film.
//! The verified camera preview supplies luminance intent, not colour or a
//! fitted curve. The result is an absolute Prep exposure, independent of the
//! previous placement and excluded from camera/print exposure compensation.
//! From yosoyelchris's Negs fork (`prep-raw-scopes`, d2a144d); see docs/prep.md.
use crate::{
    pipeline::{Pipeline, clip_to_display},
    preview,
    stages::{filming, scanning},
};
use serde::Serialize;
use spektrafilm_gpu::{ChainOutput, ChainResult, ComputeBackend, PendingFilmChain};
use spektrafilm_math::{
    image::ImageBuf,
    precision::{from_f64, to_f64},
};

pub const POLICY: &str = "negs-camera-preview-placement-v1";
const EDGE: u32 = 256;
const MAX_EV: f64 = 3.;
const MIN_SAMPLES: usize = 128;
const QUANTILES: [f64; 9] = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9];
const EXTRA_WHITE_AREA: f64 = 0.01;

#[derive(Debug, Clone, Serialize)]
pub struct PlacementAnalysis {
    pub policy: &'static str,
    pub exposure_ev: f64,
    pub requested_exposure_ev: f64,
    pub highlight_limited: bool,
    pub before_error_ev: f64,
    pub after_error_ev: f64,
    pub reference_samples: usize,
    pub midtone_quantiles: usize,
    pub baseline_near_white_fraction: f64,
    pub reference_near_white_fraction: f64,
    pub after_near_white_fraction: f64,
    pub near_white_budget: f64,
    pub white_thresholds: WhiteThresholds,
    pub preview_dimensions: [u32; 2],
}

// Recovered from Sawmill's filmic_auto_exposure pure meter. Keep its robust
// quantile/white-budget policy independent of renderer and decoder selection.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WhiteThresholds {
    pub waveform: f64,
    pub channels: [f64; 3],
}
#[derive(Clone, Debug)]
struct Distribution {
    quantiles: [f64; 9],
    near_white_fraction: f64,
    samples: usize,
}
fn inverse_srgb(x: f64) -> f64 {
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}
fn srgb(x: f64) -> f64 {
    if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    }
}
fn y(rgb: [f64; 3]) -> f64 {
    rgb[0] * 0.2126 + rgb[1] * 0.7152 + rgb[2] * 0.0722
}
fn median(values: &mut [f64]) -> f64 {
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f64::total_cmp).1
}
fn distribution(
    pixels: &[[f32; 4]],
    width: u32,
    height: u32,
    thresholds: WhiteThresholds,
) -> Result<Distribution, String> {
    if width == 0
        || height == 0
        || (width as usize).checked_mul(height as usize) != Some(pixels.len())
    {
        return Err("Invalid Auto exposure analysis dimensions".into());
    }
    // Every pixel's luminance is needed only to rank it, so it is read off a
    // table, and worked out exactly near the quantiles (`exact_quantiles`).
    let decode = decode_table();
    let mut luminances = Vec::with_capacity(pixels.len());
    let mut near_white = 0;
    // Fixed central 80% region reduces camera-vignette/crop differences. Use
    // distributions, not unregistered per-pixel correspondences.
    let (mx, my) = (width / 10, height / 10);
    for row in my..height - my {
        for col in mx..width - mx {
            let p = pixels[(row * width + col) as usize];
            if p.iter().any(|v| !v.is_finite()) || p[3] < 0.95 {
                continue;
            }
            let rgb = [p[0] as f64, p[1] as f64, p[2] as f64];
            // Out of range (a wide output space's), the sign has to be right.
            let luma = if rgb.iter().all(|v| (0. ..=1.).contains(v)) {
                y(rgb.map(|v| decoded(decode, v)))
            } else {
                y(rgb.map(inverse_srgb))
            };
            if !luma.is_finite() || luma < 0. {
                continue;
            }
            luminances.push(((luma * STEPS).min(STEPS) as u32, [p[0], p[1], p[2]]));
            if y(rgb) >= thresholds.waveform || (0..3).any(|c| rgb[c] >= thresholds.channels[c]) {
                near_white += 1;
            }
        }
    }
    if luminances.len() < MIN_SAMPLES {
        return Err("Insufficient opaque finite pixels for Auto exposure".into());
    }
    Ok(Distribution {
        quantiles: exact_quantiles(&luminances),
        near_white_fraction: near_white as f64 / luminances.len() as f64,
        samples: luminances.len(),
    })
}
/// Luminances are ranked in steps this fine first.
const STEPS: f64 = 16384.;
/// [`inverse_srgb`] at 4097 even steps from 0 to 1, and one past it.
fn decode_table() -> &'static [f64] {
    static TABLE: std::sync::OnceLock<Vec<f64>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| (0..=4097).map(|i| inverse_srgb(i as f64 / 4096.)).collect())
}
/// [`inverse_srgb`] of `x`, from 0 to 1, within 1e-6 and without its `powf`.
fn decoded(table: &[f64], x: f64) -> f64 {
    let at = x * 4096.;
    let i = at as usize;
    table[i] + (table[i + 1] - table[i]) * (at - i as f64)
}
/// The [`QUANTILES`] of the exact luminances of `pixels`, given with the step
/// each is on. [`decoded`] is off by far less than a step, so the exact
/// quantile is on the step the steps' own quantile gives or one beside it.
fn exact_quantiles(pixels: &[(u32, [f32; 3])]) -> [f64; 9] {
    let mut on_step = vec![0usize; STEPS as usize + 1];
    for (step, _) in pixels {
        on_step[*step as usize] += 1;
    }
    let (mut step, mut up_to) = (0, on_step[0]);
    let mut near: Option<(usize, Vec<f64>)> = None;
    QUANTILES.map(|q| {
        let index = ((pixels.len() - 1) as f64 * q).round() as usize;
        while up_to <= index {
            step += 1;
            up_to += on_step[step];
        }
        // The luminances around this step, sorted; the last quantile's if it
        // was on the same one.
        if near.as_ref().is_none_or(|(at, _)| *at != step) {
            let around = step.saturating_sub(1) as u32..=step as u32 + 1;
            let mut exact: Vec<f64> = pixels
                .iter()
                .filter(|(step, _)| around.contains(step))
                .map(|(_, p)| y(p.map(|v| inverse_srgb(v as f64))))
                .collect();
            exact.sort_unstable_by(f64::total_cmp);
            near = Some((step, exact));
        }
        let before = up_to - on_step[step] - if step > 0 { on_step[step - 1] } else { 0 };
        near.as_ref().unwrap().1[index - before]
    })
}
fn calibration_thresholds(white: [f64; 3]) -> Result<WhiteThresholds, String> {
    if white.iter().any(|v| !v.is_finite() || *v <= 0.) {
        return Err("Selected film has no usable print-white calibration".into());
    }
    // Relative to the selected paper/finishing white, so a sub-1 paper white
    // cannot evade protection simply because it never digitally clips.
    Ok(WhiteThresholds {
        waveform: (0.97 * y(white)).min(0.97),
        channels: white.map(|v| (0.985 * v).min(0.985)),
    })
}
/// A pending trial render; boxed so the solve's steps can await it.
pub type Rendering<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, String>> + 'a>>;

/// How [`place_exposure_with`] renders its trials: `pipeline` on `image`,
/// as [`Pipeline::process`] does. A browser awaits the GPU's readback.
pub trait Renderer {
    fn render<'a>(&'a mut self, pipeline: &'a Pipeline, image: ImageBuf) -> Rendering<'a, ImageBuf>;

    /// Submits the render `render` would make, without waiting for it, so
    /// several are on the GPU at once. None where that isn't possible;
    /// `render` then makes it when its turn comes.
    fn start(&mut self, _pipeline: &Pipeline, _image: &ImageBuf) -> Option<Box<dyn PendingFilmChain>> {
        None
    }

    /// What [`Self::start`] submitted; None if it failed.
    fn finish(&mut self, _pipeline: &Pipeline, _started: Box<dyn PendingFilmChain>) -> Option<ImageBuf> {
        None
    }
}

/// Renders on `backend` at once, as [`place_exposure`] does.
struct Now<'b>(&'b dyn ComputeBackend);
impl Renderer for Now<'_> {
    fn render<'a>(&'a mut self, pipeline: &'a Pipeline, image: ImageBuf) -> Rendering<'a, ImageBuf> {
        Box::pin(std::future::ready(Ok(pipeline.process(image, self.0))))
    }

    fn start(&mut self, pipeline: &Pipeline, image: &ImageBuf) -> Option<Box<dyn PendingFilmChain>> {
        // Not on phones, whose drivers and memory it wasn't tried with.
        if cfg!(target_os = "android") || !self.0.is_gpu() || !self.0.is_healthy() {
            return None;
        }
        pipeline.submit_resident(image, None, self.0, ChainOutput::Scan, Box::new(|| {}))
    }

    fn finish(&mut self, pipeline: &Pipeline, started: Box<dyn PendingFilmChain>) -> Option<ImageBuf> {
        match pipeline.try_finish_submitted(started, self.0) {
            Ok(ChainResult::Scan(image)) => Some(image),
            _ => None,
        }
    }
}

/// The value of `future`, which must be ready on its first poll: a solve
/// whose renders all are.
fn now<T>(future: impl std::future::Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(value) => value,
        std::task::Poll::Pending => unreachable!("a synchronous placement render was pending"),
    }
}

/// The solve's trials: the distribution of the output at an exposure.
trait Trials {
    fn render(&mut self, ev: f64) -> Rendering<'_, Distribution>;

    /// `render` will probably be asked for these next, in this order. Only a
    /// hint: it changes when they are rendered, never what they give.
    fn expect(&mut self, _evs: &[f64]) {}

    /// Whether `render` has this one, or it was expected.
    fn expects(&self, _ev: f64) -> bool {
        true
    }
}
impl<F: FnMut(f64) -> Result<Distribution, String>> Trials for F {
    fn render(&mut self, ev: f64) -> Rendering<'_, Distribution> {
        Box::pin(std::future::ready(self(ev)))
    }
}

/// The exposures a bisection of `steps` between `lo` and `hi` will try, if
/// the function measured at `points` (exposure, value) crosses 0 where they
/// say, and where it ends. Below 0 the bisection goes up.
fn bisection(points: &[(f64, f64)], mut lo: f64, mut hi: f64, steps: usize) -> (Vec<f64>, f64) {
    let middle = (lo + hi) * 0.5;
    // The two points around the crossing, and two more for the curve's bend.
    let mut near: Vec<_> = points.to_vec();
    near.sort_by(|a, b| (a.0 - middle).abs().total_cmp(&(b.0 - middle).abs()));
    near.truncate(4);
    // The exposure as a function of the value (Lagrange), at 0.
    let through = |points: &[(f64, f64)]| -> f64 {
        (0..points.len())
            .map(|i| {
                (0..points.len())
                    .filter(|&j| j != i)
                    .fold(points[i].0, |x, j| x * points[j].1 / (points[j].1 - points[i].1))
            })
            .sum()
    };
    let crossing = [&near[..], &near[..near.len().min(2)]]
        .map(through)
        .into_iter()
        .find(|x| (lo..=hi).contains(x))
        .unwrap_or(middle);
    let mut path = Vec::with_capacity(steps);
    for _ in 0..steps {
        let mid = (lo + hi) * 0.5;
        path.push(mid);
        if mid < crossing { lo = mid } else { hi = mid }
    }
    (path, (lo + hi) * 0.5)
}

#[derive(Debug)]
struct Solution {
    ev: f64,
    requested: f64,
    limited: bool,
    before: f64,
    after: f64,
    before_white: f64,
    after_white: f64,
    budget: f64,
    used_quantiles: usize,
}
#[cfg(test)]
fn solve(
    target: &Distribution,
    mut render: impl FnMut(f64) -> Result<Distribution, String>,
) -> Result<Solution, String> {
    now(solve_with(target, &mut render))
}
async fn solve_with(target: &Distribution, trials: &mut dyn Trials) -> Result<Solution, String> {
    // Target-defined eligibility never changes as exposure is tested. Camera
    // night scenes are not driven to a universal middle-grey histogram.
    let selected: Vec<_> = target
        .quantiles
        .iter()
        .enumerate()
        .filter(|(_, v)| **v >= inverse_srgb(0.15) && **v <= inverse_srgb(0.85))
        .map(|(i, _)| i)
        .collect();
    // The app matches "midtone quantiles" and "±3 EV" below to word its note
    // (CameraBrightnessReference.failure); keep those phrases.
    if selected.len() < 3 {
        return Err(
            "Camera preview has too few usable midtone quantiles; exposure unchanged".into(),
        );
    }
    let residual = |d: &Distribution| -> f64 {
        let mut v: Vec<_> = selected
            .iter()
            .map(|i| (d.quantiles[*i].max(1e-9) / target.quantiles[*i]).log2())
            .collect();
        median(&mut v)
    };
    let sweep: [f64; 13] = std::array::from_fn(|i| -MAX_EV + i as f64 * 0.5);
    let mut first = sweep;
    first[..=6].rotate_right(1); // the baseline, at 0
    trials.expect(&first);
    let baseline = trials.render(0.).await?;
    let before = residual(&baseline);
    let budget =
        (baseline.near_white_fraction.max(target.near_white_fraction) + EXTRA_WHITE_AREA).min(1.);
    let mut points = Vec::new();
    // How far over the budget each trial's near-white area is.
    let mut whites = Vec::new();
    for ev in sweep {
        let d = trials.render(ev).await?;
        points.push((ev, residual(&d)));
        whites.push((ev, d.near_white_fraction - budget));
    }
    // A robust residual must actually be bracketed and monotone here. Never
    // blindly bisect pathological/extreme material settings.
    if points.windows(2).any(|p| p[1].1 + 0.025 < p[0].1) {
        return Err("Selected film response is not reliably monotone for Auto exposure".into());
    }
    if points[0].1 > 0. || points[12].1 < 0. {
        return Err("Camera brightness requires exposure outside the supported ±3 EV range".into());
    }
    let (mut lo, mut hi) = (-MAX_EV, MAX_EV);
    for pair in points.windows(2) {
        if pair[0].1 <= 0. && pair[1].1 >= 0. {
            lo = pair[0].0;
            hi = pair[1].0;
            break;
        }
    }
    let nearest = |ev: f64| (ev * 100.).round() / 100.;
    for step in 0..8 {
        let mid = (lo + hi) * 0.5;
        if !trials.expects(mid) {
            let (mut path, end) = bisection(&points, lo, hi, 8 - step);
            path.push(nearest(end));
            trials.expect(&path);
        }
        let d = trials.render(mid).await?;
        let error = residual(&d);
        points.push((mid, error));
        whites.push((mid, d.near_white_fraction - budget));
        if error < 0. {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let requested = nearest((lo + hi) * 0.5);
    let mut ev = requested;
    let mut after = trials.render(ev).await?;
    let limited = ev > 0. && after.near_white_fraction > budget;
    if limited {
        let below = |ev: f64| (ev * 100.).floor() / 100.;
        let (mut lo, mut hi) = (0., ev);
        for step in 0..10 {
            let mid = (lo + hi) * 0.5;
            if !trials.expects(mid) {
                let (mut path, end) = bisection(&whites, lo, hi, 10 - step);
                path.push(below(end));
                trials.expect(&path);
            }
            let white = trials.render(mid).await?.near_white_fraction;
            whites.push((mid, white - budget));
            if white <= budget {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        ev = below(lo);
        after = trials.render(ev).await?;
    }
    Ok(Solution {
        ev,
        requested,
        limited,
        before,
        after: residual(&after),
        before_white: baseline.near_white_fraction,
        after_white: after.near_white_fraction,
        budget,
        used_quantiles: selected.len(),
    })
}

fn valid_dimensions(image: &ImageBuf) -> bool {
    image.width > 0
        && image.height > 0
        && (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|n| n.checked_mul(3))
            == Some(image.data.len())
}
fn proxy(image: &ImageBuf) -> ImageBuf {
    proxy_with_matrix(image, None)
}
fn proxy_with_matrix(image: &ImageBuf, matrix: Option<[[f64; 3]; 3]>) -> ImageBuf {
    let scale = (EDGE as f64 / image.width.max(image.height) as f64).min(1.0);
    let size = (
        (image.width as f64 * scale).round().max(1.) as u32,
        (image.height as f64 * scale).round().max(1.) as u32,
    );
    preview::downsample_area_with_matrix(image, size, matrix)
}
fn rgba(image: &ImageBuf) -> Vec<[f32; 4]> {
    image
        .pixels()
        .map(|p| {
            [
                to_f64(p[0]) as f32,
                to_f64(p[1]) as f32,
                to_f64(p[2]) as f32,
                1.,
            ]
        })
        .collect()
}
fn display_srgb(mut image: ImageBuf, pipeline: &Pipeline) -> ImageBuf {
    let encoded = pipeline.params.io.output_cctf_encoding;
    clip_to_display(&mut image, encoded);
    scanning::convert_output(
        &mut image,
        &pipeline.params.io.output_color_space,
        "sRGB",
        encoded,
    );
    if !encoded {
        for v in &mut image.data {
            *v = from_f64(srgb(to_f64(*v)));
        }
    }
    image
}
fn deterministic(pipeline: &mut Pipeline) {
    crate::image_size::clear(&mut pipeline.params);
    pipeline.params.film_render.grain.active = false;
    pipeline.params.film_render.halation.active = false;
    pipeline.params.camera.diffusion_filter.active = false;
    pipeline.params.enlarger.diffusion_filter.active = false;
    pipeline.params.camera.lens_blur_um = 0.;
    pipeline.params.enlarger.lens_blur = 0.;
    pipeline.params.scanner.lens_blur = 0.;
    pipeline.params.scanner.unsharp_mask = [0., 0.];
    pipeline.params.scanner.chroma_noise_reduction = 0.;
    // Keep the film's mean viewing glare, remove its random spatial field.
    pipeline.params.film_render.glare.roughness = 0.;
    pipeline.params.print_render.glare.roughness = 0.;
    pipeline.params.film_render.glare.blur = 0.;
    pipeline.params.print_render.glare.blur = 0.;
}

/// Solve one absolute `prep.exposure_ev` against an oriented, full-frame camera
/// reference in **linear sRGB**. `source` follows the pipeline's input colour
/// space/transfer settings. The caller must verify that the reference belongs
/// to this RAW and has trustworthy colour metadata; never pass a RAW decode as
/// its own camera-reference substitute.
///
/// Source metering is frozen before any trial. The current calibrated film,
/// print, Prep controls and Post intent are retained, with grain/scattering and
/// spatial sharpening disabled on a <=256px proxy. No pipeline is rebuilt per
/// trial, and neither source nor caller's pipeline/previous placement changes.
/// Returned EV replaces the saved placement, never adds to it. Unreliable,
/// nonmonotonic or unbracketed references return an error without a guessed gain.
pub fn place_exposure(
    pipeline: &Pipeline,
    source: &ImageBuf,
    reference: &ImageBuf,
    backend: &dyn ComputeBackend,
) -> Result<PlacementAnalysis, String> {
    now(place_exposure_with(pipeline, source, reference, &mut Now(backend)))
}

/// [`place_exposure`] with its trials rendered by `renderer`, which may
/// await them: a browser's GPU reads back between tasks.
pub async fn place_exposure_with(
    pipeline: &Pipeline,
    source: &ImageBuf,
    reference: &ImageBuf,
    renderer: &mut dyn Renderer,
) -> Result<PlacementAnalysis, String> {
    pipeline.params.prep.validate()?;
    if !valid_dimensions(source) || !valid_dimensions(reference) {
        return Err("Invalid exposure placement image dimensions".into());
    }
    let aspect = |i: &ImageBuf| i.width as f64 / i.height as f64;
    if (aspect(source) / aspect(reference) - 1.).abs() > 0.03 {
        return Err("Camera preview aspect ratio does not match the full source".into());
    }
    let fixed_ev = pipeline.frame_autoexposure_ev(source);
    if !fixed_ev.is_finite() {
        return Err("Source auto exposure is not finite".into());
    }
    let mut meter = pipeline.clone().with_autoexposure_ev(fixed_ev).with_input_wb_matrix(None);
    deterministic(&mut meter);
    meter.params.prep.exposure_ev = 0.;
    meter.params.io.input_cctf_decoding = false;
    // An overexposed uniform patch measures this film/paper/finishing white,
    // including sub-digital whites that a fixed clipping threshold would miss.
    // The GPU renders it while the proxies are made.
    let white_source = ImageBuf::from_data(16, 16, vec![from_f64(65536.); 16 * 16 * 3]);
    let white = renderer.start(&meter, &white_source);
    // Average in linear light, while retaining the original frame's AE value.
    let decoded = if pipeline.params.io.input_cctf_decoding {
        let mut image = match pipeline.input_wb_matrix() {
            Some(m) => spektrafilm_io::applied_wb_image(source, &m),
            None => source.clone(),
        };
        filming::decode_input_cctf(&mut image, &pipeline.params);
        Some(image)
    } else {
        None
    };
    let source = match &decoded {
        Some(img) => proxy(img),
        None => proxy_with_matrix(source, pipeline.input_wb_matrix()),
    };
    if source.data.iter().any(|v| !v.is_finite()) {
        return Err("Source has non-finite pixels for exposure placement".into());
    }
    let mut reference = proxy(reference);
    for v in &mut reference.data {
        *v = from_f64(srgb(to_f64(*v)));
    }

    let white = match white.and_then(|started| renderer.finish(&meter, started)) {
        Some(white) => white,
        None => renderer.render(&meter, white_source).await?,
    };
    let white = display_srgb(white, &meter);
    let white = std::array::from_fn(|c| white.pixels().map(|p| to_f64(p[c])).fold(0., f64::max));
    let thresholds = calibration_thresholds(white)?;
    let target = distribution(
        &rgba(&reference),
        reference.width,
        reference.height,
        thresholds,
    )?;
    let mut trials = Placement { meter, source, thresholds, cache: Default::default(), started: Default::default(), expected: Default::default(), renderer };
    let solution = solve_with(&target, &mut trials).await?;
    let source = trials.source;
    Ok(PlacementAnalysis {
        policy: POLICY,
        exposure_ev: solution.ev,
        requested_exposure_ev: solution.requested,
        highlight_limited: solution.limited,
        before_error_ev: solution.before,
        after_error_ev: solution.after,
        reference_samples: target.samples,
        midtone_quantiles: solution.used_quantiles,
        baseline_near_white_fraction: solution.before_white,
        reference_near_white_fraction: target.near_white_fraction,
        after_near_white_fraction: solution.after_white,
        near_white_budget: solution.budget,
        white_thresholds: thresholds,
        preview_dimensions: [source.width, source.height],
    })
}
/// Trials on the GPU at once: one more than it works on, so it doesn't wait
/// for the CPU. More gain little and keep another process' render (the open
/// photograph's) waiting longer.
const AHEAD: usize = 2;
/// The solve's trials through the selected film: the proxy at each
/// exposure, displayed and measured, each exposure once.
struct Placement<'r> {
    meter: Pipeline,
    source: ImageBuf,
    thresholds: WhiteThresholds,
    cache: std::collections::HashMap<u64, Distribution>,
    /// Expected trials, on the GPU already.
    started: std::collections::HashMap<u64, Box<dyn PendingFilmChain>>,
    /// Expected trials that aren't, in the order they'll be asked for.
    expected: std::collections::VecDeque<f64>,
    renderer: &'r mut dyn Renderer,
}
impl Placement<'_> {
    /// Prep's stored value is f32; use that same value in every trial/cache.
    fn key(ev: f64) -> (f32, u64) {
        let ev = ev as f32;
        (ev, (ev as f64).to_bits())
    }

    /// Keeps the GPU busy with expected trials.
    fn start_expected(&mut self) {
        while self.started.len() < AHEAD
            && let Some(ev) = self.expected.pop_front()
        {
            let (ev, key) = Self::key(ev);
            if self.cache.contains_key(&key) || self.started.contains_key(&key) {
                continue;
            }
            self.meter.params.prep.exposure_ev = ev;
            let Some(started) = self.renderer.start(&self.meter, &self.source) else {
                self.expected.clear();
                return;
            };
            self.started.insert(key, started);
        }
    }
}
impl Trials for Placement<'_> {
    fn expect(&mut self, evs: &[f64]) {
        // What was expected wrongly before isn't waited for.
        self.started.retain(|key, _| evs.iter().any(|ev| Self::key(*ev).1 == *key));
        self.expected = evs.iter().copied().collect();
        self.start_expected();
    }

    fn expects(&self, ev: f64) -> bool {
        let (_, key) = Self::key(ev);
        self.cache.contains_key(&key) || self.started.contains_key(&key) || self.expected.iter().any(|ev| Self::key(*ev).1 == key)
    }

    fn render(&mut self, ev: f64) -> Rendering<'_, Distribution> {
        Box::pin(async move {
            let (ev, key) = Self::key(ev);
            if let Some(d) = self.cache.get(&key) {
                return Ok(d.clone());
            }
            let started = self.started.remove(&key);
            self.start_expected();
            self.meter.params.prep.exposure_ev = ev;
            let output = match started.and_then(|started| self.renderer.finish(&self.meter, started)) {
                Some(output) => output,
                None => self.renderer.render(&self.meter, self.source.clone()).await?,
            };
            let output = display_srgb(output, &self.meter);
            let d = distribution(&rgba(&output), output.width, output.height, self.thresholds)?;
            self.cache.insert(key, d.clone());
            Ok(d)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn threshold() -> WhiteThresholds {
        calibration_thresholds([1.; 3]).unwrap()
    }
    /// The quantiles are those of the sorted exact luminances, bit for bit.
    #[test]
    fn quantiles_from_the_table_are_exact() {
        for i in 0..100_000 {
            let x = i as f64 / 99_999.;
            assert!((decoded(decode_table(), x) - inverse_srgb(x)).abs() < 1e-6, "{x}");
        }
        let mut state = 1u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as f32 / (1 << 24) as f32
        };
        // Spread out, nearly flat (many pixels at a quantile), and out of range.
        let mut frames: Vec<Vec<[f32; 4]>> = [(1., 0.), (0.1, 0.), (1e-6, 0.4), (0., 0.4), (1.3, -0.05), (0.001, 0.04)]
            .map(|(scale, offset)| {
                (0..100 * 70).map(|_| [next() * scale + offset, next() * scale + offset, next() * scale + offset, 1.]).collect()
            })
            .into();
        // Many colours as bright as each other, on the edge of a step, where
        // the table puts some on the wrong side.
        frames.extend([1000., 4096., 9001.].map(|step| {
            let mut colour = || {
                let (r, b) = (next() * 0.3, next() * 0.3);
                let rest = y([inverse_srgb(r as f64), 0., inverse_srgb(b as f64)]);
                [r, srgb((step / STEPS - rest) / 0.7152) as f32, b, 1.]
            };
            (0..100 * 70).map(|_| colour()).collect()
        }));
        for frame in frames {
            let mut exact: Vec<f64> = (7..63)
                .flat_map(|row| (10..90).map(move |col| row * 100 + col))
                .map(|i: usize| y([0, 1, 2].map(|c| inverse_srgb(frame[i][c] as f64))))
                .filter(|luma| *luma >= 0.)
                .collect();
            exact.sort_unstable_by(f64::total_cmp);
            let found = distribution(&frame, 100, 70, threshold()).unwrap();
            assert_eq!(found.samples, exact.len());
            for (q, found) in QUANTILES.iter().zip(found.quantiles) {
                assert_eq!(found.to_bits(), exact[((exact.len() - 1) as f64 * q).round() as usize].to_bits());
            }
        }
    }
    /// What `solve_with` asks for, and the exposures it was told to expect.
    struct Recorded<F> {
        response: F,
        expected: Vec<Vec<f64>>,
        asked: Vec<f64>,
    }
    impl<F: Fn(f64) -> Distribution> Trials for Recorded<F> {
        fn render(&mut self, ev: f64) -> Rendering<'_, Distribution> {
            self.asked.push(ev);
            let d = (self.response)(ev);
            Box::pin(std::future::ready(Ok(d)))
        }
        fn expect(&mut self, evs: &[f64]) {
            self.expected.push(evs.to_vec());
        }
        fn expects(&self, ev: f64) -> bool {
            self.asked.contains(&ev) || self.expected.iter().flatten().any(|e| *e == ev)
        }
    }
    /// Expecting trials changes neither the solution nor what is tried, and
    /// guesses nearly all of it.
    #[test]
    fn expected_trials_are_the_ones_asked_for() {
        for at in [-2.3, -0.27, 0.004, 0.81, 2.6] {
            for budget_at in [9., 0.3] {
                let response = |ev: f64| Distribution {
                    quantiles: [0.2 * ((ev - at) * 1.3 + 0.1 * (ev - at) * ev).exp2(); 9],
                    near_white_fraction: ((ev - budget_at).max(0.) * 0.3).powi(2),
                    samples: 1024,
                };
                let target = Distribution { quantiles: [0.2; 9], near_white_fraction: 0., samples: 1024 };
                let mut asked = Vec::new();
                let plain = solve(&target, |ev| {
                    asked.push(ev);
                    Ok(response(ev))
                })
                .unwrap();
                let mut trials = Recorded { response, expected: Vec::new(), asked: Vec::new() };
                let solution = now(solve_with(&target, &mut trials)).unwrap();
                assert_eq!(format!("{plain:?}"), format!("{solution:?}"));
                assert_eq!(asked, trials.asked);
                let wasted = trials.expected.iter().flatten().filter(|e| !asked.contains(e)).count();
                let rounds = if solution.limited { 8 } else { 4 };
                assert!(trials.expected.len() <= rounds && wasted <= 12, "{at} {budget_at}: {:?}", trials.expected);
            }
        }
    }
    fn simple_frame(ev: f64) -> Vec<[f32; 4]> {
        (0..1024)
            .map(|i| {
                let x = (0.018 + 0.30 * (i % 32) as f64 / 31.) * ev.exp2();
                let v = srgb(x.min(1.)) as f32;
                [v, v, v, 1.]
            })
            .collect()
    }
    #[test]
    fn scalar_fit_recovers_camera_brightness_deterministically_and_without_mutation() {
        let source = simple_frame(0.);
        let original = source.clone();
        for expected in [-1.2, 0., 0.73, 1.1] {
            let target = distribution(&simple_frame(expected), 32, 32, threshold()).unwrap();
            let run = || {
                solve(&target, |ev| {
                    distribution(&simple_frame(ev), 32, 32, threshold())
                })
                .unwrap()
            };
            let a = run();
            let b = run();
            assert!((a.ev - expected).abs() <= 0.01, "{expected}: {a:?}");
            assert_eq!(a.ev, b.ev);
            assert!(!a.limited);
            assert!(a.after.abs() < 0.02);
        }
        assert_eq!(source, original);
    }
    #[test]
    fn selected_paper_white_guard_operates_below_digital_clipping() {
        let t = calibration_thresholds([0.90, 0.94, 0.86]).unwrap();
        let dim = vec![[0.75, 0.75, 0.75, 1.]; 1024];
        let white = vec![[0.89, 0.93, 0.85, 1.]; 1024];
        assert_eq!(
            distribution(&dim, 32, 32, t).unwrap().near_white_fraction,
            0.
        );
        assert_eq!(
            distribution(&white, 32, 32, t).unwrap().near_white_fraction,
            1.
        );
        assert!(white.iter().all(|p| p[..3].iter().all(|v| *v < 0.97)));
    }
    #[test]
    fn highlight_backoff_preserves_reference_budget_and_reports_residual() {
        let target = Distribution {
            quantiles: [0.2; 9],
            near_white_fraction: 0.,
            samples: 1024,
        };
        let a = solve(&target, |ev| {
            Ok(Distribution {
                quantiles: [0.1 * ev.exp2(); 9],
                near_white_fraction: (ev - 0.4).max(0.) * 0.2,
                samples: 1024,
            })
        })
        .unwrap();
        assert!((a.requested - 1.).abs() < 0.01);
        assert!(a.limited);
        assert!((a.ev - 0.45).abs() < 0.011);
        assert!(a.after_white <= a.budget);
        assert!(a.after < -0.5);
    }
    #[test]
    fn missing_midtones_unbracketed_and_nonmonotonic_responses_are_unavailable() {
        let dark = Distribution {
            quantiles: [0.0001; 9],
            near_white_fraction: 0.,
            samples: 1024,
        };
        assert!(solve(&dark, |_| Ok(dark.clone())).is_err());
        let target = Distribution {
            quantiles: [0.2; 9],
            ..dark
        };
        assert!(
            solve(&target, |_| Ok(Distribution {
                quantiles: [0.001; 9],
                ..target.clone()
            }))
            .is_err()
        );
        assert!(
            solve(&target, |ev| Ok(Distribution {
                quantiles: [0.2 * (-ev).exp2(); 9],
                ..target.clone()
            }))
            .is_err()
        );
        assert!(distribution(&[[f32::NAN; 4]; 1024], 32, 32, threshold()).is_err());
    }
    #[test]
    fn small_geometry_shifts_and_highlight_outliers_do_not_change_midtone_anchor() {
        let mut frame = simple_frame(0.7);
        let a = distribution(&frame, 32, 32, threshold()).unwrap();
        // A cyclic shift of rows preserves central distributions for this ramp.
        frame.rotate_left(32);
        let b = distribution(&frame, 32, 32, threshold()).unwrap();
        assert_eq!(a.quantiles, b.quantiles);
        let target = distribution(&frame, 32, 32, threshold()).unwrap();
        let result = solve(&target, |ev| {
            distribution(&simple_frame(ev), 32, 32, threshold())
        })
        .unwrap();
        assert!((result.ev - 0.7).abs() < 0.01);
    }
    #[test]
    fn calibrated_film_recovers_absolute_placement_with_print_compensation_and_post() {
        use crate::{params::RuntimeParams, profile};
        use spektrafilm_gpu::cpu_backend::CpuBackend;
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let mut params = RuntimeParams::default();
        params.io.input_color_space = "sRGB".into();
        params.io.input_cctf_decoding = false;
        params.io.output_color_space = "Display P3".into();
        params.io.output_cctf_encoding = false;
        params.post.brightness = 12.;
        let pipeline = Pipeline::new_with_spectral(
            profile::load_profile_by_name(&dir, "kodak_portra_400").unwrap(),
            profile::load_profile_by_name(&dir, "kodak_portra_endura").unwrap(),
            params,
            &dir,
        )
        .unwrap();
        assert!(pipeline.params.enlarger.normalize_print_exposure);
        assert!(pipeline.params.enlarger.print_exposure_compensation);
        let source = ImageBuf::from_data(
            32,
            24,
            (0..32 * 24)
                .flat_map(|i| {
                    let x = 0.015 + 0.35 * (i % 32) as f64 / 31.;
                    [x * 1.1, x, x * 0.8].map(from_f64)
                })
                .collect(),
        );
        let source_bits: Vec<_> = source.data.iter().map(|v| v.to_bits()).collect();
        let mut target_pipeline = pipeline
            .clone()
            .with_autoexposure_ev(pipeline.frame_autoexposure_ev(&source));
        deterministic(&mut target_pipeline);
        target_pipeline.params.prep.exposure_ev = 0.75;
        let mut reference = display_srgb(
            target_pipeline.process(source.clone(), &CpuBackend),
            &target_pipeline,
        );
        for v in &mut reference.data {
            *v = from_f64(inverse_srgb(to_f64(*v)));
        }
        let a = place_exposure(&pipeline, &source, &reference, &CpuBackend).unwrap();
        assert!((a.exposure_ev - 0.75).abs() <= 0.011, "{a:?}");
        assert!(!a.highlight_limited, "{a:?}");
        assert!(
            a.before_error_ev < -0.1 && a.after_error_ev.abs() < 0.02,
            "{a:?}"
        );
        // Starting from a previously placed photo must replace, never compound
        // the result; updating Prep must not alter grey-card print calibration.
        let mut changed_params = pipeline.params.clone();
        changed_params.prep.exposure_ev = 1.7;
        let changed = pipeline.clone().with_params(changed_params);
        assert_eq!(
            pipeline.print_exposure_factor(),
            changed.print_exposure_factor()
        );
        let b = place_exposure(&changed, &source, &reference, &CpuBackend).unwrap();
        assert_eq!(a.exposure_ev, b.exposure_ev);
        assert_eq!(a.before_error_ev, b.before_error_ev);
        assert_eq!(changed.params.prep.exposure_ev, 1.7);
        assert_eq!(
            source_bits,
            source.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>()
        );
    }
}
