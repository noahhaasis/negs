//! Dodge and burn (`spektrafilm_core::dodge_burn`): a mask at full strength
//! is the print exposed that much longer, the preflash isn't dodged, a scan
//! with no paper changes by the same stops, the GPU agrees with the CPU, and
//! a tile gets what the whole photograph has there.

use spektrafilm_core::{
    dodge_burn::{Acts, Adjustment, DodgeBurn},
    params::RuntimeParams,
    pipeline::Pipeline,
    profile,
};
use spektrafilm_gpu::{ComputeBackend, cpu_backend::CpuBackend, wgpu_backend::WgpuBackend};
use spektrafilm_math::{
    image::ImageBuf,
    light_mask::{Shape, Stroke},
    precision::from_f64,
};
use std::path::Path;

fn data() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")
}

fn pipeline(film: &str, paper: &str, params: RuntimeParams) -> Pipeline {
    let data = data();
    Pipeline::new_with_spectral(
        profile::load_profile_by_name(&data, film).unwrap(),
        profile::load_profile_by_name(&data, paper).unwrap(),
        params,
        &data,
    )
    .unwrap()
}

/// Deep shadow to past white, with some colour.
fn image(w: u32, h: u32) -> ImageBuf {
    let data = (0..w * h)
        .flat_map(|i| {
            let (x, y) = ((i % w) as f64 / (w - 1) as f64, (i / w) as f64 / (h - 1) as f64);
            let level = 0.003 + 1.2 * x * x;
            [level * (0.3 + 0.7 * y), level * (1.0 - 0.6 * y), level * (0.2 + 0.8 * (1.0 - x) * y)]
        })
        .map(from_f64)
        .collect();
    ImageBuf::from_data(w, h, data)
}

/// Nothing spatial or random, so pixels can be compared one by one.
fn plain() -> RuntimeParams {
    let mut p = RuntimeParams::default();
    p.camera.auto_exposure = false;
    p.film_render.grain.active = false;
    p.film_render.glare.active = false;
    p.print_render.glare.active = false;
    p.film_render.halation.active = false;
    p.film_render.dir_couplers.active = false;
    p.scanner.unsharp_mask = [0.0, 0.0];
    p.scanner.lens_blur = 0.0;
    p
}

fn adjustment(stops: f64, shape: Shape) -> Adjustment {
    Adjustment { stops, on: true, acts: Acts::Print, edges: false, shape }
}

fn edge_adjustment(stops: f64, shape: Shape) -> Adjustment {
    Adjustment { stops, on: true, acts: Acts::Print, edges: true, shape }
}

/// High-contrast skyline: bright blue sky above `h / 2`, dark roof below.
fn skyline_image(w: u32, h: u32) -> ImageBuf {
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let sky = y < h / 2;
        for x in 0..w {
            let fx = x as f64 / (w - 1).max(1) as f64;
            let rgb = if sky {
                [0.14 + 0.04 * fx, 0.32 + 0.05 * fx, 0.72 + 0.08 * fx]
            } else {
                [0.025 + 0.01 * fx, 0.022 + 0.01 * fx, 0.020 + 0.01 * fx]
            };
            data.extend(rgb.map(from_f64));
        }
    }
    ImageBuf::from_data(w, h, data)
}

/// Full strength over the whole photograph: a gradient whose full line is
/// below its foot.
fn everywhere(stops: f64) -> Adjustment {
    adjustment(stops, Shape::Gradient { full: [0.5, 1.9], none: [0.5, 2.0] })
}

/// A brush, a gradient and an oval, overlapping.
fn some() -> Vec<Adjustment> {
    vec![
        adjustment(
            0.7,
            Shape::Brush {
                strokes: vec![
                    Stroke { points: vec![[0.1, 0.3], [0.6, 0.4], [0.8, 0.9]], radius: 0.08, softness: 0.85, erase: false },
                    Stroke { points: vec![[0.6, 0.4]], radius: 0.05, softness: 0.3, erase: true },
                ],
            },
        ),
        adjustment(-1.2, Shape::Gradient { full: [0.5, 0.0], none: [0.5, 0.45] }),
        adjustment(2.0, Shape::Ellipse { centre: [0.5, 0.5], radii: [0.35, 0.2], angle: 25.0, softness: 0.8, outside: true }),
    ]
}

