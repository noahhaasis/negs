//! Luma grain coupling and multi-scale grain clumping (Negs extensions).
//!
//! Checks:
//! - `clump_weights` matches the analytical reference formula to six digits.
//! - Luma grain (0 / 50 / 100) raises cross-channel correlation while keeping
//!   per-channel mean and variance unchanged, on both CPU and GPU, and is a
//!   no-op on B&W stocks.
//! - Clumping (0 / 50 / 100) raises spatial autocorrelation at clump lags while
//!   holding overall grain RMS steady and zero-mean, on both colour and B&W,
//!   CPU and GPU.
//! - Serial vs parallel CPU grain is bit-identical with both mods on.
//! - Tiled export matches whole-frame export across tile boundaries with both
//!   mods on.
//! - Presets round-trip the new grain keys and default cleanly for old files.

use spektrafilm_core::{
    grain,
    params::{GrainParams, RuntimeParams},
    pipeline::Pipeline,
    post::PostParams,
    presets,
    profile,
    tiled_export::{self, ExportSource},
};
use spektrafilm_gpu::{cpu_backend::CpuBackend, wgpu_backend::WgpuBackend};
use spektrafilm_math::{
    image::ImageBuf,
    precision::{from_f64, to_f64},
};
use spektrafilm_model::grain::{apply_grain, clump_weights, gpu_params, poisson_icdf};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn load_film(name: &str) -> profile::Profile {
    let data = root().join("data");
    let p = profile::load_profile_by_name(&data, name).unwrap();
    profile::resolve_for_render(p, None)
}

fn flat_density(w: u32, h: u32, d: [f64; 3]) -> ImageBuf {
    let mut img = ImageBuf::new(w, h);
    for px in img.pixels_mut() {
        px[0] = from_f64(d[0]);
        px[1] = from_f64(d[1]);
        px[2] = from_f64(d[2]);
    }
    img
}

/// Crop a margin off an image so boundary reflection doesn't skew statistics.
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

fn corr(a: &[f64], b: &[f64]) -> f64 {
    let (ma, sa) = mean_std(a);
    let (mb, sb) = mean_std(b);
    let cov = a.iter().zip(b).map(|(&x, &y)| (x - ma) * (y - mb)).sum::<f64>() / a.len() as f64;
    cov / (sa * sb)
}

/// Horizontal + vertical autocorrelation at `lag` pixels on the interior.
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
fn clump_weights_match_reference_to_six_digits() {
    assert_eq!(clump_weights(0.0, 4.0, 0.89, 0.89, 0.3, Some([0.7, 1.5]), Some([0.7, 0.7])), [1.0, 0.0, 0.0]);

    // Exact 12-digit reference values from spektrafilm-grain-mods.md's `clump_weights()`.
    let k_half = clump_weights(0.5, 4.0, 0.89, 0.89, 0.3, Some([0.7, 1.5]), Some([0.7, 0.7]));
    for (got, exp) in k_half.iter().zip([0.687_209_502_665, 0.712_071_392_838, 1.293_827_654_124]) {
        assert!((got - exp).abs() < 1e-11, "spread=0.5: got {k_half:?}, expected {exp}");
    }
    let k_full = clump_weights(1.0, 4.0, 0.89, 0.89, 0.3, Some([0.7, 1.5]), Some([0.7, 0.7]));
    for (got, exp) in k_full.iter().zip([0.494_867_814_824, 1.025_542_320_953, 1.863_401_659_820]) {
        assert!((got - exp).abs() < 1e-11, "spread=1.0: got {k_full:?}, expected {exp}");
    }
    let k_no_scan = clump_weights(1.0, 4.0, 0.89, 0.89, 0.3, Some([0.7, 1.5]), None);
    for (got, exp) in k_no_scan.iter().zip([0.443_831_116_104, 0.919_776_108_460, 1.671_225_352_819]) {
        assert!((got - exp).abs() < 1e-11, "spread=1.0 no scan: got {k_no_scan:?}, expected {exp}");
    }
}

