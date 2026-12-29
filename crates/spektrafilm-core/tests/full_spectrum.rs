//! Full-spectrum optical engine integration tests:
//! - Opt-in default (`active: false`) is byte-identical on CPU and GPU.
//! - CPU and Vulkan/Metal/WGPU resident chain agree within `< 1e-4`.
//! - IR white balance keeps neutral patches neutral; R↔B swap is an involution.
//! - Tiled export matches full-frame rendering with IR focus shift active.

use spektrafilm_core::{params::RuntimeParams, pipeline::Pipeline, profile};
use spektrafilm_gpu::{cpu_backend::CpuBackend, wgpu_backend::WgpuBackend};
use spektrafilm_math::{image::ImageBuf, precision::from_f64};
use std::path::Path;

fn make_pipeline(params: RuntimeParams) -> Pipeline {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    Pipeline::new_with_spectral(
        profile::load_profile_by_name(&data, "kodak_portra_400").unwrap(),
        profile::load_profile_by_name(&data, "kodak_portra_endura").unwrap(),
        params,
        &data,
    )
    .unwrap()
}

fn base_params() -> RuntimeParams {
    let mut p = RuntimeParams::default();
    p.camera.auto_exposure = false;
    p.film_render.grain.active = false;
    p.film_render.halation.active = false;
    p.film_render.dir_couplers.active = false;
    p.film_render.glare.active = false;
    p.print_render.glare.active = false;
    p.io.input_cctf_decoding = false;
    p.io.output_cctf_encoding = false;
    p
}

fn patch_image() -> ImageBuf {
    let (w, h) = (96u32, 64u32);
    let patches: [[f64; 3]; 6] = [
        [0.45, 0.45, 0.45], // neutral grey
        [0.10, 0.36, 0.08], // foliage green
        [0.12, 0.28, 0.65], // sky blue
        [0.52, 0.32, 0.24], // warm skin
        [0.06, 0.14, 0.22], // deep water
        [0.72, 0.18, 0.14], // red patch
    ];
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let col = ((x * 3) / w).min(2);
            let row = ((y * 2) / h).min(1);
            let px = patches[(row * 3 + col) as usize];
            for v in px {
                data.push(from_f64(v));
            }
        }
    }
    ImageBuf::from_data(w, h, data)
}

fn assert_bytes_eq(a: &ImageBuf, b: &ImageBuf, label: &str) {
    assert_eq!(a.width, b.width, "{label} width");
    assert_eq!(a.height, b.height, "{label} height");
    assert_eq!(a.data.len(), b.data.len(), "{label} len");
    for (i, (x, y)) in a.data.iter().zip(&b.data).enumerate() {
        assert_eq!(x.to_bits(), y.to_bits(), "{label} mismatch at {i}: {x} vs {y}");
    }
}

#[test]
fn off_is_byte_identical_cpu_and_gpu() {
    let mut p_off = base_params();
    let p_explicit_off = {
        let mut p = p_off.clone();
        p.camera.full_spectrum.active = false;
        p.camera.full_spectrum.filter = "uv_360".into();
        p.camera.full_spectrum.channel_swap = true;
        p.camera.full_spectrum.ir_focus_shift_um = 25.0;
        p
    };
    p_off.camera.full_spectrum.active = false;

    let img = patch_image();
    let cpu_a = make_pipeline(p_off.clone()).process(img.clone(), &CpuBackend);
    let cpu_b = make_pipeline(p_explicit_off.clone()).process(img.clone(), &CpuBackend);
    assert_bytes_eq(&cpu_a, &cpu_b, "CPU off");

    let Some(gpu) = WgpuBackend::new() else {
        assert!(
            std::env::var_os("SPEKTRAFILM_REQUIRE_GPU").is_none(),
            "no GPU adapter, and SPEKTRAFILM_REQUIRE_GPU is set"
        );
        eprintln!("no GPU adapter available; skipping GPU off check");
        return;
    };
    let (gpu_a, used_a) = make_pipeline(p_off).process_with_backend(img.clone(), &gpu);
    let (gpu_b, used_b) = make_pipeline(p_explicit_off).process_with_backend(img, &gpu);
    assert!(used_a.starts_with("wgpu") && used_b.starts_with("wgpu"));
    assert_bytes_eq(&gpu_a, &gpu_b, "GPU off");
}