fn gpu() -> Option<WgpuBackend> {
    let gpu = WgpuBackend::new();
    if gpu.is_none() {
        assert!(std::env::var_os("SPEKTRAFILM_REQUIRE_GPU").is_none(), "no GPU adapter, and SPEKTRAFILM_REQUIRE_GPU is set");
        eprintln!("no GPU adapter available; GPU cases skipped");
    }
    gpu
}

fn max_diff(a: &ImageBuf, b: &ImageBuf) -> f64 {
    assert_eq!((a.width, a.height), (b.width, b.height));
    a.data.iter().zip(&b.data).map(|(a, b)| (f64::from(*a) - f64::from(*b)).abs()).fold(0.0, f64::max)
}

fn backends(gpu: &Option<WgpuBackend>) -> Vec<(&'static str, &dyn ComputeBackend)> {
    let mut list: Vec<(&str, &dyn ComputeBackend)> = vec![("cpu", &CpuBackend)];
    if let Some(gpu) = gpu {
        list.push(("gpu", gpu));
    }
    list
}

#[test]
fn full_strength_is_the_print_exposed_that_much_longer() {
    let gpu = gpu();
    let img = image(64, 40);
    for (film, paper) in [("kodak_portra_400", "kodak_ultra_endura"), ("ilford_hp5_plus", "ilford_mgrc_deluxe_grade2")] {
        for stops in [-2.0, -0.5, 1.0, 2.0] {
            let masked = pipeline(film, paper, plain()).with_dodge_burn(DodgeBurn::new(&[everywhere(stops)]));
            let mut longer = plain();
            longer.enlarger.print_exposure *= (stops as f32).exp2();
            let longer = pipeline(film, paper, longer);
            for (name, backend) in backends(&gpu) {
                let (a, b) = (masked.process(img.clone(), backend), longer.process(img.clone(), backend));
                let d = max_diff(&a, &b);
                eprintln!("{film} on {paper}, {stops} stops, {name}: {d:.2e}");
                assert!(d < 2e-5, "{film} on {paper}, {stops} stops, {name}: {d}");
                assert!(max_diff(&a, &masked.clone().with_dodge_burn(None).process(img.clone(), backend)) > 0.01);
            }
        }
    }
}

#[test]
fn the_preflash_is_not_dodged() {
    // (raw × light + preflash) × exposure: the same as printing with the
    // preflash divided by the light and the exposure times it.
    let mut params = plain();
    params.enlarger.preflash_exposure = 0.03;
    let pipe = pipeline("kodak_portra_400", "kodak_ultra_endura", params.clone());
    let preflash = pipe.preflash_raw();
    assert!(preflash.iter().all(|v| *v > 0.0));
    let film = image(32, 20); // as film density, it only needs to be plausible
    let m = 2.0f64.powf(1.5);
    let light = vec![m as f32; film.pixel_count()];
    let expose = |params: &RuntimeParams, preflash: [f64; 3], light: Option<&[f32]>| {
        spektrafilm_core::stages::printing::expose_calibrated(
            film.clone(),
            &pipe.film,
            &pipe.print,
            params,
            &CpuBackend,
            pipe.print_illuminant_slice(),
            pipe.print_exposure_factor(),
            preflash,
            1.0,
            light,
        )
    };
    let burned = expose(&params, preflash, Some(&light));
    let mut longer = params.clone();
    longer.enlarger.print_exposure *= m as f32;
    let same = expose(&longer, preflash.map(|v| v / m), None);
    assert!(max_diff(&burned, &same) < 1e-6, "{}", max_diff(&burned, &same));
    // Whereas printing longer exposes the preflash longer too.
    assert!(max_diff(&burned, &expose(&longer, preflash, None)) > 1e-3);
}