#[test]
fn luma_grain_correlates_channels_and_preserves_variance_cpu_and_gpu() {
    let film = load_film("kodak_portra_400");
    let curves = grain::grain_curves(&film);
    let field = flat_density(192, 192, [0.9, 0.9, 0.9]);
    let gpu = WgpuBackend::new();

    let run = |luma: f64| {
        let gp = GrainParams { luma_grain: luma, ..GrainParams::default() };
        let settings = grain::grain_settings(&film, &gp);
        let cpu_out = apply_grain(field.clone(), 6.0, &settings, &curves, film.is_positive(), false, false);
        let gpu_out = gpu.as_ref().map(|b| {
            let p = gpu_params(&curves, &settings, 6.0, film.is_positive(), false);
            b.run_grain(&field, &p)
        });
        (cpu_out, gpu_out)
    };

    let (cpu0, gpu0) = run(0.0);
    let (cpu50, gpu50) = run(50.0);
    let (cpu100, gpu100) = run(100.0);

    let check = |label: &str, out0: &ImageBuf, out50: &ImageBuf, out100: &ImageBuf| {
        let chs = |img: &ImageBuf| [0, 1, 2].map(|c| interior_channel(img, c, 12));
        let (c0, c50, c100) = (chs(out0), chs(out50), chs(out100));

        // Mean and std per channel stay close to the uncoupled reference.
        for ch in 0..3 {
            let (m0, s0) = mean_std(&c0[ch]);
            for (tag, vals) in [("50%", &c50[ch]), ("100%", &c100[ch])] {
                let (m, s) = mean_std(vals);
                assert!((m - m0).abs() < 0.01, "{label} ch {ch} {tag}: mean {m} vs {m0}");
                assert!((s / s0 - 1.0).abs() < 0.06, "{label} ch {ch} {tag}: std {s} vs {s0}");
            }
        }

        // Cross-channel correlation rises cleanly from ~0 to ~0.5 to ~1.0.
        let r0 = corr(&c0[0], &c0[1]);
        let r50 = corr(&c50[0], &c50[1]);
        let r100 = corr(&c100[0], &c100[1]);
        assert!(r0.abs() < 0.05, "{label}: expected ~0 corr at 0%, got {r0}");
        assert!((0.40..0.65).contains(&r50), "{label}: expected ~0.5 corr at 50%, got {r50}");
        assert!(r100 > 0.96, "{label}: expected >0.96 corr at 100%, got {r100}");
    };

    check("CPU", &cpu0, &cpu50, &cpu100);
    if let (Some(g0), Some(g50), Some(g100)) = (gpu0, gpu50, gpu100) {
        check("GPU", &g0, &g50, &g100);
    }

    // B&W stock: luma_grain is a strict no-op.
    let bw = load_film("kodak_trix");
    let bw_curves = grain::grain_curves(&bw);
    let bw0 = apply_grain(
        field.clone(),
        6.0,
        &grain::grain_settings(&bw, &GrainParams::default()),
        &bw_curves,
        bw.is_positive(),
        true,
        false,
    );
    let bw100 = apply_grain(
        field,
        6.0,
        &grain::grain_settings(&bw, &GrainParams { luma_grain: 100.0, ..GrainParams::default() }),
        &bw_curves,
        bw.is_positive(),
        true,
        false,
    );
    assert_eq!(
        bw0.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        bw100.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
    );
}

