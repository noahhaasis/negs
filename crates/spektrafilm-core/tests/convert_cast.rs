//! Integration tests for real-negative 3-band neutral-axis cast removal
//! (`negative::measure_cast` + `convert::apply_cast_channel`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use spektrafilm_core::convert::{apply_cast_channel, FilmConverter};
use spektrafilm_core::negative::{self, NeutralAxis, PictureBounds};
use spektrafilm_core::params::{
    ConvertCastChannel, ConvertCastFit, LabScannerModel, RuntimeParams, ROUTE_CONVERT_PRINT,
};
use spektrafilm_core::pipeline::Pipeline;
use spektrafilm_core::profile::{load_profile_by_name, Profile};
use spektrafilm_gpu::cpu_backend::CpuBackend;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f64, to_f64};

fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")
}

fn load(name: &str) -> Profile {
    load_profile_by_name(&data_dir(), name).unwrap()
}

fn convert_params() -> RuntimeParams {
    let mut p = RuntimeParams::default();
    p.workflow.route = ROUTE_CONVERT_PRINT.into();
    p.io.input_cctf_decoding = false;
    p.io.output_cctf_encoding = false;
    p.io.output_gamut_compress.algorithm = "none".into();
    p.film_render.grain.active = false;
    p.film_render.glare.active = false;
    p.print_render.glare.active = false;
    p.scanner.unsharp_mask = [0.0, 0.0];
    p
}

/// Build a synthetic negative scan (`w x h`, linear RGB) containing:
/// - Optional clear-film rebate along left 6% (`rebate = true`)
/// - Neutral tonal steps from `-2.5` to `+2.5` stops on the top 55% of rows
/// - Saturated colour patches (foliage green, sky blue, brick red, warm yellow)
///   on the bottom 45% of rows so subject-failure rejection is exercised
/// - Optional per-channel density distortion `distort(cmy) -> cmy'` simulating
///   real-world crossover (LED mismatch / expired film / profile error).
fn build_synthetic_negative(
    film: &Profile,
    paper: &Profile,
    w: u32,
    h: u32,
    rebate: bool,
    exposure_shift_stops: f64,
    distort: impl Fn([f64; 3]) -> [f64; 3],
) -> ImageBuf {
    let params = convert_params();
    let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), params.clone(), &data_dir()).unwrap();
    let axis = NeutralAxis::new(&pipe);
    let converter = FilmConverter::new(film, &params).unwrap();
    let range = converter.density_range();

    let mut data = Vec::with_capacity((w * h * 3) as usize);
    let rebate_cols = if rebate { (w as f64 * 0.07).round() as u32 } else { 0 };
    for y in 0..h {
        let fy = y as f64 / (h - 1).max(1) as f64;
        for x in 0..w {
            let rgb = if x < rebate_cols {
                converter.forward([0.0; 3]).map(|v| v * 0.72)
            } else {
                let fx = (x - rebate_cols) as f64 / (w - rebate_cols - 1).max(1) as f64;
                let stop = -2.4 + 4.8 * fx + exposure_shift_stops;
                let base_cmy = if fy < 0.55 {
                    // Neutral tonal ramp across shadows, mids, highlights.
                    axis.density([stop; 3])
                } else {
                    // Colourful scene areas (greens, blues, reds, yellows).
                    let offsets = match ((fx * 4.0) as usize).min(3) {
                        0 => [-0.8, 0.6, -0.7],  // foliage
                        1 => [-0.9, -0.1, 0.9],  // sky blue
                        2 => [0.9, -0.6, -0.8],  // red brick
                        _ => [0.6, 0.4, -1.0],   // yellow
                    };
                    axis.density([stop + offsets[0], stop + offsets[1], stop + offsets[2]])
                };
                let d = distort(base_cmy);
                let clamped = [0, 1, 2].map(|c| d[c].clamp(0.0, range[c] - 0.05));
                converter.forward(clamped).map(|v| v * 0.72)
            };
            for c in rgb {
                data.push(from_f64(c));
            }
        }
    }
    ImageBuf::from_data(w, h, data)
}