#[test]
fn the_gpu_dodges_and_burns_as_the_cpu_does() {
    let Some(gpu) = gpu() else { return };
    let img = image(96, 64);
    let mut cases: Vec<(&str, &str, &str, RuntimeParams)> = Vec::new();
    cases.push(("print", "kodak_portra_400", "kodak_ultra_endura", plain()));
    let mut preflash = plain();
    preflash.enlarger.preflash_exposure = 0.03;
    preflash.enlarger.print_exposure = 0.8;
    cases.push(("preflash", "kodak_portra_400", "kodak_ultra_endura", preflash.clone()));
    let mut diffusion = preflash;
    diffusion.enlarger.diffusion_filter.active = true;
    cases.push(("preflash and diffusion", "kodak_portra_400", "kodak_ultra_endura", diffusion));
    cases.push(("black and white", "ilford_hp5_plus", "ilford_mgrc_deluxe_grade2", plain()));
    let mut scan = plain();
    scan.io.scan_film = true;
    cases.push(("film scan", "kodak_portra_400", "kodak_ultra_endura", scan.clone()));
    cases.push(("slide", "fujifilm_velvia_100", "kodak_ultra_endura", scan));
    let mut lab = plain();
    lab.lab_scan.active = true;
    cases.push(("lab scan", "kodak_portra_400", "kodak_ultra_endura", lab.clone()));
    lab.io.output_gamut_compress.algorithm = "off".into();
    cases.push(("lab scan, clipped", "kodak_portra_400", "kodak_ultra_endura", lab));
    for (case, film, paper, params) in cases {
        let pipe = pipeline(film, paper, params).with_dodge_burn(DodgeBurn::new(&some()));
        let (cpu, gpu_out) = (pipe.process(img.clone(), &CpuBackend), pipe.process(img.clone(), &gpu));
        let d = max_diff(&cpu, &gpu_out);
        let changed = max_diff(&cpu, &pipe.clone().with_dodge_burn(None).process(img.clone(), &CpuBackend));
        eprintln!("{case}: |gpu - cpu| {d:.2e}, changed by up to {changed:.3}");
        assert!(changed > 0.05, "{case}: the adjustments changed nothing");
        assert!(d < 2e-4, "{case}: GPU differs from CPU by {d}");
    }
}

#[test]
fn a_scan_with_no_paper_changes_by_the_same_stops() {
    let gpu = gpu();
    let img = image(64, 40);
    for film in ["kodak_portra_400", "fujifilm_velvia_100"] {
        let mut params = plain();
        params.io.scan_film = true;
        params.io.output_cctf_encoding = false;
        params.io.output_gamut_compress.algorithm = "off".into();
        let pipe = pipeline(film, "kodak_ultra_endura", params);
        assert!(!pipe.prints());
        for (name, backend) in backends(&gpu) {
            let plain = pipe.process(img.clone(), backend);
            let burned = pipe.clone().with_dodge_burn(DodgeBurn::new(&[everywhere(1.0)])).process(img.clone(), backend);
            let worst = plain
                .data
                .iter()
                .zip(&burned.data)
                .map(|(a, b)| (f64::from(*a) * 0.5 - f64::from(*b)).abs())
                .fold(0.0, f64::max);
            assert!(worst < 1e-6, "{film}, {name}: {worst}");
        }
    }
}

#[test]
fn a_tile_gets_what_the_whole_photograph_has_there() {
    let gpu = gpu();
    let (w, h) = (120u32, 80u32);
    let img = image(w, h);
    let (ox, oy, tw, th) = (37u32, 21u32, 50u32, 40u32);
    let mut tile = ImageBuf::new(tw, th);
    for y in 0..th {
        for x in 0..tw {
            tile.set(x, y, img.get(ox + x, oy + y));
        }
    }
    for scan in [false, true] {
        let mut params = plain();
        params.io.scan_film = scan;
        let pipe = pipeline("kodak_portra_400", "kodak_ultra_endura", params).with_dodge_burn(DodgeBurn::new(&some()));
        for (name, backend) in backends(&gpu) {
            let whole = pipe.process(img.clone(), backend);
            let part = pipe.clone().with_tile(w, h, ox, oy).process(tile.clone(), backend);
            for y in 0..th {
                for x in 0..tw {
                    assert_eq!(part.get(x, y), whole.get(ox + x, oy + y), "scan {scan}, {name}: {x}, {y}");
                }
            }
        }
    }
}

