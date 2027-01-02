//! `blood_lab <list> <data-dir> <out-dir>`: `blood_sweep` with the lab
//! scanner, the convert route and scanned negatives. One `<name> key=value...`
//! per line; `spike=1` puts NaN, infinities and negatives into the input.
use spektrafilm_core::params::{OutputAdaptation, RuntimeParams, SpectralBoundary};
use spektrafilm_core::{blood_ref, pipeline::Pipeline, profile};
use spektrafilm_core::params::{ConvertCastChannel, ConvertCastFit, LabAutoBalance, LabScannerModel, ROUTE_CONVERT_PRINT};
use spektrafilm_math::image::ImageBuf;
use std::path::Path;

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

/// A scanned negative: greys and colours from dark to light through an orange
/// mask, each channel with its own gamma (`n[0..3]`), over `n[3]` decades with
/// `n[4]` of texture.
fn negative_scene(w: u32, h: u32, n: [f32; 5]) -> ImageBuf {
    let mut img = ImageBuf::new(w, h);
    let mut s = 0x9e37_79b9_97f4_a7c1u64;
    for y in 0..h {
        for x in 0..w {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            let noise = (s >> 40) as f32 / (1u32 << 24) as f32 - 0.5;
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let cell = (u * 16.0) as u32 + 16 * (v * 12.0) as u32;
            let level = ((cell.wrapping_mul(2654435761) >> 8) % 1000) as f32 / 1000.0 + n[4] * noise;
            let mut e = [level; 3];
            match cell % 9 {
                1 => e[0] += 0.4,
                2 => e[1] += 0.3,
                3 => e[2] += 0.35,
                _ => {}
            }
            let mask = [0.85f32, 0.45, 0.28];
            let mut c = [0.0f32; 3];
            for k in 0..3 {
                c[k] = mask[k] * 10f32.powf(-n[k] * e[k] * n[3]);
            }
            if u < 0.04 {
                c = mask;
            }
            img.set(x, y, c.map(|v| v as _));
        }
    }
    img
}

/// The automatic balance of `img`, as `check-auto` compares it.
#[allow(clippy::too_many_arguments)]
fn auto_case(
    dir: &Path,
    data: &Path,
    film: &str,
    paper: &str,
    p: &RuntimeParams,
    img: &ImageBuf,
    bounds: [f64; 4],
    point: [f64; 2],
    load: &dyn Fn(&str) -> Result<profile::Profile, String>,
) -> Result<(), String> {
    use spektrafilm_core::negative::{self, FrameReading, PictureBounds};
    let frame = negative::analysis_frame(img);
    let b = PictureBounds::new(bounds)?;
    let reading = FrameReading::new(load(film)?, load(paper)?, p, data, &frame)?;
    let bits = |v: f64| v.to_bits();
    let settings = |r: Result<negative::PrintSettings, String>| match r {
        Ok(v) => format!("{} {} {}", bits(v.m_filter_shift), bits(v.y_filter_shift), bits(v.print_exposure)),
        Err(_) => "error".into(),
    };
    let channel = |c: &ConvertCastChannel| format!("{} {} {} {} {}", bits(c.d_mid), bits(c.a), bits(c.b), bits(c.u_lo), bits(c.u_hi));
    let cast = reading.cast(&b);
    let mut text = format!("cast {} {} {}\n", bits(cast.confidence), channel(&cast.r), channel(&cast.b));
    text += &format!("auto {}\n", settings(reading.auto_print(load(film)?, load(paper)?, p, data, &b)));
    let exposure = reading.print_exposure(load(film)?, load(paper)?, p, data, &b);
    text += &format!("exposure {}\n", exposure.map_or_else(|_| "error".into(), |v| bits(v).to_string()));
    text += &format!("neutral {}\n", settings(negative::neutral_balance(load(film)?, load(paper)?, p, data)));
    text += &format!("point {}\n", settings(negative::neutral_print(load(film)?, load(paper)?, p, data, &frame, (point[0], point[1]))));
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("params.txt"), format!("size {} {}\n", img.width, img.height)).map_err(|e| e.to_string())?;
    let bytes: Vec<u8> = img.data.iter().flat_map(|v| (*v as f32).to_le_bytes()).collect();
    std::fs::write(dir.join("in.f32"), bytes).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("auto.txt"), text).map_err(|e| e.to_string())
}