/// Measure mean RMS RGB channel neutrality error across the shadow (`fx ~ 0.18`),
/// midtone (`fx ~ 0.50`), and highlight (`fx ~ 0.82`) neutral ramp regions.
fn neutral_zone_error(rendered: &ImageBuf, rebate: bool) -> (f64, f64, f64) {
    let w = rendered.width as usize;
    let h = rendered.height as usize;
    let x0 = if rebate { (w as f64 * 0.07).round() as usize + 2 } else { 2 };
    let pw = w - x0 - 2;
    let sample = |fx_lo: f64, fx_hi: f64| {
        let mut acc = [0.0f64; 3];
        let mut n = 0usize;
        for y in 4..((h as f64 * 0.50) as usize) {
            for x in (x0 + (pw as f64 * fx_lo) as usize)..(x0 + (pw as f64 * fx_hi) as usize) {
                let i = (y * w + x) * 3;
                for c in 0..3 {
                    acc[c] += to_f64(rendered.data[i + c]);
                }
                n += 1;
            }
        }
        let rgb = acc.map(|v| v / n.max(1) as f64);
        let mean = ((rgb[0] + rgb[1] + rgb[2]) / 3.0).max(1e-4);
        let norm = rgb.map(|v| v / mean);
        let rg = norm[0] - norm[1];
        let gb = norm[1] - norm[2];
        let rb = norm[0] - norm[2];
        ((rg * rg + gb * gb + rb * rb) / 3.0).sqrt()
    };
    (sample(0.12, 0.24), sample(0.44, 0.56), sample(0.76, 0.88))
}

#[test]
fn clean_negative_has_near_zero_crossover_and_is_identity() {
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let frame = build_synthetic_negative(&film, &paper, 160, 120, true, 0.0, |cmy| cmy);
    let mut p = convert_params();
    let found = negative::detect_base(&film, &p, &frame, None).unwrap();
    p.film_render.base = found.base;
    p.film_render.convert.exposure_compensation_ev = found.exposure_ev;
    let bounds = found
        .verdict
        .picture
        .as_ref()
        .and_then(|pic| PictureBounds::new([pic.x0, pic.y0, pic.x1, pic.y1]).ok())
        .unwrap_or_default();

    let fit = negative::measure_cast(film.clone(), paper.clone(), &p, &data_dir(), &frame, &bounds).unwrap();
    assert!(fit.r.a.abs() < 0.03 && fit.b.a.abs() < 0.03, "clean negative should have near-zero slope: {fit:?}");

    p.film_render.convert.cast_fit = Some(fit);
    let mut p0 = p.clone();
    p0.film_render.convert.cast_removal = 0.0;
    let mut p1 = p.clone();
    p1.film_render.convert.cast_removal = 1.0;

    let (r0, _) = Pipeline::new_with_spectral(film.clone(), paper.clone(), p0, &data_dir())
        .unwrap()
        .process_with_backend(frame.clone(), &CpuBackend);
    let (r1, _) = Pipeline::new_with_spectral(film, paper, p1, &data_dir())
        .unwrap()
        .process_with_backend(frame, &CpuBackend);
    let max_diff = r0.data.iter().zip(&r1.data).map(|(a, b)| (to_f64(*a) - to_f64(*b)).abs()).fold(0.0, f64::max);
    assert!(max_diff < 0.01, "clean negative changed by {max_diff:.5} with cast_removal=1.0");
}

