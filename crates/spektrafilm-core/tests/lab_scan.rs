//! Integration and parity tests for the direct lab-scanner pipeline
//! (`Frontier`, `Noritsu`, `Neutral`).

use std::path::PathBuf;
use std::sync::Arc;

use spektrafilm_core::lab_scan::look::{FilmKind, ScannerLook};
use spektrafilm_core::lab_scan::meter::LabMeter;
use spektrafilm_core::params::{LabAutoBalance, LabScannerModel, RuntimeParams};
use spektrafilm_core::pipeline::Pipeline;
use spektrafilm_core::profile::load_profile_by_name;
use spektrafilm_gpu::cpu_backend::CpuBackend;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::from_f64;

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data")
}

fn synthetic_ramp(w: u32, h: u32) -> ImageBuf {
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let fy = y as f64 / (h.max(1) - 1).max(1) as f64;
        for x in 0..w {
            let fx = x as f64 / (w.max(1) - 1).max(1) as f64;
            // Exposure ramp from -3 to +3 stops around 18% grey with mild colour variation by row.
            let stop = -3.0 + 6.0 * fx;
            let base = (0.18 * stop.exp2()).clamp(0.002, 0.99);
            let r = (base * (0.85 + 0.30 * fy)).clamp(0.001, 0.999);
            let g = base.clamp(0.001, 0.999);
            let b = (base * (1.15 - 0.30 * fy)).clamp(0.001, 0.999);
            data.push(from_f64(r));
            data.push(from_f64(g));
            data.push(from_f64(b));
        }
    }
    ImageBuf::from_data(w, h, data)
}

fn neutral_patch(w: u32, h: u32, linear_v: f64) -> ImageBuf {
    let v = from_f64(linear_v);
    ImageBuf::from_data(w, h, vec![v; (w * h * 3) as usize])
}

fn base_lab_params(scanner: LabScannerModel) -> RuntimeParams {
    let mut p = RuntimeParams::default();
    p.camera.auto_exposure = false;
    p.film_render.grain.active = false;
    p.film_render.glare.active = false;
    p.print_render.glare.active = false;
    p.scanner.unsharp_mask = [0.0, 0.0];
    p.io.input_cctf_decoding = false;
    p.io.output_cctf_encoding = false;
    p.io.output_gamut_compress.algorithm = "none".into();
    p.lab_scan.active = true;
    p.lab_scan.scanner = scanner;
    p.lab_scan.auto = LabAutoBalance::Off;
    p
}

#[test]
fn legacy_json_deserializes_with_lab_scan_inactive() {
    let p: RuntimeParams = serde_json::from_str("{}").expect("empty JSON parses");
    assert!(!p.lab_scan.active);
    assert_eq!(p.lab_scan.scanner, LabScannerModel::Frontier);
    assert_eq!(p.lab_scan.auto, LabAutoBalance::Off);
    assert!(p.lab_scan.keys.is_zero());
    assert!(!p.lab_scan.tuning.is_modified());
}

#[test]
fn midgrey_is_neutral_across_colour_negatives_and_scanners() {
    let dir = data_dir();
    let paper = load_profile_by_name(&dir, "kodak_portra_endura").unwrap();
    let stocks = [
        "kodak_portra_400",
        "kodak_gold_200",
        "kodak_ektar_100",
        "fujifilm_pro_400h",
        "fujifilm_c200",
        "kodak_vision3_250d",
        "cinestill_800t",
    ];
    let patch = neutral_patch(8, 8, 0.18);

    for stock in stocks {
        let film = load_profile_by_name(&dir, stock).unwrap();
        for scanner in LabScannerModel::ALL {
            let p = base_lab_params(scanner);
            let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), p, &dir)
                .unwrap()
                .with_lab_meter(Arc::new(LabMeter::identity()));
            let (out, _) = pipe.process_with_backend(patch.clone(), &CpuBackend);
            // Sample centre pixel (away from border).
            let i = (4 * 8 + 4) * 3;
            let rgb = [out.data[i] as f64, out.data[i + 1] as f64, out.data[i + 2] as f64];
            let spread = rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
            assert!(
                spread < 0.006,
                "{stock} on {scanner:?} midgrey not neutral: {rgb:?} (spread {spread:.5})"
            );
            for c in 0..3 {
                assert!(
                    (rgb[c] - 0.18).abs() < 0.015,
                    "{stock} on {scanner:?} midgrey drifted from 0.18: {rgb:?}"
                );
            }
        }
    }
}

#[test]
fn output_is_monotone_in_exposure_and_operator_keys_have_minilab_signs() {
    let dir = data_dir();
    let film = load_profile_by_name(&dir, "kodak_portra_400").unwrap();
    let paper = load_profile_by_name(&dir, "kodak_portra_endura").unwrap();

    // Monotonicity across -3..+3 stops.
    let mut prev_luma = -1.0f64;
    for stop in [-3, -2, -1, 0, 1, 2, 3] {
        let p = base_lab_params(LabScannerModel::Frontier);
        let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), p, &dir)
            .unwrap()
            .with_lab_meter(Arc::new(LabMeter::identity()));
        let lin = (0.18 * (stop as f64).exp2()).clamp(0.001, 0.999);
        let (out, _) = pipe.process_with_backend(neutral_patch(6, 6, lin), &CpuBackend);
        let i = (3 * 6 + 3) * 3;
        let luma = 0.2126 * out.data[i] as f64 + 0.7152 * out.data[i + 1] as f64 + 0.0722 * out.data[i + 2] as f64;
        assert!(luma > prev_luma, "non-monotone at stop {stop}: {luma} <= {prev_luma}");
        prev_luma = luma;
    }

    // Operator keys: +D darkens, +C adds cyan (reduces R relative to G/B),
    // +M adds magenta (reduces G), +Y adds yellow (reduces B).
    let eval = |c: f32, m: f32, y: f32, d: f32| {
        let mut p = base_lab_params(LabScannerModel::Neutral);
        p.lab_scan.keys.c = c;
        p.lab_scan.keys.m = m;
        p.lab_scan.keys.y = y;
        p.lab_scan.keys.d = d;
        let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), p, &dir)
            .unwrap()
            .with_lab_meter(Arc::new(LabMeter::identity()));
        let (out, _) = pipe.process_with_backend(neutral_patch(6, 6, 0.18), &CpuBackend);
        let i = (3 * 6 + 3) * 3;
        [out.data[i] as f64, out.data[i + 1] as f64, out.data[i + 2] as f64]
    };

    let base = eval(0.0, 0.0, 0.0, 0.0);
    let darker = eval(0.0, 0.0, 0.0, 3.0);
    let lighter = eval(0.0, 0.0, 0.0, -3.0);
    assert!(darker[1] < base[1] && lighter[1] > base[1], "+D must darken, -D lighten");

    let cyan = eval(4.0, 0.0, 0.0, 0.0);
    assert!(cyan[0] < base[0] && cyan[0] < cyan[1] && cyan[0] < cyan[2], "+C must reduce red (turn cyan): {cyan:?}");

    let magenta = eval(0.0, 4.0, 0.0, 0.0);
    assert!(magenta[1] < base[1] && magenta[1] < magenta[0] && magenta[1] < magenta[2], "+M must reduce green (turn magenta): {magenta:?}");

    let yellow = eval(0.0, 0.0, 4.0, 0.0);
    assert!(yellow[2] < base[2] && yellow[2] < yellow[0] && yellow[2] < yellow[1], "+Y must reduce blue (turn yellow): {yellow:?}");
}

