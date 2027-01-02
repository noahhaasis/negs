//! References for the Blood port's printing and scanning (`blood-wip/scan`)
//! beyond the shared cases: `blood_scan_ref <data-dir> <out-dir>`. Writes one
//! `blood_ref` directory per variant (gamut algorithms, output colour spaces,
//! glare settings, tiny sizes), and a few whose stage inputs hold negatives,
//! infinities and NaN, with Rust's outputs for them.
use spektrafilm_core::color_reference::ColorReference;
use spektrafilm_core::gamut_compression::OutputGamutCompress;
use spektrafilm_core::stages::{printing, scanning};
use spektrafilm_core::{blood_ref, params::RuntimeParams, pipeline::Pipeline, profile};
use spektrafilm_gpu::cpu_backend::CpuBackend;
use spektrafilm_math::image::ImageBuf;
use std::path::Path;

/// Gradients over several stops with saturated and negative patches.
fn scene(w: u32, h: u32) -> ImageBuf {
    let mut s = 0x2545_f491_4f6c_dd1du64;
    let data = (0..w * h * 3)
        .map(|i| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let n = (s >> 40) as f32 / (1u32 << 24) as f32;
            let (x, c) = ((i / 3) % w, i % 3);
            let base = 0.003 * 2f32.powf(10.0 * x as f32 / w as f32);
            let patch = (x / 7 + (i / 3) / w / 7) % 5;
            let tint = match patch {
                1 => [1.8, 0.3, 0.05][c as usize],
                2 => [0.05, 1.4, 0.2][c as usize],
                3 => [0.03, 0.1, 2.2][c as usize],
                4 => [1.6, -0.04, 0.0][c as usize],
                _ => 1.0,
            };
            base * tint * (0.6 + 0.8 * n)
        })
        .collect();
    ImageBuf::from_data(w, h, data)
}

fn read(dir: &Path, name: &str, w: u32, h: u32) -> ImageBuf {
    let bytes = std::fs::read(dir.join(format!("{name}.f32"))).unwrap();
    let data = bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    ImageBuf::from_data(w, h, data)
}

fn put(dir: &Path, name: &str, img: &ImageBuf) {
    let bytes: Vec<u8> = img.data.iter().flat_map(|x| x.to_le_bytes()).collect();
    std::fs::write(dir.join(format!("{name}.f32")), bytes).unwrap();
}

fn dirty(img: &mut ImageBuf) {
    let n = img.data.len();
    let values = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.5, -40.0, -0.0, 0.0, 1e-30, 8.0, 40.0, 1e6, -1e6, 1e38, -1e38];
    for (i, v) in values.into_iter().cycle().take(60).enumerate() {
        img.data[(i * 3571 + 5) % n] = v;
    }
    // Whole pixels of each.
    for (i, v) in values.into_iter().enumerate() {
        let at = (i * 911 + 40) % (n / 3) * 3;
        img.data[at..at + 3].fill(v);
    }
}