#[test]
fn linear_crossover_is_measured_and_corrected_on_paper_and_lab_scan() {
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let base_pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), convert_params(), &data_dir()).unwrap();
    let mid_d = NeutralAxis::new(&base_pipe).density([0.0; 3]);

    // Realistic linear crossover around the film's true midtone density:
    // Red dye +18% steeper, Blue dye -15% flatter (classic LED backlight / profile mismatch).
    let frame = build_synthetic_negative(&film, &paper, 160, 120, true, 0.0, |cmy| {
        [
            mid_d[0] + 1.18 * (cmy[0] - mid_d[0]),
            cmy[1],
            mid_d[2] + 0.85 * (cmy[2] - mid_d[2]),
        ]
    });

    let mut p = convert_params();
    let found = negative::detect_base(&film, &p, &frame, None).unwrap();
    assert!(found.looks_negative);
    p.film_render.base = found.base;
    p.film_render.convert.exposure_compensation_ev = found.exposure_ev;
    let bounds = found
        .verdict
        .picture
        .as_ref()
        .and_then(|pic| PictureBounds::new([pic.x0, pic.y0, pic.x1, pic.y1]).ok())
        .unwrap_or_default();

    let fit = negative::measure_cast(film.clone(), paper.clone(), &p, &data_dir(), &frame, &bounds).unwrap();
    assert!(fit.confidence > 0.7, "expected high confidence on linear crossover, got {:.3}", fit.confidence);

    // Paper Print: pick neutral on midtone grey + auto exposure, then compare cast_removal = 0.0 vs 1.0.
    let render_paper = |cast_removal: f32| {
        let mut pp = p.clone();
        pp.film_render.convert.cast_fit = Some(fit);
        pp.film_render.convert.cast_removal = cast_removal;
        let auto = negative::auto_print(film.clone(), paper.clone(), &pp, &data_dir(), &frame, &bounds).unwrap();
        pp.enlarger.print_exposure = auto.print_exposure as f32;
        let neut = negative::neutral_print(film.clone(), paper.clone(), &pp, &data_dir(), &frame, (0.535, 0.25)).unwrap();
        pp.enlarger.m_filter_shift = neut.m_filter_shift as f32;
        pp.enlarger.y_filter_shift = neut.y_filter_shift as f32;
        Pipeline::new_with_spectral(film.clone(), paper.clone(), pp, &data_dir())
            .unwrap()
            .process_with_backend(frame.clone(), &CpuBackend)
            .0
    };

    let (sh0, _mid0, hl0) = neutral_zone_error(&render_paper(0.0), true);
    let (sh1, _mid1, hl1) = neutral_zone_error(&render_paper(1.0), true);
    assert!(
        sh1 + hl1 < 0.25 * (sh0 + hl0),
        "Paper Print linear crossover should drop >75%: before=({sh0:.4},{hl0:.4}) after=({sh1:.4},{hl1:.4})"
    );

    // Lab Scanner (Neutral): compare cast_removal = 0.0 vs 1.0.
    let render_lab = |cast_removal: f32| {
        let mut pl = p.clone();
        pl.film_render.convert.cast_fit = Some(fit);
        pl.film_render.convert.cast_removal = cast_removal;
        pl.lab_scan.active = true;
        pl.lab_scan.scanner = LabScannerModel::Neutral;
        pl.lab_scan.auto = spektrafilm_core::params::LabAutoBalance::Color;
        let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), pl, &data_dir()).unwrap();
        let meter = Arc::new(pipe.meter_lab_scan(&frame, 0.0));
        pipe.with_lab_meter(meter).process_with_backend(frame.clone(), &CpuBackend).0
    };

    let (lsh0, _, lhl0) = neutral_zone_error(&render_lab(0.0), true);
    let (lsh1, _, lhl1) = neutral_zone_error(&render_lab(1.0), true);
    assert!(
        lsh1 + lhl1 < 0.25 * (lsh0 + lhl0),
        "Lab Scanner linear crossover should drop >75%: before=({lsh0:.4},{lhl0:.4}) after=({lsh1:.4},{lhl1:.4})"
    );
}