#[test]
fn bw_and_slide_films_render_cleanly_in_lab_scan() {
    let dir = data_dir();
    let paper = load_profile_by_name(&dir, "kodak_portra_endura").unwrap();
    let ramp = synthetic_ramp(32, 24);

    for stock in ["kodak_trix", "fujifilm_provia_100f"] {
        let film = load_profile_by_name(&dir, stock).unwrap();
        for scanner in LabScannerModel::ALL {
            let mut p = base_lab_params(scanner);
            p.lab_scan.auto = LabAutoBalance::Density;
            let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), p, &dir).unwrap();
            let (out, _) = pipe.process_with_backend(ramp.clone(), &CpuBackend);
            assert!(out.data.iter().all(|v| v.is_finite()), "{stock} on {scanner:?} produced NaN/Inf");
            let mean: f64 = out.data.iter().map(|&v| v as f64).sum::<f64>() / out.data.len() as f64;
            assert!(
                (0.05..=0.85).contains(&mean),
                "{stock} on {scanner:?} mean out of range: {mean}"
            );
        }
    }
}

#[test]
fn gpu_and_cpu_lab_scan_match_within_tolerance_and_reuse_film_cache() {
    let gpu = spektrafilm_gpu::select_backend();
    if !gpu.is_gpu() {
        return;
    }

    let dir = data_dir();
    let paper = load_profile_by_name(&dir, "kodak_portra_endura").unwrap();
    let img = synthetic_ramp(64, 48);

    for (stock, scanner) in [
        ("kodak_portra_400", LabScannerModel::Frontier),
        ("kodak_gold_200", LabScannerModel::Noritsu),
        ("kodak_trix", LabScannerModel::Neutral),
        ("fujifilm_provia_100f", LabScannerModel::Frontier),
    ] {
        let film = load_profile_by_name(&dir, stock).unwrap();
        let mut p = base_lab_params(scanner);
        p.lab_scan.auto = LabAutoBalance::Color;
        p.lab_scan.keys.c = 2.0;
        p.lab_scan.keys.m = -1.0;
        p.lab_scan.keys.d = 1.0;
        p.lab_scan.contrast = 1.0;
        p.lab_scan.hypertone = Some(0.35);
        p.io.output_cctf_encoding = true;

        let pipe = Pipeline::new_with_spectral(film, paper.clone(), p, &dir).unwrap();
        let meter = Arc::new(pipe.meter_lab_scan(&img, 0.0));
        let pipe = pipe.with_lab_meter(meter);

        let (cpu_out, _) = pipe.process_with_backend(img.clone(), &CpuBackend);
        let (gpu_out, used) = pipe.process_with_backend(img.clone(), gpu.as_ref());
        assert_eq!(used, gpu.name(), "expected GPU backend for {stock}/{scanner:?}");

        let mut max_diff = 0.0f64;
        let mut worst = (0usize, 0.0f64, 0.0f64);
        let mut nonzero_gpu = 0usize;
        for (i, (&a, &b)) in cpu_out.data.iter().zip(gpu_out.data.iter()).enumerate() {
            if b != 0.0 {
                nonzero_gpu += 1;
            }
            let d = (a as f64 - b as f64).abs();
            if d > max_diff {
                max_diff = d;
                worst = (i, a as f64, b as f64);
            }
        }
        assert!(
            max_diff < 0.01,
            "{stock} on {scanner:?}: GPU vs CPU max diff {max_diff:.5} at idx={} (px={} ch={}) cpu={:.5} gpu={:.5} nonzero_gpu={}/{} px0=({:.4},{:.4},{:.4}) vs ({:.4},{:.4},{:.4})",
            worst.0, worst.0 / 3, worst.0 % 3, worst.1, worst.2, nonzero_gpu, gpu_out.data.len(),
            cpu_out.data[0], cpu_out.data[1], cpu_out.data[2],
            gpu_out.data[0], gpu_out.data[1], gpu_out.data[2],
        );
    }

    // Verify film-side cache hit when switching scanner or tapping keys.
    let film = load_profile_by_name(&dir, "kodak_portra_400").unwrap();
    let mut p1 = base_lab_params(LabScannerModel::Frontier);
    p1.io.output_cctf_encoding = true;
    let pipe1 = Pipeline::new_with_spectral(film.clone(), paper.clone(), p1.clone(), &dir)
        .unwrap()
        .with_film_cache(0, 12345);
    let _ = pipe1.process_resident_borrowed(&img, gpu.as_ref());

    let mut p2 = p1;
    p2.lab_scan.scanner = LabScannerModel::Noritsu;
    p2.lab_scan.keys.d = 2.0;
    let pipe2 = Pipeline::new_with_spectral(film, paper, p2, &dir)
        .unwrap()
        .with_film_cache(0, 12345);
    let out2 = pipe2.process_resident_borrowed(&img, gpu.as_ref());
    assert!(out2.is_some(), "second render with changed scanner/keys should succeed on GPU");
}