#[test]
fn metering_doesn_t_see_the_adjustments() {
    let mut params = RuntimeParams::default();
    params.camera.auto_exposure = true;
    let pipe = pipeline("kodak_portra_400", "kodak_ultra_endura", params);
    let img = image(64, 40);
    let ev = pipe.autoexposure_ev(&img);
    let painted = pipe.clone().with_dodge_burn(DodgeBurn::new(&[everywhere(2.0)]));
    assert_eq!(painted.autoexposure_ev(&img), ev);
    assert_eq!(painted.frame_autoexposure_ev(&img), pipe.frame_autoexposure_ev(&img));
}

#[test]
fn edge_following_stops_at_skyline_and_gpu_matches_cpu() {
    let gpu = gpu();
    let img = skyline_image(128, 84);
    let brush = vec![edge_adjustment(
        1.5,
        Shape::Brush {
            strokes: vec![
                Stroke { points: vec![[0.1, 0.36], [0.9, 0.36]], radius: 0.25, softness: 0.7, erase: false },
                Stroke { points: vec![[0.2, 0.36]], radius: 0.07, softness: 0.2, erase: true },
            ],
        },
    )];

    let mut cases: Vec<(&str, &str, &str, RuntimeParams)> = vec![
        ("print", "kodak_portra_400", "kodak_ultra_endura", plain()),
        ("black and white", "ilford_hp5_plus", "ilford_mgrc_deluxe_grade2", plain()),
    ];
    let mut with_prep = plain();
    with_prep.prep.highlights = -50.0;
    with_prep.prep.shadows = 40.0;
    with_prep.prep.contrast = 25.0;
    cases.push(("print with prep", "kodak_portra_400", "kodak_ultra_endura", with_prep));
    let mut scan = plain();
    scan.io.scan_film = true;
    cases.push(("film scan", "kodak_portra_400", "kodak_ultra_endura", scan));
    let mut lab = plain();
    lab.lab_scan.active = true;
    cases.push(("lab scan", "kodak_portra_400", "kodak_ultra_endura", lab));

    for (name, film, paper, params) in cases {
        let base_pipe = pipeline(film, paper, params);
        let edge_pipe = base_pipe.clone().with_dodge_burn(DodgeBurn::new(&brush));
        let plain_out = base_pipe.process(img.clone(), &CpuBackend);
        let cpu = edge_pipe.process(img.clone(), &CpuBackend);

        // Sky on the non-erased side changed strongly; roof directly under the
        // brush (y = 50, inside radius of stroke at y = 30) stayed virtually untouched;
        // erased sky spot (x = 26, y = 30) stayed untouched.
        let px_diff = |a: &ImageBuf, b: &ImageBuf, x: u32, y: u32| {
            let (pa, pb) = (a.get(x, y), b.get(x, y));
            (0..3).map(|c| (f64::from(pa[c]) - f64::from(pb[c])).abs()).fold(0.0, f64::max)
        };
        let sky_change = px_diff(&plain_out, &cpu, 90, 30);
        let roof_change = px_diff(&plain_out, &cpu, 90, 50);
        let erased_change = px_diff(&plain_out, &cpu, 26, 30);
        assert!(sky_change > 0.08, "{name}: sky barely changed ({sky_change})");
        assert!(roof_change < 0.005, "{name}: roof bled ({roof_change})");
        assert!(erased_change < 1e-6, "{name}: erase left residue ({erased_change})");

        if let Some(gpu) = &gpu {
            let gpu_out = edge_pipe.process(img.clone(), gpu);
            let d = max_diff(&cpu, &gpu_out);
            eprintln!("edge {name}: |gpu - cpu| {d:.2e}, sky={sky_change:.3}, roof={roof_change:.4}");
            assert!(d < 2e-4, "edge {name}: GPU differs from CPU by {d}");
        }
    }
}

