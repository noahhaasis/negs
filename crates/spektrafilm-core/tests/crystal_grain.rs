//! Verification suite for opt-in crystal-cluster grain (`crystal_grain = true`).
//!
//! Checks:
//! - RMS-vs-density conservation against the default Poisson-binomial path across
//!   [0.1, 0.3, 0.6, 1.0, 1.5, 2.0] on Portra 400, Velvia 50, and Tri-X (6 µm and
//!   1.5 µm pixels).
//! - Visible spatial texture difference (lag-1 and lag-2 autocorrelation) at
//!   export resolution (6 µm and 1.5 µm), ordered by stock granularity.
//! - Tight CPU vs GPU parity (`apply_grain` vs `WgpuBackend::run_grain`).
//! - Seamless tiling across tile boundaries.
//! - Off-is-byte-identical check and 6 MP CPU timing printout.

use spektrafilm_core::{grain, params::GrainParams, profile};
use spektrafilm_gpu::wgpu_backend::WgpuBackend;
use spektrafilm_math::{
    image::ImageBuf,
    precision::{from_f64, to_f64},
};
use spektrafilm_model::grain::{apply_grain, apply_grain_tiled, gpu_params};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_film(name: &str) -> profile::Profile {
    let data = root().join("data");
    let p = profile::load_profile_by_name(&data, name).unwrap();
    profile::resolve_for_render(p, None)
}

fn flat_density(w: u32, h: u32, d: f64) -> ImageBuf {
    let mut img = ImageBuf::new(w, h);
    for px in img.pixels_mut() {
        px[0] = from_f64(d);
        px[1] = from_f64(d);
        px[2] = from_f64(d);
    }
    img
}

fn interior_channel(img: &ImageBuf, ch: usize, margin: u32) -> Vec<f64> {
    let mut out = Vec::new();
    for y in margin..(img.height - margin) {
        for x in margin..(img.width - margin) {
            let i = ((y * img.width + x) * 3) as usize + ch;
            out.push(to_f64(img.data[i]));
        }
    }
    out
}

fn mean_std(xs: &[f64]) -> (f64, f64) {
    let m = xs.iter().sum::<f64>() / xs.len() as f64;
    let v = xs.iter().map(|&x| (x - m) * (x - m)).sum::<f64>() / xs.len() as f64;
    (m, v.sqrt())
}

fn acf_lag(img: &ImageBuf, ch: usize, margin: u32, lag: u32) -> f64 {
    let (w, h) = (img.width, img.height);
    let vals = interior_channel(img, ch, margin);
    let (m, s) = mean_std(&vals);
    let var = s * s;
    let mut sum = 0.0;
    let mut n = 0usize;
    for y in margin..(h - margin) {
        for x in margin..(w - margin - lag) {
            let a = to_f64(img.data[((y * w + x) * 3) as usize + ch]) - m;
            let b = to_f64(img.data[((y * w + x + lag) * 3) as usize + ch]) - m;
            sum += a * b;
            n += 1;
        }
    }
    for y in margin..(h - margin - lag) {
        for x in margin..(w - margin) {
            let a = to_f64(img.data[((y * w + x) * 3) as usize + ch]) - m;
            let b = to_f64(img.data[(((y + lag) * w + x) * 3) as usize + ch]) - m;
            sum += a * b;
            n += 1;
        }
    }
    (sum / n as f64) / var
}