#[test]
fn quadratic_sbend_crossover_is_measured_and_corrected() {
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let base_pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), convert_params(), &data_dir()).unwrap();
    let mid_d = NeutralAxis::new(&base_pipe).density([0.0; 3]);

    // Curved crossover around midtone: green shadows + neutral mids + magenta highlights.
    let frame = build_synthetic_negative(&film, &paper, 160, 120, true, 0.0, |cmy| {
        let ur = cmy[0] - mid_d[0];
        let ub = cmy[2] - mid_d[2];
        [
            cmy[0] - 0.14 * ur + 0.18 * ur * ur,
            cmy[1],
            cmy[2] + 0.12 * ub - 0.16 * ub * ub,
        ]
    });

    let mut p = convert_params();
    let found = negative::detect_base(&film, &p, &frame, None).unwrap();
    p.film_render.base = found.base;
    p.film_render.convert.exposure_compensation_ev = found.exposure_ev;
    let bounds = found
        .verdict
        .picture
        .as_ref()
        .and_then(|pic| PictureBounds::new([pic.x0, pic.y0, pic.x1, pic.y1]).ok())
        .unwrap_or_default();

    let fit = negative::measure_cast(film.clone(), paper.clone(), &p, &data_dir(), &frame, &bounds).unwrap();
    assert!(fit.confidence > 0.7, "expected high confidence on S-bend crossover: {fit:?}");
    assert!(fit.r.b.abs() > 0.02 || fit.b.b.abs() > 0.02, "expected non-zero quadratic curvature term: {fit:?}");

    let render = |cr: f32| {
        let mut pp = p.clone();
        pp.film_render.convert.cast_fit = Some(fit);
        pp.film_render.convert.cast_removal = cr;
        let auto = negative::auto_print(film.clone(), paper.clone(), &pp, &data_dir(), &frame, &bounds).unwrap();
        pp.enlarger.print_exposure = auto.print_exposure as f32;
        let neut = negative::neutral_print(film.clone(), paper.clone(), &pp, &data_dir(), &frame, (0.535, 0.25)).unwrap();
        pp.enlarger.m_filter_shift = neut.m_filter_shift as f32;
        pp.enlarger.y_filter_shift = neut.y_filter_shift as f32;
        Pipeline::new_with_spectral(film.clone(), paper.clone(), pp, &data_dir())
            .unwrap()
            .process_with_backend(frame.clone(), &CpuBackend)
            .0
    };
    let (sh0, _, hl0) = neutral_zone_error(&render(0.0), true);
    let (sh1, _, hl1) = neutral_zone_error(&render(1.0), true);
    assert!(
        sh1 + hl1 < 0.30 * (sh0 + hl0),
        "Quadratic crossover should drop >70%: before=({sh0:.4},{hl0:.4}) after=({sh1:.4},{hl1:.4})"
    );
}

#[test]
fn all_warm_sunset_without_neutrals_gets_low_confidence_and_stays_warm() {
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let params = convert_params();
    let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), params.clone(), &data_dir()).unwrap();
    let axis = NeutralAxis::new(&pipe);
    let converter = FilmConverter::new(&film, &params).unwrap();

    // Test across 0.25x, 0.5x, 0.7x, and 1.0x warm golden-hour/sunset tint amplitudes:
    // uniform scene warmth must NEVER be stripped as a cast, even at moderate golden-hour
    // tints where raw chroma falls below Pass 1's cap.
    for amp in [0.25f64, 0.50, 0.70, 1.00] {
        let (w, h) = (128u32, 96u32);
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            let fy = y as f64 / (h - 1) as f64;
            for x in 0..w {
                let fx = x as f64 / (w - 1) as f64;
                let base = -2.0 + 4.0 * fx;
                let cmy = axis.density([
                    base + amp * 1.05,
                    base + amp * (0.10 - 0.15 * fy),
                    base - amp * 1.25,
                ]);
                let rgb = converter.forward(cmy).map(|v| v * 0.7);
                for c in rgb {
                    data.push(from_f64(c));
                }
            }
        }
        let frame = ImageBuf::from_data(w, h, data);
        let mut p = params.clone();
        p.film_render.convert.exposure_compensation_ev = (1.0 / 0.7f64).log2();
        let fit = negative::measure_cast(film.clone(), paper.clone(), &p, &data_dir(), &frame, &PictureBounds::default()).unwrap();
        if amp >= 1.0 {
            assert!(
                fit.confidence < 0.20,
                "vivid all-warm sunset (amp={amp}) must get low confidence, got {:.3} ({fit:?})",
                fit.confidence
            );
        }
        // Across ALL amplitudes (including 0.25x/0.5x/0.7x golden hour), rendering
        // with cast_removal = 0.5 (default) on Lab Scanner (Auto Off) must preserve
        // midtone warmth (R/B ratio barely moves).
        let render_mid_rb = |cr: f32| {
            let mut pl = p.clone();
            pl.film_render.convert.cast_fit = Some(fit);
            pl.film_render.convert.cast_removal = cr;
            pl.lab_scan.active = true;
            pl.lab_scan.scanner = LabScannerModel::Neutral;
            pl.lab_scan.auto = spektrafilm_core::params::LabAutoBalance::Off;
            let lp = Pipeline::new_with_spectral(film.clone(), paper.clone(), pl, &data_dir()).unwrap();
            let meter = Arc::new(lp.meter_lab_scan(&frame, 0.0));
            let img = lp.with_lab_meter(meter).process_with_backend(frame.clone(), &CpuBackend).0;
            let cx = (w / 2) as usize;
            let cy = (h / 2) as usize;
            let i = (cy * w as usize + cx) * 3;
            (to_f64(img.data[i]) / to_f64(img.data[i + 2]).max(1e-5)).log2()
        };
        let rb0 = render_mid_rb(0.0);
        let rb1 = render_mid_rb(0.5);
        assert!(
            (rb1 - rb0).abs() < 0.08,
            "golden-hour tint (amp={amp}) was stripped by cast_removal=0.5: R/B {rb0:.3} -> {rb1:.3} stops (fit={fit:?})"
        );
    }
}

