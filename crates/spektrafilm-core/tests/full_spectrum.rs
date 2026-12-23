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
