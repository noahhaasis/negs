//! `blood_ref <write|time> <case> <width> <height> <data-dir> <out-dir|reps>`:
//! reference data or timings for the Blood port, on a deterministic scene, or
//! on a photograph with `<case>@<raw file>` (its own size counts then).
use spektrafilm_core::{blood_ref, params::RuntimeParams, pipeline::Pipeline, profile};
use spektrafilm_math::image::ImageBuf;
use std::path::Path;

/// Gradients, saturated and out-of-gamut patches, speculars, fine texture and
/// black: linear light, a few values negative as wide-gamut RAWs have.
fn scene(w: u32, h: u32) -> ImageBuf {
    let mut img = ImageBuf::new(w, h);
    let mut s = 0x2545_f491_4f6c_dd1du64;
    for y in 0..h {
        for x in 0..w {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let n = (s >> 40) as f32 / (1u32 << 24) as f32;
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let base = 0.004 * 2f32.powf(9.0 * u);
            let tex = 1.0 + 0.25 * ((x as f32 * 0.9).sin() * (y as f32 * 0.7).cos()) + 0.1 * (n - 0.5);
            let cell = (u * 12.0) as u32 + 12 * (v * 8.0) as u32;
            let mut c = [base * tex; 3];
            match cell % 7 {
                1 => c = [c[0] * 1.8, c[1] * 0.3, c[2] * 0.1],
                2 => c = [c[0] * 0.1, c[1] * 1.3, c[2] * 0.25],
                3 => c = [c[0] * 0.05, c[1] * 0.2, c[2] * 1.9],
                4 => c = [c[0] * 1.5, c[1] * 1.0, c[2] * 0.6],
                5 => c = [c[0] * 1.6, c[1] * -0.04, c[2] * 0.02],
                _ => {}
            }
            let (dx, dy) = ((u * 12.0).fract() - 0.5, (v * 8.0).fract() - 0.5);
            if cell % 11 == 0 && dx * dx + dy * dy < 0.004 {
                c = [24.0, 21.0, 16.0];
            }
            if cell % 13 == 5 {
                c = [0.0; 3];
            }
            img.set(x, y, c.map(|v| v as _));
        }
    }
    img
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let [_, mode, case, w, h, data, last] = &a[..] else {
        panic!("usage: blood_ref <write|time> <case> <w> <h> <data-dir> <out-dir|reps>")
    };
    let mut p = RuntimeParams::default();
    let (mut film, mut paper) = ("kodak_portra_400", "kodak_portra_endura");
    let (case, photo) = match case.split_once('@') {
        Some((case, path)) => (case, Some(path)),
        None => (case.as_str(), None),
    };
    match case {
        "default" => {}
        "bw" => (film, paper) = ("kodak_trix", "kodak_2302"),
        "slide" => {
            film = "fujifilm_provia_100f";
            p.io.scan_film = true;
            p.scanner.white_correction = true;
            p.scanner.black_correction = true;
        }
        "negscan" => p.io.scan_film = true,
        "lut" => {
            p.settings.use_enlarger_lut = true;
            p.settings.use_scanner_lut = true;
        }
        // Every optional CPU effect at once, a second film and another output.
        "effects" => {
            (film, paper) = ("kodak_vision3_500t", "kodak_supra_endura");
            p.camera.lens_blur_um = 6.0;
            p.camera.diffusion_filter.active = true;
            p.camera.exposure_compensation_ev = 0.5;
            p.film_render.halation.boost_ev = 1.5;
            p.film_render.grain.luma_grain = 35.0;
            p.film_render.grain.clumping = 50.0;
            p.film_render.grain.sparkle = 25.0;
            p.film_render.grain.amount = 1.3;
            p.enlarger.diffusion_filter.active = true;
            p.enlarger.print_exposure = 1.1;
            p.enlarger.preflash_exposure = 0.02;
            p.scanner.lens_blur = 0.6;
            p.scanner.chroma_noise_reduction = 60.0;
            p.scanner.white_correction = true;
            p.scanner.black_correction = true;
            p.io.output_color_space = "Display P3".into();
        }
        other => panic!("unknown case {other}"),
    }
    let data = Path::new(data);
    let load = |n: &str| profile::load_profile_by_name(data, n).unwrap();
    let t = std::time::Instant::now();
    let pipeline = Pipeline::new_with_spectral(load(film), load(paper), p, data).unwrap();
    let calibrated = t.elapsed().as_secs_f64() * 1e3;
    let img = match photo {
        Some(path) => spektrafilm_io::load_raw_bytes(&std::fs::read(path).unwrap(), Default::default()).unwrap(),
        None => scene(w.parse().unwrap(), h.parse().unwrap()),
    };
    println!("size {}x{}", img.width, img.height);
    if mode == "time" {
        println!("calibrate {calibrated:.1}");
        blood_ref::time(&pipeline, &img, last.parse().unwrap());
    } else {
        blood_ref::write(&pipeline, &img, Path::new(last));
    }
}