#[test]
fn live_cast_slider_keeps_midtones_invariant_with_fixed_enlarger_filtration() {
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let frame = build_synthetic_negative(&film, &paper, 160, 120, true, 0.0, |cmy| {
        let ur = cmy[0] - 0.80;
        let ub = cmy[2] - 0.75;
        [0.80 + 1.24 * ur, cmy[1], 0.75 + 0.80 * ub]
    });

    let mut p = convert_params();
    let found = negative::detect_base(&film, &p, &frame, None).unwrap();
    p.film_render.base = found.base;
    p.film_render.convert.exposure_compensation_ev = found.exposure_ev;
    let bounds = found
        .verdict
        .picture
        .as_ref()
        .and_then(|pic| PictureBounds::new([pic.x0, pic.y0, pic.x1, pic.y1]).ok())
        .unwrap_or_default();
    let fit = negative::measure_cast(film.clone(), paper.clone(), &p, &data_dir(), &frame, &bounds).unwrap();
    p.film_render.convert.cast_fit = Some(fit);
    p.film_render.convert.cast_removal = 0.5;

    // Solve enlarger filtration & exposure ONCE (as the app does on detect_base),
    // then drag cast_removal live across 0.0 -> 0.5 -> 1.0 WITHOUT re-solving!
    let auto = negative::auto_print(film.clone(), paper.clone(), &p, &data_dir(), &frame, &bounds).unwrap();
    p.enlarger.print_exposure = auto.print_exposure as f32;
    let neut = negative::neutral_print(film.clone(), paper.clone(), &p, &data_dir(), &frame, (0.535, 0.25)).unwrap();
    p.enlarger.m_filter_shift = neut.m_filter_shift as f32;
    p.enlarger.y_filter_shift = neut.y_filter_shift as f32;

    let render_fixed = |cr: f32| {
        let mut pp = p.clone();
        pp.film_render.convert.cast_removal = cr;
        Pipeline::new_with_spectral(film.clone(), paper.clone(), pp, &data_dir())
            .unwrap()
            .process_with_backend(frame.clone(), &CpuBackend)
            .0
    };
    let (sh0, mid0, hl0) = neutral_zone_error(&render_fixed(0.0), true);
    let (_, mid05, _) = neutral_zone_error(&render_fixed(0.5), true);
    let (sh1, mid1, hl1) = neutral_zone_error(&render_fixed(1.0), true);

    assert!(
        mid0 < 0.03 && mid05 < 0.03 && mid1 < 0.03 && (mid1 - mid0).abs() < 0.015,
        "dragging Cast removal with fixed filtration must keep midtones invariant: mid0={mid0:.4}, mid0.5={mid05:.4}, mid1={mid1:.4}"
    );
    assert!(
        sh1 + hl1 < 0.25 * (sh0 + hl0),
        "dragging Cast removal 0->1 with fixed filtration should cut shadow+highlight cast >75%: ({sh0:.4},{hl0:.4}) -> ({sh1:.4},{hl1:.4})"
    );
}