#[test]
fn tiled_lab_scan_with_hypertone_matches_whole_frame() {
    let dir = data_dir();
    let film = load_profile_by_name(&dir, "kodak_gold_200").unwrap();
    let paper = load_profile_by_name(&dir, "kodak_portra_endura").unwrap();
    let img = synthetic_ramp(64, 48);

    let mut p = base_lab_params(LabScannerModel::Frontier);
    p.lab_scan.auto = LabAutoBalance::Density;
    p.lab_scan.hypertone = Some(0.5);
    p.film_render.halation.active = false;
    p.film_render.dir_couplers.active = false;
    p.io.output_cctf_encoding = true;

    let pipe = Pipeline::new_with_spectral(film, paper, p, &dir).unwrap();
    let meter = Arc::new(pipe.meter_lab_scan(&img, 0.0));
    let whole_pipe = pipe.clone().with_lab_meter(Arc::clone(&meter));
    let (whole, _) = whole_pipe.process_with_backend(img.clone(), &CpuBackend);

    // Extract a sub-tile [16..48, 12..36] and render with tile origin.
    let (ox, oy, tw, th) = (16u32, 12u32, 32u32, 24u32);
    let mut tile_data = Vec::with_capacity((tw * th * 3) as usize);
    for y in oy..oy + th {
        let start = ((y * img.width + ox) * 3) as usize;
        tile_data.extend_from_slice(&img.data[start..start + (tw * 3) as usize]);
    }
    let tile_img = ImageBuf::from_data(tw, th, tile_data);
    let tile_pipe = pipe.with_lab_meter(meter).with_tile(img.width, img.height, ox, oy);
    let (tile_out, _) = tile_pipe.process_with_backend(tile_img, &CpuBackend);

    let mut max_diff = 0.0f64;
    for y in 0..th {
        for x in 0..tw {
            let ti = ((y * tw + x) * 3) as usize;
            let wi = (((y + oy) * img.width + (x + ox)) * 3) as usize;
            for c in 0..3 {
                max_diff = max_diff.max((tile_out.data[ti + c] as f64 - whole.data[wi + c] as f64).abs());
            }
        }
    }
    assert!(max_diff < 1e-6, "tiled vs whole lab scan with HyperTone drifted by {max_diff}");
}

#[test]
fn scanner_look_constants_differ_meaningfully() {
    let n = ScannerLook::base(LabScannerModel::Neutral, FilmKind::ColorNegative);
    let f = ScannerLook::base(LabScannerModel::Frontier, FilmKind::ColorNegative);
    let r = ScannerLook::base(LabScannerModel::Noritsu, FilmKind::ColorNegative);
    assert!(f.gamma > n.gamma && n.gamma > r.gamma);
    assert!(f.p_s < r.p_s, "Frontier has softer highlight shoulder than Noritsu");
    assert!(f.p_t > r.p_t, "Frontier has firmer shadow toe than Noritsu");
    assert!(f.hypertone > r.hypertone && r.hypertone > n.hypertone);
}

#[test]
fn lab_meter_does_not_overbrighten_smooth_sky_over_textured_ground_and_rescues_underexposure() {
    let (w, h) = (64u32, 64u32);
    let make_stops = |shift: f64| {
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                // Smooth bright sky (+1.3 stops) over textured dark ground (-2.0 / -0.8 stops).
                // Linear mean is ~0.43 (~+0.35 stops above mid-grey); the meter must not treat
                // this bright-sky scene as underexposed.
                let s = if y < h / 2 {
                    1.3 + shift
                } else if (x + y) % 2 == 0 {
                    -2.0 + shift
                } else {
                    -0.8 + shift
                };
                data.push(from_f64(s));
                data.push(from_f64(s));
                data.push(from_f64(s));
            }
        }
        ImageBuf::from_data(w, h, data)
    };

    let normal = LabMeter::from_stops_image(&make_stops(0.0), false);
    assert!(
        normal.density_stops > 0.0 && normal.density_stops < 0.8,
        "bright sky + dark textured ground should meter slightly above mid-grey, got {:.3}",
        normal.density_stops
    );
    assert_eq!(normal.effective_balance(LabAutoBalance::Off, false, false), [0.0; 3]);

    // Translation equivariance: shifting exposure by -2 stops shifts density_stops by -2 stops,
    // and effective_balance applies 75% partial correction.
    let under = LabMeter::from_stops_image(&make_stops(-2.0), false);
    assert!(
        ((under.density_stops - normal.density_stops) - (-2.0)).abs() < 1e-4,
        "meter must track -2 EV shift linearly: normal={:.4}, under={:.4}",
        normal.density_stops,
        under.density_stops
    );
    let bal = under.effective_balance(LabAutoBalance::Density, false, false);
    assert!(
        (bal[0] - 0.75 * under.density_stops).abs() < 1e-6,
        "expected 75% partial density correction, got {bal:?} for density_stops={:.4}",
        under.density_stops
    );
}

fn luma709(rgb: [f64; 3]) -> f64 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn oklab_chroma(rgb: [f64; 3]) -> f64 {
    let l = (0.4121764592 * rgb[0] + 0.5362739743 * rgb[1] + 0.0514403723 * rgb[2]).cbrt();
    let m = (0.2119091996 * rgb[0] + 0.6807178710 * rgb[1] + 0.1073998439 * rgb[2]).cbrt();
    let s = (0.0883448141 * rgb[0] + 0.2818539631 * rgb[1] + 0.6302808688 * rgb[2]).cbrt();
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    a.hypot(b)
}

