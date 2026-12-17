//! A frame rendered smaller than its export predicts the export averaged down
//! to its size (`Pipeline::with_pixel_scale`, `spektrafilm_model::preview_scale`).

use spektrafilm_core::{
    grain,
    params::{GrainParams, RuntimeParams},
    pipeline::Pipeline,
    preview::{downsample_area, export_scale, preview_cap},
    profile,
};
use spektrafilm_gpu::{ComputeBackend, cpu_backend::CpuBackend, wgpu_backend::WgpuBackend};
use spektrafilm_math::{
    image::ImageBuf,
    precision::{from_f64, to_f64},
};
use spektrafilm_model::grain::{GrainSettings, apply_grain, apply_grain_tiled, gpu_params};
use std::path::{Path, PathBuf};

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")
}

fn load(name: &str) -> profile::Profile {
    profile::resolve_for_render(profile::load_profile_by_name(&data(), name).unwrap(), None)
}

fn flat(w: u32, h: u32, v: f64) -> ImageBuf {
    ImageBuf::from_data(w, h, vec![from_f64(v); (w * h * 3) as usize])
}

/// RMS of channel 1 and its correlation at `lag` pixels, across and down.
fn noise(img: &ImageBuf, lag: usize) -> (f64, f64) {
    let (w, h) = (img.width as usize, img.height as usize);
    let at = |x: usize, y: usize| to_f64(img.data[(y * w + x) * 3 + 1]);
    let margin = 8;
    let (xs, ys) = (margin..w - margin - lag, margin..h - margin - lag);
    let n = (xs.len() * ys.len()) as f64;
    let points = || ys.clone().flat_map(|y| xs.clone().map(move |x| (x, y)));
    let mean = points().map(|(x, y)| at(x, y)).sum::<f64>() / n;
    let var = points().map(|(x, y)| (at(x, y) - mean).powi(2)).sum::<f64>() / n;
    let cov = points()
        .map(|(x, y)| (at(x, y) - mean) * (at(x + lag, y) + at(x, y + lag) - 2.0 * mean) / 2.0)
        .sum::<f64>()
        / n;
    (var.sqrt(), cov / var)
}

/// The export's frame is this many times the reduced one.
const REDUCTION: u32 = 3;
const PIXEL_UM: f64 = 6.0;

#[test]
fn reduced_grain_and_clumps_match_the_averaged_export() {
    let gpu = WgpuBackend::new();
    let film = load("kodak_portra_400");
    let curves = grain::grain_curves(&film);
    let (w, h) = (480, 480);
    for (clumping, clump_range) in [(0.0, 4.0), (100.0, 4.0), (100.0, 16.0)] {
        let params = GrainParams { clumping, clump_range, ..GrainParams::default() };
        let export = grain::grain_settings(&film, &params);
        let reduced = GrainSettings { pixel_scale: 1.0 / REDUCTION as f64, ..export.clone() };
        let full = flat(w * REDUCTION, h * REDUCTION, 0.9);
        let small = flat(w, h, 0.9);
        let run = |img: &ImageBuf, um: f64, s: &GrainSettings| {
            let mut frames = vec![
                ("CPU", apply_grain(img.clone(), um, s, &curves, false, false, false)),
                ("CPU tile", apply_grain_tiled(img.clone(), um, s, &curves, false, false, (0, 0, img.width), None)),
            ];
            if let Some(gpu) = &gpu {
                frames.push(("GPU", gpu.run_grain(img, &gpu_params(&curves, s, um, false, false))));
            }
            frames
        };
        // Half the widest clump's sigma across, in reduced pixels.
        let lag = ((clump_range * 0.89 / REDUCTION as f64 / 2.0).round() as usize).max(1);
        let coarse = PIXEL_UM * REDUCTION as f64;
        for ((engine, export_frame), (_, reduced_frame)) in run(&full, PIXEL_UM, &export).iter().zip(run(&small, coarse, &reduced)) {
            let (want, want_corr) = noise(&downsample_area(export_frame, (w, h)), lag);
            let (got, got_corr) = noise(&reduced_frame, lag);
            let label = format!("{engine}, clumping {clumping} range {clump_range}");
            // 0.5 times the export's before the factor, and correlated over
            // three times the distance.
            let tolerance = if clump_range > 4.0 { 0.10 } else { 0.04 };
            assert!((got / want - 1.0).abs() < tolerance, "{label}: RMS {got:.5}, export {want:.5}");
            // Neighbouring pixels of the averaged export share a little more
            // than a blur this small gives the reduced frame's.
            assert!((got_corr - want_corr).abs() < 0.15, "{label}: correlation at {lag} px {got_corr:.3}, export {want_corr:.3}");
        }
    }
}

