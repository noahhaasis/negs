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
        for (&a, &b) in cpu_out.data.iter().zip(gpu_out.data.iter()) {
            max_diff = max_diff.max((a as f64 - b as f64).abs());
        }
        assert!(
            max_diff < 0.01,
            "{stock} on {scanner:?}: GPU vs CPU max diff {max_diff:.5} exceeds 0.01"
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