/// `a,b,c`.
fn arr<T: std::str::FromStr + Copy + Default, const N: usize>(v: &str) -> [T; N]
where
    T::Err: std::fmt::Debug,
{
    let mut out = [T::default(); N];
    for (o, part) in out.iter_mut().zip(v.split(',')) {
        *o = part.parse().unwrap();
    }
    out
}

/// `blood_lab flat <out-dir> <count> <seed>`: light frames, scans and what
/// `flat_field` makes of them.
fn flat_cases(out: &Path, count: u32, seed: u64) {
    use spektrafilm_core::flat_field::{FlatField, Shot};
    use std::fmt::Write;
    let mut s = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut next = move |n: u64| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 11) % n
    };
    let write = |dir: &Path, name: &str, img: &ImageBuf| {
        let bytes: Vec<u8> = img.data.iter().flat_map(|v| (*v as f32).to_le_bytes()).collect();
        std::fs::write(dir.join(name), bytes).unwrap();
    };
    for case in 0..count {
        let dir = out.join(format!("flat{case:04}"));
        std::fs::create_dir_all(&dir).unwrap();
        let side = |next: &mut dyn FnMut(u64) -> u64| match next(10) {
            0 => 1 + next(5) as u32,
            1 => 250 + next(12) as u32,
            2 => 300 + next(500) as u32,
            _ => 2 + next(90) as u32,
        };
        let (lw, lh) = (side(&mut next), side(&mut next));
        let (sw, sh) = if next(3) == 0 { (side(&mut next), side(&mut next)) } else { (lw, lh) };
        let kind = next(20);
        let mut light = ImageBuf::new(lw, lh);
        for y in 0..lh {
            for x in 0..lw {
                let (u, v) = (x as f32 / lw as f32 - 0.5, y as f32 / lh as f32 - 0.4);
                let mut c = [1.0, 0.9, 0.8].map(|g: f32| g * (0.9 - (u * u + v * v)) * (0.9 + next(1000) as f32 / 5000.0));
                if next(200) == 0 {
                    c = [0.0, -0.3, 4.0];
                }
                if kind == 0 {
                    c = [0.0; 3];
                } else if kind == 1 {
                    c[1] = if next(2) == 0 { -0.0 } else { -0.2 };
                } else if kind == 2 && next(500) == 0 {
                    c[2] = f32::NAN;
                } else if kind == 3 {
                    c = c.map(|v| v * if x < lw / 2 { 0.01 } else { 1.0 });
                }
                light.set(x, y, c.map(|v| v as _));
            }
        }
        let mut scan = ImageBuf::new(sw, sh);
        for v in scan.data.iter_mut() {
            *v = match next(60) {
                0 => -0.25,
                1 => 3.5,
                2 => 0.0,
                _ => next(1_000_000) as f32 / 1_000_000.0,
            } as _;
        }
        let shot = |next: &mut dyn FnMut(u64) -> u64| {
            let name = |i: u64, what: &str| (i > 0).then(|| format!("{what}{i}"));
            Shot {
                camera: name(next(12).saturating_sub(10), "cam"),
                lens: name(next(12).saturating_sub(10), "lens"),
                f_number: [None, Some(2.8), Some(2.82), Some(8.0), Some(8.0), Some(5.6)][if next(3) == 0 { next(6) } else { 4 } as usize],
                focal_length: [None, Some(50.0), Some(60.0), Some(60.3)][if next(4) == 0 { next(4) } else { 2 } as usize],
                orientation: if next(2) == 0 { 1 } else { 1 + next(8) as u16 },
            }
        };
        let light_shot = shot(&mut next);
        let scan_shot = shot(&mut next);
        let space = ["sRGB", "ProPhoto RGB", "Adobe RGB (1998)", "ITU-R BT.2020", "ACES2065-1", "DCI-P3"][next(6) as usize];
        let decoding = next(3) != 0;
        let mut p = RuntimeParams::default();
        p.io.input_color_space = space.into();
        p.io.input_cctf_decoding = decoding;
        let mut text = String::new();
        writeln!(text, "light_size {lw} {lh}\nscan_size {sw} {sh}\nspace {}\ndecoding {}", space.replace(' ', "_"), decoding as u8).unwrap();
        for (who, shot) in [("light", &light_shot), ("scan", &scan_shot)] {
            writeln!(text, "{who}_camera {}", shot.camera.as_deref().unwrap_or("none")).unwrap();
            writeln!(text, "{who}_lens {}", shot.lens.as_deref().unwrap_or("none")).unwrap();
            writeln!(text, "{who}_f {:?}", shot.f_number.unwrap_or(0.0)).unwrap();
            writeln!(text, "{who}_focal {:?}", shot.focal_length.unwrap_or(0.0)).unwrap();
            writeln!(text, "{who}_orientation {}", shot.orientation).unwrap();
        }
        std::fs::write(dir.join("params.txt"), text).unwrap();
        write(&dir, "light.f32", &light);
        write(&dir, "scan.f32", &scan);
        match FlatField::from_light(&light, light_shot) {
            Err(reason) => std::fs::write(dir.join("message.txt"), reason).unwrap(),
            Ok(flat) => {
                std::fs::write(dir.join("message.txt"), flat.mismatch(&scan_shot, (sw, sh)).unwrap_or_default()).unwrap();
                write(&dir, "field.f32", flat.field());
                flat.divide(&mut scan, &scan_shot, &p);
                write(&dir, "out.f32", &scan);
            }
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() == 5 && a[1] == "flat" {
        return flat_cases(Path::new(&a[2]), a[3].parse().unwrap(), a[4].parse().unwrap());
    }
    let [_, list, data, out] = &a[..] else { panic!("usage: blood_sweep <list> <data-dir> <out-dir>") };
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let mut p = RuntimeParams::default();
        let (mut film, mut paper) = ("kodak_portra_400".to_string(), "kodak_portra_endura".to_string());
        let (mut w, mut h) = (24u32, 16u32);
        let mut spike = false;
        let mut balance = false;
        let mut reps = 0u32;
        let mut auto = false;
        let mut neg: Option<[f32; 5]> = None;
        let mut bounds = [0.1f64, 0.1, 0.9, 0.9];
        let mut point = [0.5f64, 0.5];
        for t in tokens {
            let (k, v) = t.split_once('=').expect("key=value");
            let text = v.replace('_', " ");
            let f = || v.parse::<f64>().unwrap();
            let s = || v.parse::<f32>().unwrap();
            let b = v == "1";
            match k {
                "film" => film = v.into(),
                "paper" => paper = v.into(),
                "w" => w = v.parse().unwrap(),
                "h" => h = v.parse().unwrap(),
                "in" => p.io.input_color_space = text,
                "out" => p.io.output_color_space = text,
                "scan_film" => p.io.scan_film = b,
                "method" => p.settings.rgb_to_raw_method = v.into(),
                "window" => p.settings.apply_hanatos2025_adaptation_window = b,
                "cat16" => p.settings.use_cat16 = b,
                "direct" => p.settings.output_adaptation = if b { OutputAdaptation::Direct } else { OutputAdaptation::ViaD65 },
                "guard" => p.settings.spectral_boundary = if b { SpectralBoundary::Guard } else { SpectralBoundary::Upstream },
                "neutral_db" => p.settings.neutral_print_filters_from_database = b,
                "preview" => p.settings.preview_mode = b,
                "ig" => p.io.input_gamut_compress.algorithm = v.into(),
                "boundary" => p.io.input_gamut_compress.boundary = text.replace(' ', "_"),
                "center" => p.io.input_gamut_compress.center = v.into(),
                "detail" => p.io.input_gamut_compress.hull_detail = f(),
                "iknee" => p.io.input_gamut_compress.knee = [s(), 1.0, 1.2],
                "og" => p.io.output_gamut_compress.algorithm = v.replace("aces", "aces_rgc"),
                "lightness" => p.io.output_gamut_compress.lightness_compression = None,
                "filter" => p.camera.color_filter = v.into(),
                "ev" => p.camera.exposure_compensation_ev = s(),
                "auto" => p.camera.auto_exposure = b,
                "meter" => p.camera.auto_exposure_method = v.into(),
                "format" => p.camera.film_format_mm = s(),
                "illum" => p.enlarger.illuminant = v.into(),
                "mshift" => p.enlarger.m_filter_shift = s(),
                "yshift" => p.enlarger.y_filter_shift = s(),
                "cn" => p.enlarger.c_filter_neutral = s(),
                "mn" => p.enlarger.m_filter_neutral = s(),
                "yn" => p.enlarger.y_filter_neutral = s(),
                "preflash" => p.enlarger.preflash_exposure = s(),
                "preflash_m" => p.enlarger.preflash_m_filter_shift = s(),
                "preflash_y" => p.enlarger.preflash_y_filter_shift = s(),
                "comp" => p.enlarger.print_exposure_compensation = b,
                "norm" => p.enlarger.normalize_print_exposure = b,
                "white" => p.scanner.white_correction = b,
                "black" => p.scanner.black_correction = b,
                "wlevel" => p.scanner.white_level = s(),
                "blevel" => p.scanner.black_level = s(),
                "scan_blur" => p.scanner.lens_blur = s(),
                "usm" => p.scanner.unsharp_mask = [s(), 0.7],
                "chroma" => p.scanner.chroma_noise_reduction = s(),
                "chroma_radius" => p.scanner.chroma_noise_radius_um = s(),
                "grain" => p.film_render.grain.amount = f(),
                "luma" => p.film_render.grain.luma_grain = f(),
                "clump_range" => p.film_render.grain.clump_range = f(),
                "morph" => {
                    let m = &mut p.film_render.density_curves_morph;
                    m.active = true;
                    m.gamma_factor = f();
                    m.gamma_factor_fast = 1.15;
                    m.gamma_factor_slow = 0.85;
                    m.gamma_factor_red = 1.05;
                    m.gamma_factor_blue = 0.9;
                }
                "exhaust" => {
                    p.film_render.density_curves_morph.active = true;
                    p.film_render.density_curves_morph.developer_exhaustion = f();
                }
                "pmorph" => {
                    let m = &mut p.print_render.density_curves_morph;
                    m.active = true;
                    m.gamma_factor = f();
                    m.developer_exhaustion = 0.35;
                }
                "dev" => p.film_render.development_time = Some(f()),
                "pdev" => p.print_render.development_time = Some(f()),
                "dir_amount" => p.film_render.dir_couplers.amount = f(),
                "base_scale" => p.film_render.base.scale = f(),
                "tilt" => p.film_render.base.tilt = f(),
                "base_cyan" => p.film_render.base.cyan = f(),
                "pbase_scale" => p.print_render.base.scale = f(),
                "pbase_yellow" => p.print_render.base.yellow = f(),
                // The rest of the settings.
                "cctf_in" => p.io.input_cctf_decoding = b,
                "cctf_out" => p.io.output_cctf_encoding = b,
                "lens_um" => p.camera.lens_blur_um = s(),
                "pe" => p.enlarger.print_exposure = s(),
                "elut" => p.settings.use_enlarger_lut = b,
                "slut" => p.settings.use_scanner_lut = b,
                "lutres" => p.settings.lut_resolution = v.parse().unwrap(),
                "cdf" => p.camera.diffusion_filter.active = b,
                "cdf_family" => p.camera.diffusion_filter.filter_family = v.into(),
                "cdf_strength" => p.camera.diffusion_filter.strength = s(),
                "cdf_spatial_scale" => p.camera.diffusion_filter.spatial_scale = s(),
                "cdf_halo_warmth" => p.camera.diffusion_filter.halo_warmth = s(),
                "cdf_core_intensity" => p.camera.diffusion_filter.core_intensity = s(),
                "cdf_core_size" => p.camera.diffusion_filter.core_size = s(),
                "cdf_halo_intensity" => p.camera.diffusion_filter.halo_intensity = s(),
                "cdf_halo_size" => p.camera.diffusion_filter.halo_size = s(),
                "cdf_bloom_intensity" => p.camera.diffusion_filter.bloom_intensity = s(),
                "cdf_bloom_size" => p.camera.diffusion_filter.bloom_size = s(),
                "edf" => p.enlarger.diffusion_filter.active = b,
                "edf_family" => p.enlarger.diffusion_filter.filter_family = v.into(),
                "edf_strength" => p.enlarger.diffusion_filter.strength = s(),
                "edf_spatial_scale" => p.enlarger.diffusion_filter.spatial_scale = s(),
                "edf_halo_warmth" => p.enlarger.diffusion_filter.halo_warmth = s(),
                "edf_core_intensity" => p.enlarger.diffusion_filter.core_intensity = s(),
                "edf_core_size" => p.enlarger.diffusion_filter.core_size = s(),
                "edf_halo_intensity" => p.enlarger.diffusion_filter.halo_intensity = s(),
                "edf_halo_size" => p.enlarger.diffusion_filter.halo_size = s(),
                "edf_bloom_intensity" => p.enlarger.diffusion_filter.bloom_intensity = s(),
                "edf_bloom_size" => p.enlarger.diffusion_filter.bloom_size = s(),
                "fg" => p.film_render.glare.active = b,
                "fg_percent" => p.film_render.glare.percent = s(),
                "fg_roughness" => p.film_render.glare.roughness = s(),
                "fg_blur" => p.film_render.glare.blur = s(),
                "pg" => p.print_render.glare.active = b,
                "pg_percent" => p.print_render.glare.percent = s(),
                "pg_roughness" => p.print_render.glare.roughness = s(),
                "pg_blur" => p.print_render.glare.blur = s(),
                "hal" => p.film_render.halation.active = b,
                "scatter_amount" => p.film_render.halation.scatter_amount = f(),
                "scatter_spatial_scale" => p.film_render.halation.scatter_spatial_scale = f(),
                "halation_amount" => p.film_render.halation.halation_amount = f(),
                "halation_spatial_scale" => p.film_render.halation.halation_spatial_scale = f(),
                "scatter_core_um" => p.film_render.halation.scatter_core_um = arr::<f64, 3>(v),
                "scatter_tail_um" => p.film_render.halation.scatter_tail_um = arr::<f64, 3>(v),
                "scatter_tail_weight" => p.film_render.halation.scatter_tail_weight = arr::<f64, 3>(v),
                "boost_ev" => p.film_render.halation.boost_ev = s(),
                "boost_range" => p.film_render.halation.boost_range = s(),
                "protect_ev" => p.film_render.halation.protect_ev = s(),
                "strength" => p.film_render.halation.halation_strength = Some(arr::<f64, 3>(v)),
                "sigma" => p.film_render.halation.halation_first_sigma_um = Some(arr::<f64, 3>(v)),
                "bounces" => p.film_render.halation.halation_n_bounces = v.parse().unwrap(),
                "decay" => p.film_render.halation.halation_bounce_decay = f(),
                "renorm" => p.film_render.halation.halation_renormalize = b,
                "dir" => p.film_render.dir_couplers.active = b,
                "inhibition_samelayer" => p.film_render.dir_couplers.inhibition_samelayer = f(),
                "inhibition_interlayer" => p.film_render.dir_couplers.inhibition_interlayer = f(),
                "diffusion_size_um" => p.film_render.dir_couplers.diffusion_size_um = f(),
                "diffusion_tail_um" => p.film_render.dir_couplers.diffusion_tail_um = f(),
                "diffusion_tail_weight" => p.film_render.dir_couplers.diffusion_tail_weight = f(),
                "gsame" => p.film_render.dir_couplers.gamma_samelayer_rgb = Some(arr::<f64, 3>(v)),
                "gr_to_gb" => p.film_render.dir_couplers.gamma_interlayer_r_to_gb = Some(arr::<f64, 2>(v)),
                "gg_to_rb" => p.film_render.dir_couplers.gamma_interlayer_g_to_rb = Some(arr::<f64, 2>(v)),
                "gb_to_rg" => p.film_render.dir_couplers.gamma_interlayer_b_to_rg = Some(arr::<f64, 2>(v)),
                "kd" => p.film_render.dir_couplers.langmuir_donor_k_rgb = arr::<f64, 3>(v),
                "kr" => p.film_render.dir_couplers.langmuir_receiver_k_rgb = arr::<f64, 3>(v),
                "gr" => p.film_render.grain.active = b,
                "rms" => p.film_render.grain.rms_granularity = Some(arr::<f64, 3>(v)),
                "dmin" => p.film_render.grain.density_min = Some(arr::<f64, 3>(v)),
                "unif" => p.film_render.grain.uniformity = Some(arr::<f64, 3>(v)),
                "scales" => p.film_render.grain.particle_scale_sublayers = Some(arr::<f64, 3>(v)),
                "g_blur" => p.film_render.grain.blur = f(),
                "g_mult_usm_sigma" => p.film_render.grain.mult_usm_sigma = f(),
                "g_mult_usm_amount" => p.film_render.grain.mult_usm_amount = f(),
                "g_blur_dye_clouds_um" => p.film_render.grain.blur_dye_clouds_um = f(),
                "g_clumping" => p.film_render.grain.clumping = f(),
                "g_sparkle" => p.film_render.grain.sparkle = f(),
                "micro" => p.film_render.grain.micro_structure = arr::<f64, 2>(v),
                "base_on" => p.film_render.base.active = b,
                "base_magenta" => p.film_render.base.magenta = f(),
                "base_yellow" => p.film_render.base.yellow = f(),
                "pbase_on" => p.print_render.base.active = b,
                "pbase_cyan" => p.print_render.base.cyan = f(),
                "pbase_magenta" => p.print_render.base.magenta = f(),
                "fm" => p.film_render.density_curves_morph.active = b,
                "fm_gamma_factor" => p.film_render.density_curves_morph.gamma_factor = f(),
                "fm_gamma_factor_fast" => p.film_render.density_curves_morph.gamma_factor_fast = f(),
                "fm_gamma_factor_slow" => p.film_render.density_curves_morph.gamma_factor_slow = f(),
                "fm_gamma_factor_red" => p.film_render.density_curves_morph.gamma_factor_red = f(),
                "fm_gamma_factor_green" => p.film_render.density_curves_morph.gamma_factor_green = f(),
                "fm_gamma_factor_blue" => p.film_render.density_curves_morph.gamma_factor_blue = f(),
                "fm_developer_exhaustion" => p.film_render.density_curves_morph.developer_exhaustion = f(),
                "pm" => p.print_render.density_curves_morph.active = b,
                "pm_gamma_factor" => p.print_render.density_curves_morph.gamma_factor = f(),
                "pm_gamma_factor_fast" => p.print_render.density_curves_morph.gamma_factor_fast = f(),
                "pm_gamma_factor_slow" => p.print_render.density_curves_morph.gamma_factor_slow = f(),
                "pm_gamma_factor_red" => p.print_render.density_curves_morph.gamma_factor_red = f(),
                "pm_gamma_factor_green" => p.print_render.density_curves_morph.gamma_factor_green = f(),
                "pm_gamma_factor_blue" => p.print_render.density_curves_morph.gamma_factor_blue = f(),
                "pm_developer_exhaustion" => p.print_render.density_curves_morph.developer_exhaustion = f(),
                "oknee" => p.io.output_gamut_compress.knee = arr::<f32, 3>(v),
                "light" => p.io.output_gamut_compress.lightness_compression = Some(arr::<f32, 3>(v)),
                "iknee3" => p.io.input_gamut_compress.knee = arr::<f32, 3>(v),
                "spike" => spike = b,
                "balance" => balance = b,
                "time" => reps = v.parse().unwrap(),
                "autobal" => auto = b,
                "neg" => neg = Some(arr(v)),
                "bounds" => bounds = arr(v),
                "point" => point = arr(v),
                "route" => if b { p.workflow.route = ROUTE_CONVERT_PRINT.into() },
                "cv_illum" => p.film_render.convert.scan_illuminant = v.into(),
                "cv_ev" => p.film_render.convert.exposure_compensation_ev = f(),
                "cv_cal" => p.film_render.convert.calibration = v.into(),
                "cv_cast" => p.film_render.convert.cast_removal = s(),
                "cv_fit" => {
                    let n: [f64; 11] = arr(v);
                    let ch = |a: usize| ConvertCastChannel { d_mid: n[a], a: n[a + 1], b: n[a + 2], u_lo: n[a + 3], u_hi: n[a + 4] };
                    p.film_render.convert.cast_fit = Some(ConvertCastFit { confidence: n[0], r: ch(1), b: ch(6) });
                }
                "lab" => p.lab_scan.active = b,
                "scanner" => p.lab_scan.scanner = LabScannerModel::from_id(v).unwrap(),
                "lauto" => p.lab_scan.auto = LabAutoBalance::from_id(v).unwrap(),
                "kc" => p.lab_scan.keys.c = s(),
                "km" => p.lab_scan.keys.m = s(),
                "ky" => p.lab_scan.keys.y = s(),
                "kd_lab" => p.lab_scan.keys.d = s(),
                "lcontrast" => p.lab_scan.contrast = s(),
                "lmid" => p.lab_scan.midtone_contrast = s(),
                "lhi" => p.lab_scan.highlights = s(),
                "lsh" => p.lab_scan.shadows = s(),
                "lht" => p.lab_scan.hypertone = Some(s()),
                "tgamma" => p.lab_scan.tuning.gamma = Some(s()),
                "twhite" => p.lab_scan.tuning.white = Some(s()),
                "tblack" => p.lab_scan.tuning.black = Some(s()),
                "tshoulder" => p.lab_scan.tuning.shoulder = Some(s()),
                "ttoe" => p.lab_scan.tuning.toe = Some(s()),
                "tsat" => p.lab_scan.tuning.saturation = Some(s()),
                "tdamp" => p.lab_scan.tuning.sat_damping = Some(s()),
                "tskin" => p.lab_scan.tuning.skin_protect = Some(s()),
                "tblue" => p.lab_scan.tuning.blue_protect = Some(s()),
                "tsdesat" => p.lab_scan.tuning.shadow_desat = Some(s()),
                "thdesat" => p.lab_scan.tuning.highlight_desat = Some(s()),
                "tfilm" => p.lab_scan.tuning.sat_in_film = Some(b),
                "tstint" => p.lab_scan.tuning.shadow_tint = Some(arr::<f32, 3>(v)),
                "tmtint" => p.lab_scan.tuning.midtone_tint = Some(arr::<f32, 3>(v)),
                "thtint" => p.lab_scan.tuning.highlight_tint = Some(arr::<f32, 3>(v)),
                other => panic!("unknown key {other}"),
            }
        }
        // A setting Rust refuses (or panics on) is reported and skipped.
        let done = std::panic::catch_unwind(move || -> Result<(), String> {
            let load = |stock: &str| profile::load_profile_by_name(Path::new(data), stock).map_err(|e| e.to_string());
            if auto {
                let mut img = neg.map_or_else(|| scene(w, h), |n| negative_scene(w, h, n));
                if spike {
                    let bad = [f32::NAN, f32::INFINITY, -1.0, -0.0, 1e30, 1e-40];
                    for (i, v) in img.data.iter_mut().enumerate().step_by(17) {
                        *v = bad[(i / 17) % bad.len()] as _;
                    }
                }
                return auto_case(&Path::new(out).join(name), Path::new(data), &film, &paper, &p, &img, bounds, point, &load);
            }
            let shifts = balance.then(|| {
                spektrafilm_core::print_balance::solve_neutral_filter_shifts(
                    load(&film)?, load(&paper)?, &p, Path::new(data), spektrafilm_core::print_balance::MIDGRAY)
            }).transpose()?;
            let mut plain = p.clone();
            plain.lab_scan.active = false;
            plain.workflow = Default::default();
            if p.workflow.converts_film() {
                plain.io.scan_film = false;
            }
            let timed = p.clone();
            let first = std::time::Instant::now();
            let pipe = Pipeline::new_with_spectral(load(&film)?, load(&paper)?, p, Path::new(data)).map_err(|e| e.to_string())?;
            if reps > 0 {
                println!("RUSTTIME {name} first_build {:?}", first.elapsed().as_secs_f64() * 1e3);
            }
            let plain = Pipeline::new_with_spectral(load(&film)?, load(&paper)?, plain, Path::new(data)).map_err(|e| e.to_string())?;
            let mut img = scene(w, h);
            if spike {
                let bad = [f32::NAN, f32::INFINITY, -f32::INFINITY, -1.0, -0.0, 1e30, 1e-40];
                for (i, v) in img.data.iter_mut().enumerate().step_by(5) {
                    *v = bad[(i / 5) % bad.len()] as _;
                }
            }
            let dir = Path::new(out).join(name);
            blood_ref::write(&plain, &img, &dir);
            blood_ref::lab_extra(&pipe, &img, &dir);
            let (mut made, mut ran) = (Vec::new(), Vec::new());
            for _ in 0..reps {
                let copy = img.clone();
                let start = std::time::Instant::now();
                let p = Pipeline::new_with_spectral(load(&film)?, load(&paper)?, timed.clone(), Path::new(data)).map_err(|e| e.to_string())?;
                let built = start.elapsed().as_secs_f64() * 1e3;
                std::hint::black_box(p.process(copy, &spektrafilm_gpu::cpu_backend::CpuBackend));
                made.push(built);
                ran.push(start.elapsed().as_secs_f64() * 1e3 - built);
            }
            if reps > 0 {
                println!("RUSTTIME {name} build {made:?}\nRUSTTIME {name} process {ran:?}");
            }
            if let Some((m, y)) = shifts {
                std::fs::write(dir.join("balance.txt"), format!("{m:?} {y:?}\n")).unwrap();
            }
            Ok(())
        });
        match done {
            Ok(Ok(())) => {}
            Ok(Err(e)) => println!("RUSTERR {name}: {e}"),
            Err(_) => println!("RUSTERR {name}: panic"),
        }
    }
}