#[test]
fn lab_scan_midtone_contrast_is_monotone_and_pins_midgrey() {
    for kind in [
        FilmKind::ColorNegative,
        FilmKind::BlackAndWhite { positive: false },
        FilmKind::BlackAndWhite { positive: true },
        FilmKind::Slide,
    ] {
        for scanner in [LabScannerModel::Neutral, LabScannerModel::Frontier, LabScannerModel::Noritsu] {
            for clicks in [-5.0f32, -2.0, 0.0, 2.0, 5.0] {
                let mut p = base_lab_params(scanner);
                p.lab_scan.midtone_contrast = clicks;
                let look = ScannerLook::resolve(&p.lab_scan, kind);

                // Mid-grey must stay pinned at 0.18 linear (within 33³ linear LUT
                // chord tolerance ~0.0005) and strictly neutral.
                let mid = look.apply([0.0; 3]);
                for c in 0..3 {
                    assert!(
                        (mid[c] - 0.18).abs() < 1e-3 || kind.is_bw(),
                        "mid-grey drifted on {scanner:?}/{kind:?} clicks={clicks}: {mid:?}"
                    );
                }
                if !kind.is_bw() {
                    assert!(
                        (mid[0] - mid[1]).abs() < 1e-5 && (mid[1] - mid[2]).abs() < 1e-5,
                        "mid-grey lost neutrality: {mid:?}"
                    );
                }

                // Strictly monotone across -6..+6 stops with no NaN/Inf.
                let mut prev = -1.0f64;
                for i in -24..=24 {
                    let s = i as f64 * 0.25;
                    let y = luma709(look.apply([s; 3]));
                    assert!(y.is_finite() && y > 0.0, "non-finite output at s={s}");
                    assert!(
                        y > prev,
                        "non-monotone at s={s} ({y:.6} <= {prev:.6}) for {scanner:?}/{kind:?} clicks={clicks}"
                    );
                    prev = y;
                }
            }
        }
    }

    // Positive midtone_contrast steepens slope at 0 stops vs negative midtone_contrast.
    let mut lo = base_lab_params(LabScannerModel::Neutral);
    lo.lab_scan.midtone_contrast = -3.0;
    let mut hi = base_lab_params(LabScannerModel::Neutral);
    hi.lab_scan.midtone_contrast = 3.0;
    let l_lo = ScannerLook::resolve(&lo.lab_scan, FilmKind::ColorNegative);
    let l_hi = ScannerLook::resolve(&hi.lab_scan, FilmKind::ColorNegative);
    let slope_lo = luma709(l_lo.apply([0.5; 3])) - luma709(l_lo.apply([-0.5; 3]));
    let slope_hi = luma709(l_hi.apply([0.5; 3])) - luma709(l_hi.apply([-0.5; 3]));
    assert!(slope_hi > slope_lo * 1.25, "midtone contrast should steepen midtone slope: {slope_hi:.4} vs {slope_lo:.4}");
}

#[test]
fn lab_scan_subtractive_saturation_deepens_and_desaturation_preserves_luminance() {
    let mut p_base = base_lab_params(LabScannerModel::Neutral);
    p_base.lab_scan.tuning.saturation = Some(1.0);
    let base_look = ScannerLook::resolve(&p_base.lab_scan, FilmKind::ColorNegative);

    let mut p_sat = p_base.clone();
    p_sat.lab_scan.tuning.saturation = Some(1.5);
    let sat_look = ScannerLook::resolve(&p_sat.lab_scan, FilmKind::ColorNegative);

    // Above 1.0: subtractive saturation increases chroma while deepening (lowering) luminance.
    for patch in [[0.8, -0.4, -0.5], [-0.4, 0.7, -0.5], [-0.5, -0.2, 0.9]] {
        let y0 = base_look.apply(patch);
        let y1 = sat_look.apply(patch);
        assert!(
            oklab_chroma(y1) > oklab_chroma(y0) * 1.15,
            "subtractive sat should increase chroma: {:.4} -> {:.4}",
            oklab_chroma(y0),
            oklab_chroma(y1)
        );
        assert!(
            luma709(y1) < luma709(y0),
            "subtractive sat should deepen (lower) luminance: {:.4} -> {:.4}",
            luma709(y0),
            luma709(y1)
        );
    }

    // Below 1.0 (0.5 and 0.0): linear Rec.709 desaturation preserves true luminance on vivid primaries!
    let vivid_inputs = [
        [-2.5, 1.5, -2.5],  // vivid green
        [1.6, 1.4, -2.5],   // bright yellow
        [1.5, -2.5, -2.5],  // vivid red
    ];
    for sat in [0.5f32, 0.0] {
        let mut p_desat = p_base.clone();
        p_desat.lab_scan.tuning.saturation = Some(sat);
        let desat_look = ScannerLook::resolve(&p_desat.lab_scan, FilmKind::ColorNegative);
        for patch in vivid_inputs {
            let y0 = base_look.apply(patch);
            let y1 = desat_look.apply(patch);
            assert!(
                (luma709(y1) - luma709(y0)).abs() < 1e-3,
                "desaturation (sat={sat}) collapsed luminance on {patch:?}: {:.5} -> {:.5}",
                luma709(y0),
                luma709(y1)
            );
            if sat == 0.0 {
                assert!(
                    (y1[0] - y1[1]).abs() < 1e-5 && (y1[1] - y1[2]).abs() < 1e-5,
                    "sat=0.0 must be strictly neutral, got {y1:?}"
                );
            }
        }
    }
}