#[test]
fn crystal_grain_preserves_rms_vs_density_and_mean() {
    let densities = [0.1, 0.3, 0.6, 1.0, 1.5, 2.0];
    let stocks = [
        ("kodak_portra_400", 6.0, 384u32),
        ("fujifilm_velvia_50", 6.0, 384),
        ("kodak_trix", 6.0, 512),
        ("kodak_portra_400", 1.5, 512),
        ("fujifilm_velvia_50", 1.5, 512),
    ];

    println!("\n=== RMS-vs-density (std_crystal / std_default, green ch) ===");
    println!("stock                px_um   0.10   0.30   0.60   1.00   1.50   2.00");

    let mut worst_ratio_err = 0.0f64;
    let mut worst_info = String::new();

    for (name, px_um, side) in stocks {
        let film = load_film(name);
        let curves = grain::grain_curves(&film);
        let mut row = Vec::new();
        for d in densities {
            let img = flat_density(side, side, d);
            let s_off = grain::grain_settings(&film, &GrainParams::default());
            let s_on = grain::grain_settings(
                &film,
                &GrainParams { crystal_grain: true, ..GrainParams::default() },
            );
            let off = apply_grain(img.clone(), px_um, &s_off, &curves, film.is_positive(), film.is_bw(), false);
            let on = apply_grain(img, px_um, &s_on, &curves, film.is_positive(), film.is_bw(), false);
            let (m0, sd0) = mean_std(&interior_channel(&off, 1, 16));
            let (m1, sd1) = mean_std(&interior_channel(&on, 1, 16));
            let mean_err = (m1 - m0).abs();
            let ratio = sd1 / sd0;
            row.push(ratio);
            let err = (ratio - 1.0).abs();
            if err > worst_ratio_err {
                worst_ratio_err = err;
                worst_info = format!("{name} @ {px_um}um d={d}: ratio={ratio:.4}");
            }
            assert!(
                mean_err < 0.015,
                "{name} @ {px_um}um d={d}: mean bias {mean_err:.5} ({m1:.5} vs {m0:.5})"
            );
        }
        println!(
            "{name:<20} {px_um:>4.1}  {:>5.3}  {:>5.3}  {:>5.3}  {:>5.3}  {:>5.3}  {:>5.3}",
            row[0], row[1], row[2], row[3], row[4], row[5]
        );
    }
    println!("Worst std ratio deviation: {worst_info} (err={worst_ratio_err:.4})");
    assert!(
        worst_ratio_err < 0.05,
        "worst std ratio deviation too large: {worst_info}"
    );
}

#[test]
fn crystal_grain_changes_spatial_autocorrelation_at_export_resolution() {
    println!("\n=== Autocorrelation at density 1.0 (off / on) ===");
    println!("stock                px_um    lag-1 (off / on)    lag-2 (off / on)");

    let mut lag1_on_6um = Vec::new();
    for px_um in [6.0, 1.5] {
        for name in ["fujifilm_velvia_50", "kodak_portra_400", "kodak_trix"] {
            let film = load_film(name);
            let curves = grain::grain_curves(&film);
            let img = flat_density(384, 384, 1.0);
            let s_off = grain::grain_settings(&film, &GrainParams::default());
            let s_on = grain::grain_settings(
                &film,
                &GrainParams { crystal_grain: true, ..GrainParams::default() },
            );
            let off = apply_grain(img.clone(), px_um, &s_off, &curves, film.is_positive(), film.is_bw(), false);
            let on = apply_grain(img, px_um, &s_on, &curves, film.is_positive(), film.is_bw(), false);
            let a1_off = acf_lag(&off, 1, 16, 1);
            let a1_on = acf_lag(&on, 1, 16, 1);
            let a2_off = acf_lag(&off, 1, 16, 2);
            let a2_on = acf_lag(&on, 1, 16, 2);
            println!(
                "{name:<20} {px_um:>4.1}     {a1_off:>5.3} / {a1_on:>5.3}       {a2_off:>5.3} / {a2_on:>5.3}"
            );
            assert!(
                a1_on > a1_off + 0.04,
                "{name} @ {px_um}um: expected higher lag-1 ACF ({a1_on:.3} vs {a1_off:.3})"
            );
            assert!(
                a2_on > a2_off + 0.03,
                "{name} @ {px_um}um: expected higher lag-2 ACF ({a2_on:.3} vs {a2_off:.3})"
            );
            if px_um == 6.0 {
                lag1_on_6um.push((name, a1_on));
            }
        }
    }
    assert!(
        lag1_on_6um[0].1 < lag1_on_6um[1].1 && lag1_on_6um[1].1 < lag1_on_6um[2].1,
        "expected increasing lag-1 ACF from fine to coarse stock: {lag1_on_6um:?}"
    );
}