#[test]
fn sparse_neutral_scene_still_measures_crossover_accurately() {
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let params = convert_params();
    let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), params.clone(), &data_dir()).unwrap();
    let axis = NeutralAxis::new(&pipe);
    let converter = FilmConverter::new(&film, &params).unwrap();

    // Only 16% of rows (centered inside PictureBounds) are neutral grey ramp;
    // 84% are vivid saturated colours.
    let (w, h) = (160u32, 120u32);
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let fy = y as f64 / h as f64;
        for x in 0..w {
            let fx = x as f64 / (w - 1) as f64;
            let stop = -2.4 + 4.8 * fx;
            let stops = if (0.42..0.58).contains(&fy) {
                [stop, stop, stop]
            } else if fy < 0.30 {
                [stop + 0.85, stop - 0.15, stop - 0.90]
            } else if fy < 0.72 {
                [stop - 0.70, stop + 0.55, stop - 0.65]
            } else {
                [stop - 0.80, stop - 0.20, stop + 0.95]
            };
            let cmy = axis.density(stops);
            let dist = [0.80 + 1.22 * (cmy[0] - 0.80), cmy[1], 0.75 + 0.82 * (cmy[2] - 0.75)];
            let rgb = converter.forward(dist).map(|v| v * 0.72);
            for c in rgb {
                data.push(from_f64(c));
            }
        }
    }
    let frame = ImageBuf::from_data(w, h, data);
    let mut p = params;
    p.film_render.convert.exposure_compensation_ev = (1.0 / 0.72f64).log2();
    let fit = negative::measure_cast(film, paper, &p, &data_dir(), &frame, &PictureBounds::default()).unwrap();
    assert!(fit.confidence > 0.55, "sparse 16%-neutral scene should still measure with solid confidence: {fit:?}");
    assert!(
        fit.r.a < -0.10 && fit.b.a > 0.10,
        "sparse 16%-neutral scene should recover correct inverse crossover slopes: {fit:?}"
    );
}

#[test]
fn cast_curve_is_globally_monotone_and_preserves_clear_rebate_under_extremes() {
    // Test extreme fitted curves generated by measure_cast under harsh distortion.
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let frame = build_synthetic_negative(&film, &paper, 128, 96, true, 0.0, |cmy| {
        let ur = cmy[0] - 0.80;
        let ub = cmy[2] - 0.75;
        [
            (cmy[0] + 0.60 * ur + 0.80 * ur * ur).max(0.02),
            cmy[1],
            (cmy[2] - 0.45 * ub - 0.60 * ub * ub).max(0.02),
        ]
    });
    let mut p = convert_params();
    let found = negative::detect_base(&film, &p, &frame, None).unwrap();
    p.film_render.base = found.base;
    p.film_render.convert.exposure_compensation_ev = found.exposure_ev;
    let fit = negative::measure_cast(film, paper, &p, &data_dir(), &frame, &PictureBounds::default()).unwrap();

    let worst_pos_y0 = ConvertCastChannel {
        d_mid: 0.80,
        a: -0.30,
        b: 0.0,
        u_lo: -0.50,
        u_hi: 0.50,
    };
    for ch in [fit.r, fit.b, worst_pos_y0] {
        // Clear film d=0 must map to exact 0.0, and d=d_mid must stay strictly invariant.
        assert_eq!(apply_cast_channel(0.0, &ch, 1.0, 3.5), 0.0);
        if ch.d_mid > 1e-4 {
            assert!(
                (apply_cast_channel(ch.d_mid, &ch, 1.0, 3.5) - ch.d_mid).abs() < 1e-12,
                "d_mid must be invariant for {ch:?}"
            );
        }
        // Strictly monotone AND bounded slope [0.34, 2.55] everywhere (including thin
        // rebate/fog densities d = 0.005..0.05 where naive bridges could amplify 4-8x!).
        for scale in [0.45, 1.0] {
            let mut prev_d = 0.0f64;
            let mut prev_y = 0.0f64;
            for step in 1..=700 {
                let d = step as f64 * 0.005;
                let y = apply_cast_channel(d, &ch, scale, 3.5);
                assert!(y.is_finite() && (0.0..=3.5).contains(&y), "out of bounds: d={d}, y={y}");
                assert!(y >= prev_y, "non-monotone at d={d}: {y} < {prev_y} (ch={ch:?})");
                if y < 3.499 {
                    let slope = (y - prev_y) / (d - prev_d);
                    assert!(
                        (0.34..=2.55).contains(&slope),
                        "slope out of [0.34, 2.55] at d={d:.3} (scale={scale}): slope={slope:.3} (ch={ch:?})"
                    );
                }
                prev_d = d;
                prev_y = y;
            }
        }
    }
}