#[test]
fn clumping_increases_coarse_correlation_and_holds_rms_cpu_and_gpu() {
    let gpu = WgpuBackend::new();
    for (stock, bw) in [("kodak_portra_400", false), ("kodak_trix", true)] {
        let film = load_film(stock);
        let curves = grain::grain_curves(&film);
        let field = flat_density(256, 256, [0.9, 0.9, 0.9]);

        let run = |clumping: f64| {
            let gp = GrainParams { clumping, ..GrainParams::default() };
            let settings = grain::grain_settings(&film, &gp);
            let cpu_out = apply_grain(field.clone(), 6.0, &settings, &curves, film.is_positive(), bw, false);
            let gpu_out = gpu.as_ref().map(|b| {
                let p = gpu_params(&curves, &settings, 6.0, film.is_positive(), bw);
                b.run_grain(&field, &p)
            });
            (cpu_out, gpu_out)
        };

        let (cpu0, gpu0) = run(0.0);
        let (cpu100, gpu100) = run(100.0);

        let check = |label: &str, out0: &ImageBuf, out100: &ImageBuf| {
            let v0 = interior_channel(out0, 0, 24);
            let v100 = interior_channel(out100, 0, 24);
            let (m0, s0) = mean_std(&v0);
            let (m100, s100) = mean_std(&v100);
            assert!((m100 - m0).abs() < 0.015, "{stock} {label}: mean shifted {m0} -> {m100}");
            // Analytical normalization holds RMS within ~10% of the plain grain.
            assert!(
                (s100 / s0 - 1.0).abs() < 0.14,
                "{stock} {label}: RMS drifted too far: {s0} -> {s100} (ratio {:.3})",
                s100 / s0
            );
            // Coarse autocorrelation at lag 4 px rises substantially.
            let a0 = acf_lag(out0, 0, 24, 4);
            let a100 = acf_lag(out100, 0, 24, 4);
            assert!(
                a100 > a0 + 0.15,
                "{stock} {label}: expected lag-4 ACF to rise with clumping, got {a0:.3} -> {a100:.3}"
            );
            if bw {
                assert!(out100.pixels().all(|px| (px[0] - px[1]).abs() < 1e-6 && (px[1] - px[2]).abs() < 1e-6));
            }
        };

        check("CPU", &cpu0, &cpu100);
        if let (Some(g0), Some(g100)) = (gpu0, gpu100) {
            check("GPU", &g0, &g100);
        }
    }
}

#[test]
fn serial_and_parallel_grain_are_bit_identical_with_mods() {
    let film = load_film("kodak_portra_400");
    let curves = grain::grain_curves(&film);
    let field = flat_density(64, 64, [0.8, 0.9, 1.0]);
    let gp = GrainParams {
        luma_grain: 60.0,
        clumping: 70.0,
        ..GrainParams::default()
    };
    let settings = grain::grain_settings(&film, &gp);
    let par = apply_grain(field.clone(), 6.0, &settings, &curves, film.is_positive(), false, false);
    let ser = apply_grain(field, 6.0, &settings, &curves, film.is_positive(), false, true);
    assert_eq!(
        par.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        ser.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
    );
}