#[test]
fn lab_scan_saturation_damping_skin_and_blue_protection() {
    let mut p_un = base_lab_params(LabScannerModel::Neutral);
    p_un.lab_scan.tuning.saturation = Some(1.0);
    let look_1 = ScannerLook::resolve(&p_un.lab_scan, FilmKind::ColorNegative);

    let mut p_boost = p_un.clone();
    p_boost.lab_scan.tuning.saturation = Some(1.45);
    let look_boost = ScannerLook::resolve(&p_boost.lab_scan, FilmKind::ColorNegative);

    // 1. Saturation damping: muted colour receives strictly larger % chroma boost than vivid colour,
    //    and vivid colour never drops below 1.0x base chroma.
    let mut p_damp = p_boost.clone();
    p_damp.lab_scan.tuning.sat_damping = Some(0.8);
    let look_damp = ScannerLook::resolve(&p_damp.lab_scan, FilmKind::ColorNegative);

    let muted = [0.20, 0.0, -0.18];
    let vivid = [1.30, -0.1, -1.40];
    let muted_ratio = oklab_chroma(look_damp.apply(muted)) / oklab_chroma(look_1.apply(muted));
    let vivid_ratio = oklab_chroma(look_damp.apply(vivid)) / oklab_chroma(look_1.apply(vivid));
    assert!(
        muted_ratio > vivid_ratio && vivid_ratio >= 1.0,
        "damping should favour muted ({muted_ratio:.3}x) over vivid ({vivid_ratio:.3}x >= 1.0)"
    );

    // 2. Skin protection: curbs moderate skin tone while letting foliage and vivid red boost.
    let mut p_skin = p_boost.clone();
    p_skin.lab_scan.tuning.skin_protect = Some(1.0);
    let look_skin = ScannerLook::resolve(&p_skin.lab_scan, FilmKind::ColorNegative);

    let skin = [0.75, 0.30, -0.05];      // warm medium skin (~50° Oklab, moderate chroma)
    let foliage = [-0.45, 0.35, -0.55];  // green foliage (~140° Oklab)
    let vivid_red = [1.4, -1.2, -1.4];   // vivid red (high chroma above skin window)

    let skin_gain_un = oklab_chroma(look_boost.apply(skin)) - oklab_chroma(look_1.apply(skin));
    let skin_gain_pr = oklab_chroma(look_skin.apply(skin)) - oklab_chroma(look_1.apply(skin));
    let fol_gain_un = oklab_chroma(look_boost.apply(foliage)) - oklab_chroma(look_1.apply(foliage));
    let fol_gain_pr = oklab_chroma(look_skin.apply(foliage)) - oklab_chroma(look_1.apply(foliage));
    let red_gain_un = oklab_chroma(look_boost.apply(vivid_red)) - oklab_chroma(look_1.apply(vivid_red));
    let red_gain_pr = oklab_chroma(look_skin.apply(vivid_red)) - oklab_chroma(look_1.apply(vivid_red));
    assert!(
        skin_gain_pr < 0.25 * skin_gain_un,
        "skin protection should strongly curb skin gain: {skin_gain_pr:.4} vs {skin_gain_un:.4}"
    );
    assert!(
        fol_gain_pr > 0.90 * fol_gain_un && red_gain_pr > 0.85 * red_gain_un,
        "skin protection must not dampen foliage ({fol_gain_pr:.4}/{fol_gain_un:.4}) or vivid red ({red_gain_pr:.4}/{red_gain_un:.4})"
    );

    // 3. Blue protection: curbs cobalt/sky blue while keeping foliage boosted & no negative channels.
    let mut p_blue = p_boost.clone();
    p_blue.lab_scan.tuning.blue_protect = Some(1.0);
    let look_blue = ScannerLook::resolve(&p_blue.lab_scan, FilmKind::ColorNegative);

    let blue = [-0.60, -0.10, 0.90];
    let blue_gain_un = oklab_chroma(look_boost.apply(blue)) - oklab_chroma(look_1.apply(blue));
    let blue_gain_pr = oklab_chroma(look_blue.apply(blue)) - oklab_chroma(look_1.apply(blue));
    let blue_out = look_blue.apply(blue);
    assert!(
        blue_gain_pr < 0.20 * blue_gain_un,
        "blue protection should strongly curb blue gain: {blue_gain_pr:.4} vs {blue_gain_un:.4}"
    );
    assert!(blue_out.iter().all(|&v| v > 0.0), "blue output must stay strictly positive: {blue_out:?}");
}

#[test]
fn lab_scan_tone_end_drain_is_independent_of_black_floor_and_preserves_midtones() {
    for black in [0.0002f32, 0.001, 0.0045, 0.04] {
        let mut p_off = base_lab_params(LabScannerModel::Neutral);
        p_off.lab_scan.tuning.black = Some(black);
        let look_off = ScannerLook::resolve(&p_off.lab_scan, FilmKind::ColorNegative);

        let mut p_on = p_off.clone();
        p_on.lab_scan.tuning.highlight_desat = Some(0.8);
        p_on.lab_scan.tuning.shadow_desat = Some(0.8);
        let look_on = ScannerLook::resolve(&p_on.lab_scan, FilmKind::ColorNegative);

        // Midtones (0 EV) and normal bright skin (+0.5 EV) must have exact zero highlight drain!
        for mid_patch in [[0.3, 0.0, -0.3], [0.7, 0.45, 0.2]] {
            let y0 = look_off.apply(mid_patch);
            let y1 = look_on.apply(mid_patch);
            if black <= 0.005 {
                for c in 0..3 {
                    assert!(
                        (y1[c] - y0[c]).abs() < 1e-6,
                        "mid/skin patch leaked into tone drain at black={black}: {y0:?} vs {y1:?}"
                    );
                }
            }
        }

        // Near-white highlight (+3.0 EV tinted) loses >50% chroma while preserving luminance.
        let hot = [3.4, 2.9, 2.5];
        let h0 = look_off.apply(hot);
        let h1 = look_on.apply(hot);
        assert!(
            oklab_chroma(h1) < 0.5 * oklab_chroma(h0),
            "highlight drain too weak at black={black}: {:.4} -> {:.4}",
            oklab_chroma(h0),
            oklab_chroma(h1)
        );
        assert!(
            (luma709(h1) - luma709(h0)).abs() < 1e-3,
            "highlight drain must preserve luminance: {:.5} vs {:.5}",
            luma709(h0),
            luma709(h1)
        );

        // Deep shadow (-4.5 EV tinted) loses substantial chroma when black floor allows
        // shadows below -3 EV, while always preserving Rec.709 luminance.
        let deep = [-4.0, -4.5, -5.0];
        let s0 = look_off.apply(deep);
        let s1 = look_on.apply(deep);
        if black <= 0.005 {
            assert!(
                oklab_chroma(s1) < 0.70 * oklab_chroma(s0),
                "shadow drain too weak at black={black}: {:.4} -> {:.4}",
                oklab_chroma(s0),
                oklab_chroma(s1)
            );
        }
        assert!(
            (luma709(s1) - luma709(s0)).abs() < 1e-3,
            "shadow drain must preserve luminance: {:.5} vs {:.5}",
            luma709(s0),
            luma709(s1)
        );
    }
}