fn pipeline(params: RuntimeParams) -> Pipeline {
    let named = |name| profile::load_profile_by_name(&data(), name).unwrap();
    Pipeline::new_with_spectral(named("kodak_portra_400"), named("kodak_portra_endura"), params, &data()).unwrap()
}

fn everything_in_pixels() -> RuntimeParams {
    let mut p = RuntimeParams::default();
    p.camera.auto_exposure = false;
    p.io.output_cctf_encoding = false;
    p.film_render.grain.clumping = 100.0;
    p.print_render.glare.active = true;
    p.scanner.lens_blur = 0.6;
    p
}

#[test]
fn the_exports_own_size_renders_as_without_a_scale() {
    let pipe = pipeline(everything_in_pixels());
    let image = flat(96, 64, 0.18);
    let mut backends: Vec<Box<dyn ComputeBackend>> = vec![Box::new(CpuBackend)];
    backends.extend(WgpuBackend::new().map(|b| Box::new(b) as Box<dyn ComputeBackend>));
    for backend in &backends {
        let plain = pipe.process(image.clone(), backend.as_ref());
        // A frame larger than the export never enlarges anything either.
        for scale in [1.0, 1.5, f64::NAN] {
            let scaled = pipe.clone().with_pixel_scale(scale).process(image.clone(), backend.as_ref());
            assert!(plain.data.iter().zip(&scaled.data).all(|(a, b)| a.to_bits() == b.to_bits()), "{} at {scale}", backend.name());
        }
        let reduced = pipe.clone().with_pixel_scale(0.5).process(image.clone(), backend.as_ref());
        assert_ne!(plain.data, reduced.data, "{}", backend.name());
    }
}

#[test]
fn reduced_glare_matches_the_averaged_export() {
    let mut params = everything_in_pixels();
    params.film_render.grain.active = false;
    let pipe = pipeline(params);
    let mut backends: Vec<Box<dyn ComputeBackend>> = vec![Box::new(CpuBackend)];
    backends.extend(WgpuBackend::new().map(|b| Box::new(b) as Box<dyn ComputeBackend>));
    let (w, h) = (300, 300);
    for backend in &backends {
        let export = pipe.process(flat(w * REDUCTION, h * REDUCTION, 0.02), backend.as_ref());
        let reduced = pipe.clone().with_pixel_scale(1.0 / REDUCTION as f64).process(flat(w, h, 0.02), backend.as_ref());
        let (want, _) = noise(&downsample_area(&export, (w, h)), 1);
        let (got, _) = noise(&reduced, 1);
        assert!((got / want - 1.0).abs() < 0.05, "{}: {got:.6}, export {want:.6}", backend.name());
    }
}

#[test]
fn a_limited_preview_is_scaled_from_the_whole_export() {
    let working = (6000, 4000);
    let limited = preview_cap(working, true);
    assert_eq!(export_scale(working, working), 1.0);
    assert!((export_scale(limited, working) - 0.707).abs() < 0.001);
    // Turned frames count by their longer side.
    assert_eq!(export_scale((1000, 1500), (4000, 6000)), 0.25);
}