#[test]
fn tiled_export_matches_whole_frame_with_luma_and_clumping() {
    let data = root().join("data");
    let mut params = RuntimeParams::default();
    params.camera.auto_exposure = false;
    params.film_render.halation.active = false;
    params.film_render.dir_couplers.active = false;
    params.film_render.glare.active = false;
    params.print_render.glare.active = false;
    params.film_render.grain.active = true;
    params.film_render.grain.amount = 1.25;
    params.film_render.grain.luma_grain = 65.0;
    params.film_render.grain.clumping = 75.0;
    params.film_render.grain.clump_range = 6.0;
    params.film_render.grain.sparkle = 40.0;

    let pipeline = Pipeline::new_with_spectral(
        profile::load_profile_by_name(&data, "kodak_portra_400").unwrap(),
        profile::load_profile_by_name(&data, "kodak_portra_endura").unwrap(),
        params,
        &data,
    )
    .unwrap();

    // Smooth gradient test image (640x480) forced into multiple tiles.
    let (w, h) = (640u32, 480u32);
    let mut img = ImageBuf::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 3) as usize;
            let u = x as f64 / w as f64;
            let v = y as f64 / h as f64;
            img.data[i] = from_f64(0.12 + 0.25 * u);
            img.data[i + 1] = from_f64(0.15 + 0.20 * v);
            img.data[i + 2] = from_f64(0.18 + 0.15 * (1.0 - u));
        }
    }

    let backend: Box<dyn spektrafilm_gpu::ComputeBackend> = match WgpuBackend::new() {
        Some(b) => Box::new(b),
        None => Box::new(CpuBackend),
    };
    let post = PostParams::default();
    let (_, _, whole, rep_whole) = tiled_export::export_tiled_rgb8(
        &ExportSource::from_image(img.clone()),
        &pipeline,
        &post,
        backend.as_ref(),
        (w as u64) * (h as u64),
        tiled_export::DEFAULT_MAX_TILE_HALO,
    )
    .unwrap();
    assert_eq!(rep_whole.total_tiles, 1);

    let (_, _, tiled, rep_tiled) = tiled_export::export_tiled_rgb8(
        &ExportSource::from_image(img),
        &pipeline,
        &post,
        backend.as_ref(),
        120_000, // Forces a 2×2 tile grid while leaving room for the clump halo
        tiled_export::DEFAULT_MAX_TILE_HALO,
    )
    .unwrap();
    assert!(rep_tiled.total_tiles > 1, "expected >1 tile, got {}", rep_tiled.total_tiles);

    let max_diff = whole
        .iter()
        .zip(&tiled)
        .map(|(&a, &b)| (a as i32 - b as i32).abs())
        .max()
        .unwrap_or(0);
    assert!(max_diff <= 1, "tiled vs whole-frame max RGB8 diff = {max_diff} (tiles={})", rep_tiled.total_tiles);
}

#[test]
fn poisson_icdf_bounds_near_one_never_spike() {
    let max_u = 1.0 - (1.0 / 16_777_216.0);
    for &lam in &[0.5_f64, 5.0, 29.9, 30.0, 200.0] {
        let cap = (lam + 6.0 * lam.sqrt() + 10.0).ceil();
        for &u in &[max_u, 1.0] {
            let k = poisson_icdf(u, lam);
            assert!(k.is_finite() && k >= lam, "lam={lam} u={u}: k={k}");
            assert!(k <= cap, "lam={lam} u={u}: runaway hot speck k={k} > cap={cap}");
        }
    }
}

#[test]
fn luma_grain_one_percent_does_not_reroll_uncoupled_pixels() {
    let film = load_film("kodak_portra_400");
    let curves = grain::grain_curves(&film);
    let field = flat_density(128, 128, [0.9, 0.9, 0.9]);
    let gp0 = GrainParams {
        blur: 0.0,
        blur_dye_clouds_um: 0.0,
        mult_usm_amount: 0.0,
        luma_grain: 0.0,
        ..GrainParams::default()
    };
    let gp1 = GrainParams { luma_grain: 1.0, ..gp0.clone() };
    let s0 = grain::grain_settings(&film, &gp0);
    let s1 = grain::grain_settings(&film, &gp1);

    // Whole-frame CPU (MT19937 hybrid)
    let c0 = apply_grain(field.clone(), 6.0, &s0, &curves, film.is_positive(), false, false);
    let c1 = apply_grain(field.clone(), 6.0, &s1, &curves, film.is_positive(), false, false);
    let changed_cpu = c0
        .pixels()
        .zip(c1.pixels())
        .filter(|(a, b)| (a[0] - b[0]).abs() > 1e-6 || (a[1] - b[1]).abs() > 1e-6 || (a[2] - b[2]).abs() > 1e-6)
        .count();
    let frac_cpu = changed_cpu as f64 / (128.0 * 128.0);
    // 3 sublayers × 1% ≈ 3% of pixels touch at least one coupled sublayer.
    assert!(frac_cpu < 0.06, "CPU 0%->1% re-rolled too many pixels: {:.1}%", frac_cpu * 100.0);

    // GPU (PCG hybrid)
    if let Some(gpu) = WgpuBackend::new() {
        let g0 = gpu.run_grain(&field, &gpu_params(&curves, &s0, 6.0, film.is_positive(), false));
        let g1 = gpu.run_grain(&field, &gpu_params(&curves, &s1, 6.0, film.is_positive(), false));
        let changed_gpu = g0
            .pixels()
            .zip(g1.pixels())
            .filter(|(a, b)| (a[0] - b[0]).abs() > 1e-6 || (a[1] - b[1]).abs() > 1e-6 || (a[2] - b[2]).abs() > 1e-6)
            .count();
        let frac_gpu = changed_gpu as f64 / (128.0 * 128.0);
        assert!(frac_gpu < 0.06, "GPU 0%->1% re-rolled too many pixels: {:.1}%", frac_gpu * 100.0);
    }
}