#[test]
fn redetecting_base_with_existing_cast_fit_is_idempotent_and_keeps_looks_negative_true() {
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let frame = build_synthetic_negative(&film, &paper, 160, 120, true, 0.0, |cmy| {
        [0.80 + 1.15 * (cmy[0] - 0.80), cmy[1], 0.75 + 0.88 * (cmy[2] - 0.75)]
    });
    let mut p = convert_params();
    let found1 = negative::detect_base(&film, &p, &frame, None).unwrap();
    assert!(found1.looks_negative);
    p.film_render.base = found1.base.clone();
    p.film_render.convert.exposure_compensation_ev = found1.exposure_ev;
    let bounds = found1
        .verdict
        .picture
        .as_ref()
        .and_then(|pic| PictureBounds::new([pic.x0, pic.y0, pic.x1, pic.y1]).ok())
        .unwrap_or_default();
    let fit1 = negative::measure_cast(film.clone(), paper.clone(), &p, &data_dir(), &frame, &bounds).unwrap();
    p.film_render.convert.cast_fit = Some(fit1);
    p.film_render.convert.cast_removal = 1.0;

    // Re-running detect_base ("Find again") and measure_cast with cast_fit ALREADY set must
    // still report looks_negative == true and produce the exact same cast_fit!
    let found2 = negative::detect_base(&film, &p, &frame, None).unwrap();
    assert!(found2.looks_negative, "looks_negative broke when cast_fit was already set");
    let fit2 = negative::measure_cast(film, paper, &p, &data_dir(), &frame, &bounds).unwrap();
    assert_eq!(fit1, fit2, "measure_cast must bypass existing cast_fit and be idempotent");
}