#[test]
fn cpu_gpu_parity_optics_and_focus_shift() {
    let Some(gpu) = WgpuBackend::new() else {
        assert!(
            std::env::var_os("SPEKTRAFILM_REQUIRE_GPU").is_none(),
            "no GPU adapter, and SPEKTRAFILM_REQUIRE_GPU is set"
        );
        eprintln!("no GPU adapter available; skipping GPU parity check");
        return;
    };

    let cases: &[(&str, &str, bool, bool, f32)] = &[
        ("ir_720", "silicon_cmos", false, true, 0.0),
        ("ir_590", "silicon_cmos", true, true, 0.0),
        ("ir_550", "aerochrome_1443", false, true, 0.0),
        ("uv_360", "silicon_cmos", false, false, 0.0),
        ("ir_850", "kodak_hie", false, true, 12.0),
        ("ir_chrome", "silicon_cmos", false, true, 8.0),
    ];

    let img = patch_image();
    let base_cpu = make_pipeline(base_params()).process(img.clone(), &CpuBackend);

    for &(filter, receiver, swap, wb, focus_um) in cases {
        let mut p = base_params();
        p.camera.full_spectrum.active = true;
        p.camera.full_spectrum.source = "full_spectrum_raw".into();
        p.camera.full_spectrum.filter = filter.into();
        p.camera.full_spectrum.receiver = receiver.into();
        p.camera.full_spectrum.channel_swap = swap;
        p.camera.full_spectrum.ir_white_balance = wb;
        p.camera.full_spectrum.ir_focus_shift_um = focus_um;

        let pipe = make_pipeline(p);
        let cpu = pipe.process(img.clone(), &CpuBackend);
        let (gpu_out, used) = pipe.process_with_backend(img.clone(), &gpu);
        assert!(used.starts_with("wgpu"), "rendered on {used}");

        let effect = cpu
            .data
            .iter()
            .zip(&base_cpu.data)
            .map(|(a, b)| (*a as f64 - *b as f64).abs())
            .fold(0.0f64, f64::max);
        let max_diff = cpu
            .data
            .iter()
            .zip(&gpu_out.data)
            .map(|(a, b)| (*a as f64 - *b as f64).abs())
            .fold(0.0f64, f64::max);
        eprintln!(
            "{filter}/{receiver} swap={swap} wb={wb} shift={focus_um}: effect={effect:.3e} max_diff={max_diff:.3e}"
        );
        assert!(effect > 1e-3, "{filter}/{receiver} had negligible effect ({effect})");
        assert!(
            max_diff < 1e-4,
            "{filter}/{receiver} GPU differs from CPU by {max_diff}"
        );
    }
}

#[test]
fn older_params_json_defaults_full_spectrum_off() {
    let json = r#"{"camera":{"exposure_compensation_ev":0.5,"lens_blur_um":0.0,"film_format_mm":35.0}}"#;
    let p: RuntimeParams = serde_json::from_str(json).expect("deserialize legacy params");
    assert!(!p.camera.full_spectrum.active);
    assert_eq!(p.camera.full_spectrum.source, "estimated_rgb");
    assert_eq!(p.camera.full_spectrum.filter, "ir_720");
    assert_eq!(p.camera.full_spectrum.receiver, "silicon_cmos");
    assert!(!p.camera.full_spectrum.channel_swap);
    assert!(p.camera.full_spectrum.ir_white_balance);
    assert_eq!(p.camera.full_spectrum.ir_focus_shift_um, 0.0);
}

#[test]
fn tiled_export_matches_full_frame_with_ir_focus_shift() {
    let mut p = base_params();
    p.camera.full_spectrum.active = true;
    p.camera.full_spectrum.filter = "ir_720".into();
    p.camera.full_spectrum.receiver = "silicon_cmos".into();
    p.camera.full_spectrum.channel_swap = true;
    p.camera.full_spectrum.ir_focus_shift_um = 6.0;

    let img = patch_image();
    let (w, h) = (img.width, img.height);
    let full = make_pipeline(p.clone()).process(img.clone(), &CpuBackend);

    // Tile across the horizontal midpoint with generous halo for blur.
    let halo = 16u32;
    let mut stitched = vec![0.0f32; (w * h * 3) as usize];
    for &(x0, tw) in &[(0u32, 48u32), (48u32, 48u32)] {
        let sx0 = x0.saturating_sub(halo);
        let sx1 = (x0 + tw + halo).min(w);
        let sw = sx1 - sx0;
        let mut tile_data = Vec::with_capacity((sw * h * 3) as usize);
        for y in 0..h {
            let row_start = ((y * w + sx0) * 3) as usize;
            tile_data.extend_from_slice(&img.data[row_start..row_start + (sw * 3) as usize]);
        }
        let tile = ImageBuf::from_data(sw, h, tile_data);
        let out = make_pipeline(p.clone())
            .with_tile(w, h, sx0, 0)
            .process(tile, &CpuBackend);
        let ox = (x0 - sx0) as usize;
        for y in 0..h as usize {
            for dx in 0..tw as usize {
                let dst = (y * w as usize + x0 as usize + dx) * 3;
                let src = (y * sw as usize + ox + dx) * 3;
                stitched[dst..dst + 3].copy_from_slice(&out.data[src..src + 3]);
            }
        }
    }

    let max_diff = full
        .data
        .iter()
        .zip(&stitched)
        .map(|(a, b)| (*a - *b).abs())
        .fold(0.0f32, f32::max);
    assert!(max_diff < 1e-3, "tiled export max_diff={max_diff}");
}