#[test]
fn clumping_is_zero_mean_across_densities_and_stocks_cpu_and_gpu() {
    let gpu = WgpuBackend::new();
    // Includes stocks with non-zero raw density-curve minimums and uneven RMS.
    for stock in ["kodak_portra_400", "kodak_vision3_500t", "fujifilm_provia_100f", "agfa_agfachrome_200"] {
        let film = load_film(stock);
        let curves = grain::grain_curves(&film);
        let s0 = grain::grain_settings(&film, &GrainParams::default());
        let s100 = grain::grain_settings(&film, &GrainParams { clumping: 100.0, ..GrainParams::default() });
        for &d in &[0.05, 0.5, 1.2, 2.2] {
            let field = flat_density(256, 256, [d, d, d]);
            let c0 = apply_grain(field.clone(), 6.0, &s0, &curves, film.is_positive(), false, false);
            let c100 = apply_grain(field.clone(), 6.0, &s100, &curves, film.is_positive(), false, false);
            for ch in 0..3 {
                let (m0, s0_ch) = mean_std(&interior_channel(&c0, ch, 24));
                let (m100, _) = mean_std(&interior_channel(&c100, ch, 24));
                // Allow for finite-sample fluctuation of the coarse clumps (~208² / 160 ≈ 270 patches) plus 0.002 floor.
                let tol = 0.002 + 4.0 * s0_ch / 270.0_f64.sqrt();
                assert!(
                    (m100 - m0).abs() < tol,
                    "{stock} d={d} ch={ch} CPU mean shift: {m0:.5} -> {m100:.5} (diff {:.5}, tol {tol:.5})",
                    m100 - m0
                );
            }
            if let Some(b) = gpu.as_ref() {
                let g0 = b.run_grain(&field, &gpu_params(&curves, &s0, 6.0, film.is_positive(), false));
                let g100 = b.run_grain(&field, &gpu_params(&curves, &s100, 6.0, film.is_positive(), false));
                for ch in 0..3 {
                    let (m0, s0_ch) = mean_std(&interior_channel(&g0, ch, 24));
                    let (m100, _) = mean_std(&interior_channel(&g100, ch, 24));
                    let tol = 0.002 + 4.0 * s0_ch / 270.0_f64.sqrt();
                    assert!(
                        (m100 - m0).abs() < tol,
                        "{stock} d={d} ch={ch} GPU mean shift: {m0:.5} -> {m100:.5} (diff {:.5}, tol {tol:.5})",
                        m100 - m0
                    );
                }
            }
        }
    }
}