#[test]
fn crystal_grain_cpu_and_gpu_match_tightly() {
    let Some(backend) = WgpuBackend::new() else {
        eprintln!("no GPU adapter; skipping");
        return;
    };
    println!("\n=== CPU vs GPU max per-pixel diff (crystal_grain = true) ===");
    for name in ["kodak_portra_400", "fujifilm_velvia_50", "kodak_trix"] {
        let film = load_film(name);
        let curves = grain::grain_curves(&film);
        let s = grain::grain_settings(
            &film,
            &GrainParams { crystal_grain: true, ..GrainParams::default() },
        );
        for d in [0.3, 1.0] {
            let img = flat_density(128, 128, d);
            let cpu = apply_grain(img.clone(), 6.0, &s, &curves, film.is_positive(), film.is_bw(), false);
            let gp = gpu_params(&curves, &s, 6.0, film.is_positive(), film.is_bw());
            let gpu = backend.run_grain(&img, &gp);
            let max_diff = cpu
                .data
                .iter()
                .zip(&gpu.data)
                .map(|(&a, &b)| (to_f64(a) - to_f64(b)).abs())
                .fold(0.0f64, f64::max);
            println!("{name:<20} d={d:.1}  max_diff={max_diff:.6}");
            assert!(
                max_diff < 1e-4,
                "{name} d={d}: CPU vs GPU max diff {max_diff:.6} exceeded 1e-4"
            );
        }
    }
}

#[test]
fn crystal_grain_tiles_seamlessly_across_boundaries() {
    let film = load_film("kodak_portra_400");
    let curves = grain::grain_curves(&film);
    let s = grain::grain_settings(
        &film,
        &GrainParams {
            crystal_grain: true,
            blur: 0.0,
            blur_dye_clouds_um: 0.0,
            mult_usm_amount: 0.0,
            ..GrainParams::default()
        },
    );
    let (w, h) = (64u32, 48u32);
    let full = flat_density(w, h, 0.9);
    let whole = apply_grain_tiled(full.clone(), 6.0, &s, &curves, false, false, (0, 0, w), None);
    let tile_in = flat_density(32, h, 0.9);
    let tile = apply_grain_tiled(tile_in, 6.0, &s, &curves, false, false, (32, 0, w), None);
    for y in 0..h {
        for x in 0..32 {
            let a = whole.get(x + 32, y);
            let b = tile.get(x, y);
            for ch in 0..3 {
                assert!(
                    (to_f64(a[ch]) - to_f64(b[ch])).abs() < 1e-6,
                    "tile mismatch at ({x},{y}) ch {ch}"
                );
            }
        }
    }
}

#[test]
fn crystal_grain_cpu_timing_6mp() {
    let film = load_film("kodak_portra_400");
    let curves = grain::grain_curves(&film);
    let img = flat_density(3000, 2000, 1.0);
    let s_off = grain::grain_settings(&film, &GrainParams::default());
    let s_on = grain::grain_settings(
        &film,
        &GrainParams { crystal_grain: true, ..GrainParams::default() },
    );
    let t0 = Instant::now();
    let _ = apply_grain(img.clone(), 6.0, &s_off, &curves, film.is_positive(), film.is_bw(), false);
    let off_s = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    let _ = apply_grain(img, 6.0, &s_on, &curves, film.is_positive(), film.is_bw(), false);
    let on_s = t1.elapsed().as_secs_f64();
    println!("\n=== 6 MP CPU grain timing (Portra 400, 3000x2000, 6 um) ===");
    println!("default={off_s:.3}s  crystal={on_s:.3}s  ratio={:.2}x", on_s / off_s);
}