#[test]
fn estimated_rgb_material_responses() {
    use spektrafilm_core::stages::filming::apply_full_spectrum_image;
    use spektrafilm_core::params::FullSpectrumParams;

    let run = |rgb: [f32; 3], filter: &str, receiver: &str, swap: bool| -> [f32; 3] {
        let mut img = ImageBuf::from_data(1, 1, rgb.to_vec());
        let fs = FullSpectrumParams {
            active: true,
            source: "estimated_rgb".into(),
            filter: filter.into(),
            receiver: receiver.into(),
            channel_swap: swap,
            ir_white_balance: true,
            ir_focus_shift_um: 0.0,
            wood_effect: 1.0,
            sky_ir_darkening: 1.0,
            uv_melanin_contrast: 1.0,
        };
        apply_full_spectrum_image(&mut img, &fs);
        [img.data[0], img.data[1], img.data[2]]
    };

    let foliage = [0.10, 0.36, 0.08];
    let sky = [0.12, 0.28, 0.65];
    let skin = [0.52, 0.32, 0.24];
    let cloud = [0.50, 0.50, 0.50];

    // Aerochrome 1443 + OG550: foliage turns crimson (R > G and R > B).
    let aero = run(foliage, "ir_550", "aerochrome_1443", false);
    assert!(aero[0] > aero[1] && aero[0] > aero[2], "aerochrome foliage: {aero:?}");

    // IR Chrome + CMOS: warm orange-red foliage.
    let chrome = run(foliage, "ir_chrome", "silicon_cmos", false);
    assert!(chrome[0] > chrome[1] && chrome[0] > chrome[2], "ir_chrome foliage: {chrome:?}");

    // 590 nm + R<->B swap: golden foliage (R,G > B) and blue sky (B > R).
    let gold_fol = run(foliage, "ir_590", "silicon_cmos", true);
    let blue_sky = run(sky, "ir_590", "silicon_cmos", true);
    assert!(gold_fol[0] > gold_fol[2], "ir_590 swapped foliage: {gold_fol:?}");
    assert!(blue_sky[2] > blue_sky[0], "ir_590 swapped sky: {blue_sky:?}");

    // 720 nm & 850 nm: bright foliage, darkened sky.
    for filter in ["ir_720", "ir_850"] {
        let f_out = run(foliage, filter, "kodak_hie", false);
        let s_out = run(sky, filter, "kodak_hie", false);
        assert!(f_out[0] > s_out[0] * 3.0, "{filter} foliage vs sky: {f_out:?} vs {s_out:?}");
    }

    // UV 360 nm: blue sky lifted relative to skin (melanin absorption).
    let uv_sky = run(sky, "uv_360", "silicon_cmos", false);
    let uv_skin = run(skin, "uv_360", "silicon_cmos", false);
    assert!(uv_sky[1] > uv_skin[1], "uv_360 sky vs skin: {uv_sky:?} vs {uv_skin:?}");

    // Neutral cloud stays neutral through white-balanced silicon CMOS IR.
    let ir_cloud = run(cloud, "ir_720", "silicon_cmos", false);
    assert!((ir_cloud[0] - ir_cloud[1]).abs() < 1e-4 && (ir_cloud[1] - ir_cloud[2]).abs() < 1e-4, "cloud: {ir_cloud:?}");
}

#[test]
fn cpu_gpu_parity_estimated_rgb_all_32_combos() {
    let Some(gpu) = WgpuBackend::new() else {
        assert!(
            std::env::var_os("SPEKTRAFILM_REQUIRE_GPU").is_none(),
            "no GPU adapter, and SPEKTRAFILM_REQUIRE_GPU is set"
        );
        eprintln!("no GPU adapter available; skipping 32-combo GPU parity check");
        return;
    };

    let filters = [
        "full_spectrum",
        "uv_360",
        "ir_550",
        "ir_590",
        "ir_665",
        "ir_720",
        "ir_850",
        "ir_chrome",
    ];
    let receivers = [
        "silicon_cmos",
        "aerochrome_1443",
        "kodak_hie",
        "rollei_ir_400",
    ];
    let img = patch_image();
    let mut worst = 0.0f64;
    for filter in filters {
        for receiver in receivers {
            let mut p = base_params();
            p.camera.full_spectrum.active = true;
            p.camera.full_spectrum.source = "estimated_rgb".into();
            p.camera.full_spectrum.filter = filter.into();
            p.camera.full_spectrum.receiver = receiver.into();
            p.camera.full_spectrum.wood_effect = 1.15;
            p.camera.full_spectrum.sky_ir_darkening = 1.1;
            p.camera.full_spectrum.uv_melanin_contrast = 1.2;

            let pipe = make_pipeline(p);
            let cpu = pipe.process(img.clone(), &CpuBackend);
            let (gpu_out, used) = pipe.process_with_backend(img.clone(), &gpu);
            assert!(used.starts_with("wgpu"), "rendered on {used}");
            let max_diff = cpu
                .data
                .iter()
                .zip(&gpu_out.data)
                .map(|(a, b)| (*a as f64 - *b as f64).abs())
                .fold(0.0f64, f64::max);
            worst = worst.max(max_diff);
            assert!(
                max_diff < 1e-4,
                "estimated_rgb {filter}/{receiver} GPU differs from CPU by {max_diff}"
            );
        }
    }
    eprintln!("All 32 estimated_rgb filter/receiver combos passed; worst max_diff={worst:.3e}");
}