/// Recomputes the stage outputs for stage inputs with odd values in them.
fn dirty_taps(p: &Pipeline, dir: &Path, w: u32, h: u32) {
    let cpu = CpuBackend;
    let params = &p.params;
    let color_ref = ColorReference::compute(
        &p.film, &p.print, params, p.print_illuminant_slice(), p.print_exposure_factor(), p.preflash_raw());
    let gamut = OutputGamutCompress::build(&params.io.output_gamut_compress, &params.io.output_color_space);
    let mut density = read(dir, "film_density", w, h);
    dirty(&mut density);
    put(dir, "film_density", &density);
    let sp = if params.io.scan_film { &p.film } else { &p.print };
    let scanned = if params.io.scan_film {
        density
    } else {
        let log_raw = printing::expose_calibrated(density, &p.film, &p.print, params, &cpu,
            p.print_illuminant_slice(), p.print_exposure_factor(), p.preflash_raw(),
            color_ref.printing_exposure_correction, None);
        put(dir, "print_log_raw", &log_raw);
        let mut odd = log_raw.clone();
        dirty(&mut odd);
        // `develop` reads the odd values; `expose` wrote the clean ones.
        put(dir, "develop_in", &odd);
        put(dir, "develop_out", &printing::develop(&odd, &p.print, params, &cpu));
        let mut density = printing::develop(&log_raw, &p.print, params, &cpu);
        dirty(&mut density);
        put(dir, "print_density", &density);
        density
    };
    put(dir, "out", &scanning::scan(scanned, sp, params, &cpu, &color_ref, &gamut));
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let [_, data, out] = &a[..] else { panic!("usage: blood_scan_ref <data-dir> <out-dir>") };
    let data = Path::new(data);
    let load = |n: &str| profile::load_profile_by_name(data, n).unwrap();
    let run = |name: &str, w: u32, h: u32, odd: bool, set: &dyn Fn(&mut RuntimeParams)| {
        let mut p = RuntimeParams::default();
        set(&mut p);
        let pipeline = Pipeline::new_with_spectral(
            load("kodak_portra_400"), load("kodak_portra_endura"), p, data).unwrap();
        let dir = Path::new(out).join(name);
        blood_ref::write(&pipeline, &scene(w, h), &dir);
        if odd {
            dirty_taps(&pipeline, &dir, w, h);
        }
        println!("{name}");
    };

    for algorithm in ["off", "aces_rgc", "oklch", "oklrab", "cam16ucs"] {
        for odd in [false, true] {
            let tag = if odd { "-odd" } else { "" };
            run(&format!("gamut-{algorithm}{tag}"), 210, 140, odd, &|p| {
                p.io.output_gamut_compress.algorithm = algorithm.into();
            });
        }
        run(&format!("gamut-{algorithm}-nolight"), 210, 140, false, &|p| {
            p.io.output_gamut_compress.algorithm = algorithm.into();
            p.io.output_gamut_compress.lightness_compression = None;
            p.io.output_gamut_compress.knee = [0.2, 1.0, 1.4];
        });
    }
    for (tag, space) in [
        ("dci", "DCI-P3"), ("p3", "Display P3"), ("adobe", "Adobe RGB (1998)"), ("bt2020", "ITU-R BT.2020"),
        ("prophoto", "ProPhoto RGB"), ("aces", "ACES2065-1"), ("acescg", "ACEScg"),
        ("davinci", "DaVinci Wide Gamut"), ("vlog", "V-Gamut"),
    ] {
        run(&format!("space-{tag}"), 210, 140, false, &|p| p.io.output_color_space = space.into());
        run(&format!("space-{tag}-odd"), 210, 140, true, &|p| {
            p.io.output_color_space = space.into();
            p.scanner.unsharp_mask = [0.0, 0.0];
        });
    }
    run("linear-out", 210, 140, false, &|p| p.io.output_cctf_encoding = false);
    for (tag, percent, roughness, blur) in [
        ("rough", 0.5, 3.0, 0.0), ("wide", 0.03, 0.5, 4.0), ("zero", 0.0, 0.5, 0.5),
        ("flat", 0.1, 0.0, 0.0), ("huge", 50.0, 1e30, 0.0), ("nan", 0.1, f32::NAN, 0.0),
    ] {
        run(&format!("glare-{tag}"), 210, 140, false, &|p| {
            p.print_render.glare.active = true;
            p.print_render.glare.percent = percent;
            p.print_render.glare.roughness = roughness;
            p.print_render.glare.blur = blur;
        });
    }
    for (w, h) in [(1, 1), (5, 3), (17, 400), (1031, 517)] {
        run(&format!("size-{w}x{h}"), w, h, false, &|_| {});
        run(&format!("size-{w}x{h}-lut"), w, h, false, &|p| {
            p.settings.use_enlarger_lut = true;
            p.settings.use_scanner_lut = true;
        });
    }
    for (tag, preflash, lut) in [("", 0.0, false), ("-flash", 0.03, false), ("-lut", 0.0, true)] {
        run(&format!("odd{tag}"), 210, 140, true, &|p| {
            p.enlarger.preflash_exposure = preflash;
            p.settings.use_enlarger_lut = lut;
            p.settings.use_scanner_lut = lut;
        });
    }
    run("odd-negscan", 210, 140, true, &|p| p.io.scan_film = true);
    run("blur-odd", 210, 140, true, &|p| p.scanner.lens_blur = 0.8);
    for (tag, w, h, odd) in [("", 210, 140, false), ("-odd", 210, 140, true), ("-tall", 17, 400, false), ("-tiny", 5, 3, false)] {
        run(&format!("diffusion{tag}"), w, h, odd, &|p| {
            p.enlarger.diffusion_filter.active = true;
            p.enlarger.print_exposure = 1.3;
        });
    }
    for odd in [false, true] {
        run(if odd { "chroma-odd" } else { "chroma" }, 333, 217, odd, &|p| {
            p.io.scan_film = true;
            p.scanner.chroma_noise_reduction = 80.0;
            p.scanner.unsharp_mask = [0.0, 0.0];
        });
    }
}