#[test]
fn lab_scan_three_zone_timing_isolates_zones_and_sat_in_film_does_not_amplify_tints() {
    let base = base_lab_params(LabScannerModel::Neutral);
    let look_0 = ScannerLook::resolve(&base.lab_scan, FilmKind::ColorNegative);

    // Shadow tint affects -2.5 stops, leaves 0.0 and +2.5 stops untouched.
    let mut p_sh = base.clone();
    p_sh.lab_scan.tuning.shadow_tint = Some([0.15, 0.0, -0.15]);
    let look_sh = ScannerLook::resolve(&p_sh.lab_scan, FilmKind::ColorNegative);
    assert!((look_sh.apply([0.0; 3])[0] - look_0.apply([0.0; 3])[0]).abs() < 1e-6);
    assert!((look_sh.apply([2.5; 3])[0] - look_0.apply([2.5; 3])[0]).abs() < 1e-6);
    assert!(look_sh.apply([-2.5; 3])[0] > look_sh.apply([-2.5; 3])[2]);

    // Highlight tint affects +2.5 stops, leaves 0.0 and -2.5 stops untouched.
    let mut p_hl = base.clone();
    p_hl.lab_scan.tuning.highlight_tint = Some([0.15, 0.0, -0.15]);
    let look_hl = ScannerLook::resolve(&p_hl.lab_scan, FilmKind::ColorNegative);
    assert!((look_hl.apply([0.0; 3])[0] - look_0.apply([0.0; 3])[0]).abs() < 1e-6);
    assert!((look_hl.apply([-2.5; 3])[0] - look_0.apply([-2.5; 3])[0]).abs() < 1e-6);
    assert!(look_hl.apply([2.5; 3])[0] > look_hl.apply([2.5; 3])[2]);

    // Midtone tint shifts 0.0 stops and tapers to exact 0 at -2.5 and +2.5 stops.
    let mut p_mid = base.clone();
    p_mid.lab_scan.tuning.midtone_tint = Some([0.15, 0.0, -0.15]);
    let look_mid = ScannerLook::resolve(&p_mid.lab_scan, FilmKind::ColorNegative);
    assert!(look_mid.apply([0.0; 3])[0] > look_mid.apply([0.0; 3])[2]);
    assert!((look_mid.apply([-2.5; 3])[0] - look_0.apply([-2.5; 3])[0]).abs() < 1e-6);
    assert!((look_mid.apply([2.5; 3])[0] - look_0.apply([2.5; 3])[0]).abs() < 1e-6);

    // sat_in_film must NOT amplify split-toning tints on a neutral grey ramp!
    let mut p_sif_1 = p_hl.clone();
    p_sif_1.lab_scan.tuning.sat_in_film = Some(true);
    p_sif_1.lab_scan.tuning.saturation = Some(1.0);
    let mut p_sif_hi = p_sif_1.clone();
    p_sif_hi.lab_scan.tuning.saturation = Some(1.6);
    let y_1 = ScannerLook::resolve(&p_sif_1.lab_scan, FilmKind::ColorNegative).apply([2.0; 3]);
    let y_hi = ScannerLook::resolve(&p_sif_hi.lab_scan, FilmKind::ColorNegative).apply([2.0; 3]);
    for c in 0..3 {
        assert!(
            (y_hi[c] - y_1[c]).abs() < 1e-6,
            "sat_in_film amplified highlight tint on neutral grey: {y_1:?} vs {y_hi:?}"
        );
    }
}

#[test]
fn lab_scan_gpu_cpu_parity_stress_edges_and_all_controls() {
    let gpu = spektrafilm_gpu::select_backend();
    if !gpu.is_gpu() {
        return;
    }

    // Build a 64x32 stress image covering every edge case:
    // pure black/white, exact neutral greys (a=b=0 WGSL atan2 guard!), deep shadows,
    // bright highlights, skin tones, blue sky, red wrapping 0/360 deg, vivid primaries.
    let (w, h) = (64u32, 32u32);
    let edge_colors: &[[f64; 3]] = &[
        [0.0, 0.0, 0.0],
        [0.001, 0.001, 0.001],
        [0.04, 0.04, 0.04],
        [0.18, 0.18, 0.18],
        [0.50, 0.50, 0.50],
        [0.95, 0.95, 0.95],
        [0.45, 0.28, 0.19], // medium skin
        [0.14, 0.08, 0.05], // dark skin
        [0.72, 0.58, 0.48], // light skin
        [0.06, 0.16, 0.65], // cobalt blue
        [0.25, 0.48, 0.88], // sky blue
        [0.65, 0.06, 0.10], // crimson near 0/360 deg
        [0.80, 0.12, 0.05], // red-orange
        [0.04, 0.60, 0.08], // vivid green
        [0.82, 0.76, 0.04], // bright yellow
        [0.60, 0.08, 0.55], // magenta
    ];
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let c = edge_colors[((y as usize) * 3 + (x as usize / 4)) % edge_colors.len()];
            let scale = if y < 16 { 1.0 } else { (0.25 + 1.5 * (x as f64 / (w - 1) as f64)).clamp(0.05, 1.5) };
            for ch in 0..3 {
                data.push(from_f64((c[ch] * scale).clamp(0.0, 1.0)));
            }
        }
    }
    let img = ImageBuf::from_data(w, h, data);

    let dir = data_dir();
    let film = load_profile_by_name(&dir, "kodak_portra_400").unwrap();
    let paper = load_profile_by_name(&dir, "kodak_portra_endura").unwrap();

    for (label, sat, sat_in_film, space, gamut) in [
        ("frontier_all_controls_srgb", 1.4, true, "sRGB", "oklch"),
        ("frontier_post_curve_p3", 1.35, false, "Display P3", "oklch"),
        ("desat_linear_luma", 0.30, false, "sRGB", "none"),
    ] {
        let mut p = base_lab_params(LabScannerModel::Frontier);
        p.lab_scan.midtone_contrast = 2.0;
        p.lab_scan.contrast = 1.0;
        p.lab_scan.hypertone = Some(0.4);
        p.lab_scan.tuning.saturation = Some(sat);
        p.lab_scan.tuning.sat_damping = Some(0.6);
        p.lab_scan.tuning.skin_protect = Some(0.75);
        p.lab_scan.tuning.blue_protect = Some(0.75);
        p.lab_scan.tuning.shadow_desat = Some(0.5);
        p.lab_scan.tuning.highlight_desat = Some(0.4);
        p.lab_scan.tuning.sat_in_film = Some(sat_in_film);
        p.lab_scan.tuning.shadow_tint = Some([-0.06, 0.01, 0.05]);
        p.lab_scan.tuning.midtone_tint = Some([0.02, -0.01, -0.01]);
        p.lab_scan.tuning.highlight_tint = Some([0.04, 0.01, -0.05]);
        p.io.output_color_space = space.into();
        p.io.output_gamut_compress.algorithm = gamut.into();
        p.io.output_cctf_encoding = true;

        let pipe = Pipeline::new_with_spectral(film.clone(), paper.clone(), p, &dir).unwrap();
        let meter = Arc::new(pipe.meter_lab_scan(&img, 0.0));
        let pipe = pipe.with_lab_meter(meter);

        let (cpu_out, _) = pipe.process_with_backend(img.clone(), &CpuBackend);
        let (gpu_out, used) = pipe.process_with_backend(img.clone(), gpu.as_ref());
        assert_eq!(used, gpu.name());

        let mut max_diff = 0.0f64;
        let mut sum_diff = 0.0f64;
        for (&a, &b) in cpu_out.data.iter().zip(gpu_out.data.iter()) {
            assert!(a.is_finite() && b.is_finite(), "{label}: non-finite output");
            let d = (a as f64 - b as f64).abs();
            max_diff = max_diff.max(d);
            sum_diff += d;
        }
        let mean_diff = sum_diff / cpu_out.data.len() as f64;
        assert!(
            max_diff < 1.5e-3 && mean_diff < 2e-4,
            "{label}: GPU vs CPU parity failed: max={max_diff:.6}, mean={mean_diff:.6}"
        );
    }
}