#[test]
fn luma_grain_works_on_uneven_rms_stock_and_clumping_survives_zero_blur() {
    // Vision3 500T has RMS [9, 13, 30] — channels differ by >3x in lambda.
    let film = load_film("kodak_vision3_500t");
    let curves = grain::grain_curves(&film);
    let field = flat_density(192, 192, [0.9, 0.9, 0.9]);
    let s0 = grain::grain_settings(&film, &GrainParams::default());
    let s100 = grain::grain_settings(&film, &GrainParams { luma_grain: 100.0, ..GrainParams::default() });
    let c0 = apply_grain(field.clone(), 6.0, &s0, &curves, film.is_positive(), false, false);
    let c100 = apply_grain(field.clone(), 6.0, &s100, &curves, film.is_positive(), false, false);
    let r_rb_100 = corr(&interior_channel(&c100, 0, 12), &interior_channel(&c100, 2, 12));
    assert!(r_rb_100 > 0.93, "Vision3 500T R/B correlation at 100%: {r_rb_100}");
    for ch in 0..3 {
        let (_, std0) = mean_std(&interior_channel(&c0, ch, 12));
        let (_, std100) = mean_std(&interior_channel(&c100, ch, 12));
        assert!((std100 / std0 - 1.0).abs() < 0.06, "Vision3 ch {ch} std {std0} -> {std100}");
    }

    // Clumping with blur = 0 stays finite and continuous (no divide-by-zero).
    let sb0 = grain::grain_settings(&film, &GrainParams { blur: 0.0, clumping: 100.0, ..GrainParams::default() });
    let out = apply_grain(field, 6.0, &sb0, &curves, film.is_positive(), false, false);
    assert!(out.data.iter().all(|v| v.is_finite()));
}

#[test]
fn grain_amount_scales_rms_and_zero_turns_grain_off() {
    let film = load_film("kodak_portra_400");
    let curves = grain::grain_curves(&film);
    let field = flat_density(192, 192, [0.9, 0.9, 0.9]);
    let gpu = WgpuBackend::new();

    // amount = 0 switches grain_active off.
    let mut rt = RuntimeParams::default();
    rt.film_render.grain.amount = 0.0;
    assert!(!grain::grain_active(&rt));

    let run = |amount: f64| {
        let gp = GrainParams { amount, ..GrainParams::default() };
        let s = grain::grain_settings(&film, &gp);
        let c = apply_grain(field.clone(), 6.0, &s, &curves, film.is_positive(), false, false);
        let g = gpu.as_ref().map(|b| b.run_grain(&field, &gpu_params(&curves, &s, 6.0, film.is_positive(), false)));
        (c, g)
    };
    let (c05, g05) = run(0.5);
    let (c10, g10) = run(1.0);
    let (c15, g15) = run(1.5);

    let check = |label: &str, a05: &ImageBuf, a10: &ImageBuf, a15: &ImageBuf| {
        let (m05, s05) = mean_std(&interior_channel(a05, 0, 16));
        let (m10, s10) = mean_std(&interior_channel(a10, 0, 16));
        let (m15, s15) = mean_std(&interior_channel(a15, 0, 16));
        assert!((m05 - m10).abs() < 0.005 && (m15 - m10).abs() < 0.005, "{label}: mean shifted");
        assert!((s05 / s10 - 0.5).abs() < 0.06, "{label}: amount=0.5 ratio {:.3}", s05 / s10);
        assert!((s15 / s10 - 1.5).abs() < 0.08, "{label}: amount=1.5 ratio {:.3}", s15 / s10);
    };
    check("CPU", &c05, &c10, &c15);
    if let (Some(g05), Some(g10), Some(g15)) = (g05, g10, g15) {
        check("GPU", &g05, &g10, &g15);
    }
}