#[test]
fn edge_following_mask_is_invariant_to_film_paper_and_prep() {
    let img = skyline_image(128, 84);
    let brush = vec![edge_adjustment(
        1.0,
        Shape::Brush {
            strokes: vec![Stroke { points: vec![[0.1, 0.36], [0.9, 0.36]], radius: 0.22, softness: 0.75, erase: false }],
        },
    )];
    let p1 = pipeline("kodak_portra_400", "kodak_ultra_endura", plain()).with_dodge_burn(DodgeBurn::new(&brush));

    let mut heavy = plain();
    heavy.prep.exposure_ev = 1.5;
    heavy.prep.highlights = -80.0;
    heavy.prep.shadows = 60.0;
    heavy.prep.contrast = 50.0;
    heavy.prep.saturation = 40.0;
    heavy.enlarger.print_exposure = 2.0;
    let p2 = pipeline("ilford_hp5_plus", "ilford_mgrc_deluxe_grade2", heavy).with_dodge_burn(DodgeBurn::new(&brush));

    let (l1, m1) = p1.light_mask_for(&img).unwrap();
    let (l2, m2) = p2.light_mask_for(&img).unwrap();
    assert_eq!(l1, l2);
    assert_eq!(m1, m2, "changing film, paper, print exposure, or Prep must not shift an edge-following mask");
}

#[test]
fn edge_following_tile_matches_whole_with_and_without_prep() {
    let gpu = gpu();
    let (w, h) = (160u32, 108u32);
    let img = skyline_image(w, h);
    let (ox, oy, tw, th) = (45u32, 23u32, 72u32, 64u32);
    let mut tile_raw = ImageBuf::new(tw, th);
    for y in 0..th {
        for x in 0..tw {
            tile_raw.set(x, y, img.get(ox + x, oy + y));
        }
    }
    let guide = std::sync::Arc::new(spektrafilm_math::edge_mask::EdgeGuide::from_image(&img, "sRGB", false));
    let brush = vec![edge_adjustment(
        1.2,
        Shape::Brush {
            strokes: vec![Stroke { points: vec![[0.1, 0.36], [0.9, 0.42]], radius: 0.24, softness: 0.75, erase: false }],
        },
    )];
    let db = DodgeBurn::new(&brush).unwrap().with_edges(guide, None);

    for with_prep in [false, true] {
        let mut params = plain();
        if with_prep {
            params.prep.highlights = -60.0;
            params.prep.shadows = 50.0;
            params.prep.contrast = 35.0;
        }
        let pipe = pipeline("kodak_portra_400", "kodak_ultra_endura", params.clone()).with_dodge_burn(Some(db.clone()));
        let tiled_prep = with_prep.then(|| {
            spektrafilm_core::prep::TiledPrep::build(w, h, &params, 0.0, |y0, rows| -> Result<_, String> {
                let start = (y0 * w * 3) as usize;
                let end = ((y0 + rows) * w * 3) as usize;
                Ok(ImageBuf::from_data(w, rows, img.data[start..end].to_vec()))
            })
            .unwrap()
        });

        for (name, backend) in backends(&gpu) {
            let whole = pipe.process(img.clone(), backend);
            let mut tile_buf = tile_raw.clone();
            let mut tpipe = pipe.clone().with_tile(w, h, ox, oy);
            if let Some(prep) = &tiled_prep {
                let pre_light = tpipe.light_mask_for(&tile_buf);
                tpipe = tpipe.with_precomputed_light_mask(pre_light);
                prep.apply_tile(&mut tile_buf, ox, oy).unwrap();
                tpipe = tpipe.with_prep_applied();
            }
            let part = tpipe.process(tile_buf, backend);
            for y in 0..th {
                for x in 0..tw {
                    let (a, b) = (part.get(x, y), whole.get(ox + x, oy + y));
                    let d = (0..3).map(|c| (f64::from(a[c]) - f64::from(b[c])).abs()).fold(0.0, f64::max);
                    assert!(d < 1e-6, "prep={with_prep}, {name}: tile mismatch at {x},{y}: {d}");
                }
            }
        }
    }
}