#[test]
fn lab_scan_high_iso_grain_with_skin_and_blue_protection_has_no_speckle_inflation() {
    let dir = data_dir();
    let film = load_profile_by_name(&dir, "kodak_vision3_500t").unwrap();
    let paper = load_profile_by_name(&dir, "kodak_portra_endura").unwrap();
    // 512x128 on 35mm (~70 um/px) produces realistic visible Vision3 500T grain.
    let (w, h) = (512u32, 128u32);
    // Left half skin tone, right half sky blue.
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for _y in 0..h {
        for x in 0..w {
            let rgb = if x < w / 2 { [0.42, 0.26, 0.17] } else { [0.16, 0.34, 0.72] };
            for c in rgb {
                data.push(from_f64(c));
            }
        }
    }
    let img = ImageBuf::from_data(w, h, data);

    // Measure BOTH luminance CV and Oklab (a, b) chroma std so per-pixel hue
    // masks cannot secretly inflate chroma speckle on grainy high-ISO film.
    let grain_stats = |buf: &ImageBuf, x0: usize, x1: usize| {
        let mut lums = Vec::new();
        let mut ok_a = Vec::new();
        let mut ok_b = Vec::new();
        for y in 8..(h as usize - 8) {
            for x in x0..x1 {
                let i = (y * w as usize + x) * 3;
                let rgb = [buf.data[i] as f64, buf.data[i + 1] as f64, buf.data[i + 2] as f64];
                lums.push(luma709(rgb));
                let l = (0.4121764592 * rgb[0] + 0.5362739743 * rgb[1] + 0.0514403723 * rgb[2]).cbrt();
                let m = (0.2119091996 * rgb[0] + 0.6807178710 * rgb[1] + 0.1073998439 * rgb[2]).cbrt();
                let s = (0.0883448141 * rgb[0] + 0.2818539631 * rgb[1] + 0.6302808688 * rgb[2]).cbrt();
                ok_a.push(1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s);
                ok_b.push(0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s);
            }
        }
        let n = lums.len() as f64;
        let mean_l = (lums.iter().sum::<f64>() / n).max(1e-6);
        let cv_l = (lums.iter().map(|v| (v - mean_l).powi(2)).sum::<f64>() / n).sqrt() / mean_l;
        let mean_a = ok_a.iter().sum::<f64>() / n;
        let mean_b = ok_b.iter().sum::<f64>() / n;
        let chroma_std = (ok_a
            .iter()
            .zip(&ok_b)
            .map(|(a, b)| (a - mean_a).powi(2) + (b - mean_b).powi(2))
            .sum::<f64>()
            / n)
            .sqrt();
        (cv_l, chroma_std)
    };

    let mut p_un = base_lab_params(LabScannerModel::Frontier);
    p_un.film_render.grain.active = true;
    p_un.lab_scan.tuning.saturation = Some(1.30);
    p_un.lab_scan.tuning.skin_protect = Some(0.0);
    p_un.lab_scan.tuning.blue_protect = Some(0.0);
    let mut p_pr = p_un.clone();
    p_pr.lab_scan.tuning.skin_protect = Some(0.8);
    p_pr.lab_scan.tuning.blue_protect = Some(0.8);

    let (un_out, _) = Pipeline::new_with_spectral(film.clone(), paper.clone(), p_un, &dir)
        .unwrap()
        .process_with_backend(img.clone(), &CpuBackend);
    let (pr_out, _) = Pipeline::new_with_spectral(film, paper, p_pr, &dir)
        .unwrap()
        .process_with_backend(img, &CpuBackend);

    let (cv_skin_un, ch_skin_un) = grain_stats(&un_out, 16, 240);
    let (cv_skin_pr, ch_skin_pr) = grain_stats(&pr_out, 16, 240);
    let (cv_blue_un, ch_blue_un) = grain_stats(&un_out, 272, 496);
    let (cv_blue_pr, ch_blue_pr) = grain_stats(&pr_out, 272, 496);
    assert!(
        cv_skin_un > 0.005 && cv_blue_un > 0.005,
        "test should have visible grain: skin={cv_skin_un:.5}, blue={cv_blue_un:.5}"
    );
    assert!(
        cv_skin_pr <= cv_skin_un * 1.10 && cv_blue_pr <= cv_blue_un * 1.10,
        "protection should not inflate luma grain speckle: skin {cv_skin_un:.5}->{cv_skin_pr:.5}, blue {cv_blue_un:.5}->{cv_blue_pr:.5}"
    );
    assert!(
        ch_skin_pr <= ch_skin_un * 1.10 && ch_blue_pr <= ch_blue_un * 1.10,
        "protection should not inflate Oklab chroma speckle: skin {ch_skin_un:.5}->{ch_skin_pr:.5}, blue {ch_blue_un:.5}->{ch_blue_pr:.5}"
    );
}

