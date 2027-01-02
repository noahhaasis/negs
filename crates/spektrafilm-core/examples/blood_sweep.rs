//! `blood_sweep <list> <data-dir> <out-dir>`: the calibration reference for a
//! list of settings, one `<name> key=value...` per line (`_` stands for a
//! space in values). Each goes to `<out-dir>/<name>` as `blood_ref` writes it,
//! from a tiny image so the pictures stay a few kilobytes.
use spektrafilm_core::params::{OutputAdaptation, RuntimeParams, SpectralBoundary};
use spektrafilm_core::{blood_ref, pipeline::Pipeline, profile};
use spektrafilm_math::image::ImageBuf;
use std::path::Path;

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

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let [_, list, data, out] = &a[..] else { panic!("usage: blood_sweep <list> <data-dir> <out-dir>") };
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let mut p = RuntimeParams::default();
        let (mut film, mut paper) = ("kodak_portra_400".to_string(), "kodak_portra_endura".to_string());
        let (mut w, mut h) = (24u32, 16u32);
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
                other => panic!("unknown key {other}"),
            }
        }
        // A setting Rust refuses (or panics on) is reported and skipped.
        let done = std::panic::catch_unwind(move || -> Result<(), String> {
            let load = |stock: &str| profile::load_profile_by_name(Path::new(data), stock).map_err(|e| e.to_string());
            let pipe = Pipeline::new_with_spectral(load(&film)?, load(&paper)?, p, Path::new(data)).map_err(|e| e.to_string())?;
            let mut img = ImageBuf::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    let v = 0.01 + 0.9 * (x + y * w) as f32 / (w * h) as f32;
                    img.set(x, y, [v, v * 0.8, v * 0.6].map(|c| c as _));
                }
            }
            blood_ref::write(&pipe, &img, &Path::new(out).join(name));
            Ok(())
        });
        match done {
            Ok(Ok(())) => {}
            Ok(Err(e)) => println!("RUSTERR {name}: {e}"),
            Err(_) => println!("RUSTERR {name}: panic"),
        }
    }
}