#[test]
fn sparkle_preserves_variance_correlates_neutral_specks_and_skews_bright_cpu_and_gpu() {
    let gpu = WgpuBackend::new();
    // Negative (bright = +density -> positive skewness) and positive slide (bright = -density -> negative skewness).
    for (stock, expected_sign) in [("kodak_portra_400", 1.0_f64), ("fujifilm_provia_100f", -1.0_f64)] {
        let film = load_film(stock);
        let curves = grain::grain_curves(&film);
        let field = flat_density(256, 256, [0.9, 0.9, 0.9]);
        // Turn blur/USM off to measure the raw post-dye-cloud variance & skewness cleanly.
        let base = GrainParams {
            blur: 0.0,
            mult_usm_amount: 0.0,
            ..GrainParams::default()
        };
        let s0 = grain::grain_settings(&film, &base);
        let s80 = grain::grain_settings(&film, &GrainParams { sparkle: 80.0, ..base });

        let c0 = apply_grain(field.clone(), 6.0, &s0, &curves, film.is_positive(), false, false);
        let c80 = apply_grain(field.clone(), 6.0, &s80, &curves, film.is_positive(), false, false);
        let g0 = gpu.as_ref().map(|b| b.run_grain(&field, &gpu_params(&curves, &s0, 6.0, film.is_positive(), false)));
        let g80 = gpu.as_ref().map(|b| b.run_grain(&field, &gpu_params(&curves, &s80, 6.0, film.is_positive(), false)));

        let check = |label: &str, out0: &ImageBuf, out80: &ImageBuf| {
            let r0 = interior_channel(out0, 0, 12);
            let r80 = interior_channel(out80, 0, 12);
            let g80_ch = interior_channel(out80, 1, 12);
            let (m0, std0) = mean_std(&r0);
            let (m80, std80) = mean_std(&r80);
            assert!((m80 - m0).abs() < 0.006, "{stock} {label}: sparkle shifted mean {m0} -> {m80}");
            assert!(
                (std80 / std0 - 1.0).abs() < 0.12,
                "{stock} {label}: sparkle changed RMS {std0} -> {std80} (ratio {:.3})",
                std80 / std0
            );
            // Shared across channels -> strong R/G correlation.
            let rg = corr(&r80, &g80_ch);
            assert!(rg > 0.70, "{stock} {label}: expected shared sparkle R/G corr > 0.70, got {rg:.3}");
            // Skewness points toward brighter output (+ on negative, - on positive slide).
            let skew = r80.iter().map(|&v| ((v - m80) / std80).powi(3)).sum::<f64>() / r80.len() as f64;
            assert!(
                skew * expected_sign > 1.0,
                "{stock} {label}: expected skewness with sign {expected_sign}, got {skew:.3}"
            );
        };
        check("CPU", &c0, &c80);
        if let (Some(g0), Some(g80)) = (g0, g80) {
            check("GPU", &g0, &g80);
        }
    }
}

#[test]
fn presets_round_trip_luma_grain_and_clumping() {
    let data = root().join("data");
    let mut params = RuntimeParams::default();
    params.film_render.grain.amount = 1.35;
    params.film_render.grain.luma_grain = 55.0;
    params.film_render.grain.clumping = 40.0;
    params.film_render.grain.clump_range = 6.5;
    params.film_render.grain.sparkle = 30.0;

    let exported = presets::export("kodak_portra_400", "kodak_portra_endura", &params, None, None, &data).unwrap();
    let file: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(file["grain"]["amount"], 1.35);
    assert_eq!(file["grain"]["luma_grain"], 55.0);
    assert_eq!(file["grain"]["clumping"], 40.0);
    assert_eq!(file["grain"]["clump_range"], 6.5);
    assert_eq!(file["grain"]["sparkle"], 30.0);

    let imported = presets::import(&exported, &data).unwrap();
    assert_eq!(imported.params.film_render.grain.amount, 1.35);
    assert_eq!(imported.params.film_render.grain.luma_grain, 55.0);
    assert_eq!(imported.params.film_render.grain.clumping, 40.0);
    assert_eq!(imported.params.film_render.grain.clump_range, 6.5);
    assert_eq!(imported.params.film_render.grain.sparkle, 30.0);

    // Old presets lacking the new keys get Negs defaults.
    let legacy = presets::import(r#"{"grain": {"active": true}}"#, &data).unwrap();
    assert_eq!(legacy.params.film_render.grain.amount, 1.0);
    assert_eq!(legacy.params.film_render.grain.luma_grain, 0.0);
    assert_eq!(legacy.params.film_render.grain.clumping, 0.0);
    assert_eq!(legacy.params.film_render.grain.clump_range, 4.0);
    assert_eq!(legacy.params.film_render.grain.sparkle, 0.0);
}