#[test]
fn edge_cases_flat_frame_two_band_only_and_over_under_rebate_free_scans() {
    let film = load("kodak_portra_400");
    let paper = load("kodak_portra_endura");
    let params = convert_params();
    let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), params.clone(), &data_dir()).unwrap();
    let axis = NeutralAxis::new(&pipe);
    let converter = FilmConverter::new(&film, &params).unwrap();

    // 1. Flat uniform grey card -> span < 0.8 stops -> confidence 0.0 (identity).
    let flat_rgb = converter.forward(axis.density([0.0; 3]));
    let flat = ImageBuf::from_data(
        64,
        64,
        (0..64 * 64).flat_map(|_| flat_rgb).map(from_f64).collect(),
    );
    let fit_flat = negative::measure_cast(film.clone(), paper.clone(), &params, &data_dir(), &flat, &PictureBounds::default()).unwrap();
    assert_eq!(fit_flat.confidence, 0.0, "flat frame must yield confidence 0.0");

    // 2. Overexposed (+1.2 EV) & underexposed (-1.2 EV) rebate-free scans with
    //    linear crossover pivoted at the scan's midtone density recover the exact
    //    inverse slopes and slash shadow-to-highlight crossover drift >75%!
    for shift in [-1.2f64, 1.2] {
        let mid_cmy = axis.density([shift; 3]);
        let frame = build_synthetic_negative(&film, &paper, 160, 120, false, shift, |cmy| {
            [
                (mid_cmy[0] + 1.15 * (cmy[0] - mid_cmy[0])).max(0.02),
                cmy[1],
                (mid_cmy[2] + 0.85 * (cmy[2] - mid_cmy[2])).max(0.02),
            ]
        });
        let mut p = convert_params();
        p.film_render.convert.exposure_compensation_ev = (1.0 / 0.72f64).log2();
        let fit = negative::measure_cast(film.clone(), paper.clone(), &p, &data_dir(), &frame, &PictureBounds::default()).unwrap();
        assert!(fit.confidence > 0.7, "rebate-free shift={shift:+.1} EV should measure with high confidence: {fit:?}");
        assert!(
            (fit.r.a - (1.0 / 1.15 - 1.0)).abs() < 0.03 && (fit.b.a - (1.0 / 0.85 - 1.0)).abs() < 0.03,
            "rebate-free shift={shift:+.1} EV inverse slopes inaccurate: {fit:?}"
        );

        let render_lab = |cr: f32| {
            let mut pl = p.clone();
            pl.film_render.convert.cast_fit = Some(fit);
            pl.film_render.convert.cast_removal = cr;
            pl.lab_scan.active = true;
            pl.lab_scan.scanner = LabScannerModel::Neutral;
            pl.lab_scan.auto = spektrafilm_core::params::LabAutoBalance::Color;
            let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), pl, &data_dir()).unwrap();
            let meter = Arc::new(pipe.meter_lab_scan(&frame, 0.0));
            pipe.with_lab_meter(meter).process_with_backend(frame.clone(), &CpuBackend).0
        };
        let zone_rg_bg = |rendered: &ImageBuf, fx_lo: f64, fx_hi: f64| -> (f64, f64) {
            let w = rendered.width as usize;
            let h = rendered.height as usize;
            let mut acc = [0.0f64; 3];
            let mut n = 0usize;
            for y in 4..((h as f64 * 0.50) as usize) {
                for x in ((w as f64 * fx_lo) as usize)..((w as f64 * fx_hi) as usize) {
                    let i = (y * w + x) * 3;
                    for c in 0..3 {
                        acc[c] += to_f64(rendered.data[i + c]);
                    }
                    n += 1;
                }
            }
            let rgb = acc.map(|v| (v / n.max(1) as f64).max(1e-5));
            ((rgb[0] / rgb[1]).log2(), (rgb[2] / rgb[1]).log2())
        };
        let drift = |rendered: &ImageBuf| {
            let (sr, sb) = zone_rg_bg(rendered, 0.14, 0.24);
            let (hr, hb) = zone_rg_bg(rendered, 0.76, 0.86);
            (sr - hr).abs() + (sb - hb).abs()
        };
        let d0 = drift(&render_lab(0.0));
        let d1 = drift(&render_lab(1.0));
        assert!(
            d1 < 0.25 * d0,
            "rebate-free shift={shift:+.1} EV shadow-to-highlight crossover drift should drop >75%: {d0:.4} -> {d1:.4} stops"
        );
    }

    // 3. Verify arbitrary ConvertCastFit with confidence 0 is an exact no-op.
    let zero_fit = ConvertCastFit {
        confidence: 0.0,
        r: ConvertCastChannel { d_mid: 0.8, a: 0.3, b: -0.2, u_lo: -0.4, u_hi: 0.4 },
        b: ConvertCastChannel { d_mid: 0.8, a: -0.3, b: 0.2, u_lo: -0.4, u_hi: 0.4 },
    };
    assert_eq!(apply_cast_channel(1.2, &zero_fit.r, 0.0, 3.0), 1.2);
}