#[test]
fn lab_scan_sat_in_film_rolls_off_highlights_into_pastels() {
    let make = |sat: f32, sat_in_film: bool| {
        let mut p = base_lab_params(LabScannerModel::Frontier);
        p.lab_scan.tuning.saturation = Some(sat);
        p.lab_scan.tuning.sat_in_film = Some(sat_in_film);
        p.lab_scan.tuning.shadow_tint = Some([0.0; 3]);
        p.lab_scan.tuning.midtone_tint = Some([0.0; 3]);
        p.lab_scan.tuning.highlight_tint = Some([0.0; 3]);
        ScannerLook::resolve(&p.lab_scan, FilmKind::ColorNegative)
    };

    let look_base = make(1.0, false);
    let look_post = make(1.35, false);
    let look_film = make(1.35, true);

    // Across bright highlights climbing onto the shoulder, sat_in_film must
    // yield strictly less chroma than post-curve saturation (pastel roll-off),
    // while staying at or above the unsaturated base and strictly subtractive.
    let mut prev_excess_ratio = f64::INFINITY;
    for level in [1.0, 2.0, 3.0, 4.0] {
        let patches = [
            [level + 0.6, level, level],
            [level, level + 0.6, level],
            [level, level, level + 0.6],
            [level + 0.5, level + 0.25, level],
        ];
        let mut level_ratio_sum = 0.0;
        for patch in patches {
            let y_base = look_base.apply(patch);
            let y_post = look_post.apply(patch);
            let y_film = look_film.apply(patch);
            let c_base = oklab_chroma(y_base);
            let c_post = oklab_chroma(y_post);
            let c_film = oklab_chroma(y_film);
            assert!(
                c_film > c_base && c_film < c_post,
                "highlight {patch:?} should roll off between base ({c_base:.5}) and post-curve ({c_post:.5}), got {c_film:.5}"
            );
            assert!(
                luma709(y_film) <= luma709(y_base) + 1e-9,
                "sat_in_film must stay subtractive on {patch:?}: {:.5} vs {:.5}",
                luma709(y_film),
                luma709(y_base)
            );
            level_ratio_sum += (c_film - c_base) / (c_post - c_base);
        }
        let mean_ratio = level_ratio_sum / patches.len() as f64;
        assert!(
            mean_ratio < prev_excess_ratio,
            "highlight saturation taper must decrease with exposure: level={level}, ratio={mean_ratio:.3} vs prev={prev_excess_ratio:.3}"
        );
        prev_excess_ratio = mean_ratio;
    }

    // In shadows (s_max <= 0, untinted), sat_in_film matches post-curve deepening.
    for shadow in [[-1.0, -1.6, -1.8], [-1.8, -1.1, -1.7], [-1.6, -1.5, -0.9]] {
        let y_post = look_post.apply(shadow);
        let y_film = look_film.apply(shadow);
        for c in 0..3 {
            assert!(
                (y_film[c] - y_post[c]).abs() < 1e-9,
                "untinted shadow {shadow:?} should match post-curve: {y_film:?} vs {y_post:?}"
            );
        }
    }
}

#[test]
fn frontier_color_lut_preserves_neutral_grey_axis_and_turns_red_and_green_hues() {
    use spektrafilm_core::lab_scan::frontier_lut::FrontierColorLut;

    let lut = FrontierColorLut::global();
    // 1. Grey axis neutrality and luminance Y(LUT(d, d, d)) = 10^-d across 0..=3.6 D.
    let mut prev_y = f64::INFINITY;
    for i in 0..=36 {
        let d = i as f64 * 0.1;
        let rgb = lut.lookup([d, d, d]);
        let spread = rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
        assert!(spread < 1e-5, "Frontier LUT grey axis not neutral at D={d:.1}: {rgb:?}");
        let y = luma709(rgb);
        let expected = 10f64.powf(-d);
        let log_err = (y.max(1e-12).log10() - expected.log10()).abs();
        assert!(
            log_err < 5e-3,
            "Frontier LUT luminance drifted at D={d:.1}: got {y:.6}, expected {expected:.6}"
        );
        assert!(y < prev_y, "Frontier LUT non-monotone past D={d:.1}: {y} >= {prev_y}");
        prev_y = y;
    }

    // 2. Frontier ScannerLook keeps neutral greys neutral across -6..+6 stops even with low black floor.
    let mut p = base_lab_params(LabScannerModel::Frontier);
    p.lab_scan.tuning.black = Some(0.0002);
    let look_low_black = ScannerLook::resolve(&p.lab_scan, FilmKind::ColorNegative);
    let mut prev = -1.0;
    for i in -24..=24 {
        let s = i as f64 * 0.25;
        let rgb = look_low_black.apply([s; 3]);
        let spread = rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
        assert!(spread < 1e-4, "Frontier grey lost neutrality at s={s}: {rgb:?}");
        let y = luma709(rgb);
        assert!(y > prev, "Frontier non-monotone at s={s} with black=0.0002: {y} <= {prev}");
        prev = y;
    }

    // 3. Signature Frontier 350/370 hue turns vs achromatic baseline (same tone curve, no colour LUT):
    //    warm red/skin shifts counter-clockwise (higher Oklab hue, toward golden-orange),
    //    and yellow-green foliage shifts counter-clockwise (higher Oklab hue, toward emerald).
    let oklab_hue_deg = |rgb: [f64; 3]| {
        let l = (0.4121764592 * rgb[0] + 0.5362739743 * rgb[1] + 0.0514403723 * rgb[2]).cbrt();
        let m = (0.2119091996 * rgb[0] + 0.6807178710 * rgb[1] + 0.1073998439 * rgb[2]).cbrt();
        let s = (0.0883448141 * rgb[0] + 0.2818539631 * rgb[1] + 0.6302808688 * rgb[2]).cbrt();
        let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
        let b = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
        b.atan2(a).to_degrees().rem_euclid(360.0)
    };
    let frontier = ScannerLook::base(LabScannerModel::Frontier, FilmKind::ColorNegative);
    let mut flat_ref = frontier;
    flat_ref.color_lut = spektrafilm_core::lab_scan::look::ScannerColorLut::None;

    let red_skin = [0.6, 0.0, -0.5];
    let dh_red = (oklab_hue_deg(frontier.apply(red_skin)) - oklab_hue_deg(flat_ref.apply(red_skin)) + 540.0)
        .rem_euclid(360.0)
        - 180.0;
    assert!(
        dh_red > 5.0 && dh_red < 25.0,
        "Frontier should turn warm red/skin counter-clockwise toward golden-orange, got {dh_red:+.2}°"
    );

    let green = [-0.4, 0.5, -0.5];
    let dh_green = (oklab_hue_deg(frontier.apply(green)) - oklab_hue_deg(flat_ref.apply(green)) + 540.0)
        .rem_euclid(360.0)
        - 180.0;
    assert!(
        dh_green > 5.0 && dh_green < 25.0,
        "Frontier should turn foliage green counter-clockwise toward emerald, got {dh_green:+.2}°"
    );
}
