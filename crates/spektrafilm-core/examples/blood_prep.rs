//! References for the Blood port of everything around the film simulation
//! (Prep, Post, Image Size, display clip and integer output):
//!
//! `blood_prep stages <list> <out-dir>`: one function per line, `<name>
//! kind=<kind> key=value...`, with `<name>.in.f32`, `<name>.out.f32` and
//! `<name>.txt` (`ok <w> <h>` or `err <message>`).
//! `blood_prep renders <list> <data-dir> <out-dir>`: whole CPU renders.
//! `blood_prep time <w> <h> <data-dir> <reps>`: timings.
use spektrafilm_core::params::{
    ConvertCastChannel, ConvertCastFit, LabAutoBalance, LabScannerModel, OutputAdaptation, ROUTE_CONVERT_PRINT, RuntimeParams, SpectralBoundary,
};
use spektrafilm_core::pipeline::{Pipeline, clip_to_display};
use spektrafilm_core::{blood_ref, profile};
use spektrafilm_gpu::cpu_backend::CpuBackend;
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

fn matrix(v: &str) -> [[f64; 3]; 3] {
    let m: [f64; 9] = arr(v);
    [[m[0], m[1], m[2]], [m[3], m[4], m[5]], [m[6], m[7], m[8]]]
}

/// Gradients, coloured patches, speculars, fine texture, edges and black,
/// linear light with a few negatives. `kind` adds NaN and infinities.
fn scene(w: u32, h: u32, seed: u64, kind: &str) -> ImageBuf {
    let mut img = ImageBuf::new(w, h);
    let mut s = 0x2545_f491_4f6c_dd1du64 ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 40) as f32 / (1u32 << 24) as f32
    };
    let phase = next() * 6.0;
    let level = 0.5 + next() * 3.0;
    for y in 0..h {
        for x in 0..w {
            let n = next();
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let base = 0.004 * 2f32.powf(9.0 * u) * level;
            let tex = 1.0 + 0.25 * ((x as f32 * 0.9 + phase).sin() * (y as f32 * 0.7).cos()) + 0.1 * (n - 0.5);
            let cell = (u * 12.0) as u32 + 12 * (v * 8.0) as u32 + seed as u32 % 7;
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
            if cell % 11 == 0 && dx * dx + dy * dy < 0.02 {
                c = [24.0, 21.0, 16.0];
            }
            if cell % 13 == 5 {
                c = [0.0; 3];
            }
            match kind {
                // Encoded values around [0, 1] with both kinds of excess.
                "enc" => c = [n * 1.3 - 0.15, next() * 1.3 - 0.15, (u + v) * 0.7 - 0.2],
                "nan" if n < 0.01 => c[(n * 300.0) as usize % 3] = f32::NAN,
                "inf" if n < 0.01 => c[(n * 300.0) as usize % 3] = if n < 0.005 { f32::INFINITY } else { f32::NEG_INFINITY },
                "huge" if n < 0.01 => c[(n * 300.0) as usize % 3] = if n < 0.005 { 3e38 } else { -1e30 },
                "denorm" => c = c.map(|v| v * 1e-39),
                "black" => c = [0.0; 3],
                "negative" => c = c.map(|v| v - level * 0.1),
                _ => {}
            }
            img.set(x, y, c.map(|v| v as _));
        }
    }
    img
}

fn bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// One setting of `RuntimeParams`; `film`, `paper`, `w` and `h` are the
/// caller's. Returns false for an unknown key.
#[allow(clippy::too_many_lines)]
fn setting(p: &mut RuntimeParams, k: &str, v: &str) -> bool {
    let text = v.replace('_', " ");
    let f = || v.parse::<f64>().unwrap();
    let s = || v.parse::<f32>().unwrap();
    let b = v == "1";
    match k {
        "film" | "paper" | "w" | "h" => {}
        // Prep, Post, Image Size.
        "xev" => p.prep.exposure_ev = s(),
        "hl" => p.prep.highlights = s(),
        "sh" => p.prep.shadows = s(),
        "co" => p.prep.contrast = s(),
        "li" => p.prep.lift = s(),
        "ga" => p.prep.gain = s(),
        "cb" => p.prep.color_boost = s(),
        "sa" => p.prep.saturation = s(),
        "md" => p.prep.midtone_detail = s(),
        "pbr" => p.post.brightness = s(),
        "pco" => p.post.contrast = s(),
        "pwh" => p.post.whites = s(),
        "pbl" => p.post.blacks = s(),
        "psa" => p.post.saturation = s(),
        "uf" => p.io.upscale_factor = s(),
        "long" => p.io.photo_long_side_px = Some(v.parse().unwrap()),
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
        // The lab scanner and the convert route.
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
        _ => return false,
    }
    true
}

struct Line<'a> {
    name: &'a str,
    keys: Vec<(&'a str, &'a str)>,
}

impl<'a> Line<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let mut tokens = line.split_whitespace();
        let name = tokens.next()?;
        Some(Self { name, keys: tokens.map(|t| t.split_once('=').expect("key=value")).collect() })
    }
    fn get(&self, key: &str) -> Option<&'a str> {
        self.keys.iter().rev().find(|(k, _)| *k == key).map(|(_, v)| *v)
    }
    fn num<T: std::str::FromStr>(&self, key: &str, or: T) -> T
    where
        T::Err: std::fmt::Debug,
    {
        self.get(key).map_or(or, |v| v.parse().unwrap())
    }
}

/// One function on one image.
fn stage(line: &Line, input: &ImageBuf) -> Result<(u32, u32, Vec<f32>), String> {
    let kind = line.get("kind").unwrap();
    let mut p = RuntimeParams::default();
    for (k, v) in &line.keys {
        if !matches!(*k, "kind" | "img" | "seed" | "ae" | "wb" | "ps" | "gain_blurs" | "gain_usm" | "gain_bands") {
            assert!(setting(&mut p, k, v), "unknown key {k}");
        }
    }
    let wb = line.get("wb").map(matrix);
    let image = |out: ImageBuf| (out.width, out.height, out.data);
    Ok(match kind {
        "prep" => {
            let mut img = input.clone();
            spektrafilm_core::prep::apply_linear(&mut img, &p.prep, &p.io.input_color_space)?;
            image(img)
        }
        "prepare" => image(blood_ref::blood_prep_prepare_input_from(input, &p, line.num("ae", 0.0), wb)?),
        "post" => {
            // `Pipeline::apply_post`.
            let mut img = input.clone();
            if !p.post.is_identity() {
                let encoded = p.io.output_cctf_encoding;
                clip_to_display(&mut img, encoded);
                spektrafilm_core::post::PostProcess::new(&p.post, encoded, &p.io.output_color_space).apply(&mut img);
            }
            image(img)
        }
        "resize" => {
            let (img, _) = spektrafilm_core::image_size::prepare(input.clone(), &mut p, None).map_err(|e| e.to_string())?;
            image(img)
        }
        "meter" => image(spektrafilm_core::stages::filming::metering_preview_with_matrix(input, wb)),
        "wb" => {
            let mut img = input.clone();
            spektrafilm_io::apply_wb_image(&mut img, &wb.unwrap());
            image(img)
        }
        "clip" => {
            let mut img = input.clone();
            clip_to_display(&mut img, p.io.output_cctf_encoding);
            image(img)
        }
        // The writers' quantisation (`save.rs` `quantize_u8`/`_u16`, private
        // there), after the export's clip; the integers as f32.
        "quant8" | "quant16" => {
            let mut img = input.clone();
            clip_to_display(&mut img, p.io.output_cctf_encoding);
            let out = img.data.iter().map(|&v| {
                if kind == "quant8" {
                    (v.clamp(0.0, 1.0) * 255.0).round_ties_even() as u8 as f32
                } else {
                    (v.clamp(0.0, 1.0) * 65535.0).round_ties_even() as u16 as f32
                }
            });
            (img.width, img.height, out.collect())
        }
        // `preview_scale::noise_gain`, the f64 as its two f32 halves' bits.
        "gain" => {
            let list = |key: &str| -> Vec<f64> {
                line.get(key).map_or(Vec::new(), |v| v.split(',').map(|x| x.parse().unwrap()).collect())
            };
            let usm = list("gain_usm");
            let bands = list("gain_bands");
            let filters = spektrafilm_model::preview_scale::NoiseFilters {
                blurs: list("gain_blurs"),
                unsharp: usm.chunks(2).map(|c| [c[0], c[1]]).collect(),
                bands: if bands.is_empty() {
                    Vec::new()
                } else {
                    let (ms, step, w) = (bands[0], bands[1], [bands[2], bands[3], bands[4]]);
                    vec![(w[0], vec![]), (w[1], vec![ms]), (w[2], vec![ms, step])]
                },
            };
            let g = spektrafilm_model::preview_scale::noise_gain(&filters, line.num("ps", 1.0));
            let bits = g.to_bits();
            (2, 1, vec![f32::from_bits(bits as u32), f32::from_bits((bits >> 32) as u32)])
        }
        other => panic!("unknown kind {other}"),
    })
}

fn stages(list: &str, out: &Path) {
    for text in std::fs::read_to_string(list).unwrap().lines() {
        let Some(line) = Line::parse(text) else { continue };
        let input = scene(line.num("w", 24), line.num("h", 16), line.num("seed", 1), line.get("img").unwrap_or("scene"));
        std::fs::write(out.join(format!("{}.in.f32", line.name)), bytes(&input.data)).unwrap();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stage(&line, &input)));
        let status = match done {
            Ok(Ok((w, h, data))) => {
                std::fs::write(out.join(format!("{}.out.f32", line.name)), bytes(&data)).unwrap();
                format!("ok {w} {h}")
            }
            Ok(Err(e)) => format!("err {e}"),
            Err(_) => "panic".into(),
        };
        std::fs::write(out.join(format!("{}.txt", line.name)), status).unwrap();
    }
}

/// The pipeline a line asks for.
fn pipeline(line: &Line, data: &Path) -> Result<Pipeline, String> {
    let mut p = RuntimeParams::default();
    for (k, v) in &line.keys {
        if !matches!(*k, "wb" | "ps" | "img" | "seed") {
            assert!(setting(&mut p, k, v), "unknown key {k}");
        }
    }
    let load = |key: &str, or: &str| {
        profile::load_profile_by_name(data, line.get(key).unwrap_or(or)).map_err(|e| e.to_string())
    };
    let pipe = Pipeline::new_with_spectral(load("film", "kodak_portra_400")?, load("paper", "kodak_portra_endura")?, p, data)
        .map_err(|e| e.to_string())?;
    Ok(pipe.with_input_wb_matrix(line.get("wb").map(matrix)).with_pixel_scale(line.num("ps", 1.0)))
}

fn renders(list: &str, data: &Path, out: &Path) {
    for text in std::fs::read_to_string(list).unwrap().lines() {
        let Some(line) = Line::parse(text) else { continue };
        let input = scene(line.num("w", 24), line.num("h", 16), line.num("seed", 1), line.get("img").unwrap_or("scene"));
        std::fs::write(out.join(format!("{}.in.f32", line.name)), bytes(&input.data)).unwrap();
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<ImageBuf, String> {
            let pipe = pipeline(&line, data)?;
            Ok(pipe.try_process_with_backend(input.clone(), &CpuBackend).map_err(|e| e.to_string())?.0)
        }));
        let status = match done {
            Ok(Ok(img)) => {
                std::fs::write(out.join(format!("{}.out.f32", line.name)), bytes(&img.data)).unwrap();
                format!("ok {} {}", img.width, img.height)
            }
            Ok(Err(e)) => format!("err {e}"),
            Err(_) => "panic".into(),
        };
        std::fs::write(out.join(format!("{}.txt", line.name)), status).unwrap();
    }
}

/// The settings `time` adds to the default render, by name.
const TIMED: [(&str, &str); 8] = [
    ("plain", ""),
    ("exposure", "xev=0.5"),
    ("highlights", "hl=-80"),
    ("controls", "sh=40 co=25 li=-10 ga=15 cb=30 sa=-12 md=45"),
    ("prep", "xev=0.45 hl=-65 sh=40 co=25 li=-10 ga=15 cb=30 sa=-12 md=45"),
    ("post", "pbr=20 pco=25 pwh=-10 pbl=5 psa=15"),
    ("enlarge", "uf=1.5"),
    ("reduce", "long=1200"),
];

fn time(w: u32, h: u32, data: &Path, reps: usize, only: &str) {
    let input = scene(w, h, 1, "scene");
    let encoded = scene(w, h, 1, "enc");
    for (name, keys) in TIMED {
        if !only.is_empty() && !only.split(',').any(|o| o == name) {
            continue;
        }
        let text = format!("{name} {keys}");
        let line = Line::parse(&text).unwrap();
        let pipe = pipeline(&line, data).unwrap();
        let mut p = pipe.params.clone();
        let mut stage_ms = Vec::new();
        let mut total_ms = Vec::new();
        for _ in 0..reps {
            // The feature's own function, on a copy made outside the timing.
            match name {
                "plain" => {}
                "post" => {
                    let mut img = encoded.clone();
                    let t = std::time::Instant::now();
                    clip_to_display(&mut img, true);
                    spektrafilm_core::post::PostProcess::new(&p.post, true, "sRGB").apply(&mut img);
                    stage_ms.push(t.elapsed().as_secs_f64() * 1e3);
                }
                "enlarge" | "reduce" => {
                    let copy = input.clone();
                    let mut q = p.clone();
                    let t = std::time::Instant::now();
                    let out = spektrafilm_core::image_size::prepare(copy, &mut q, None).unwrap().0;
                    stage_ms.push(t.elapsed().as_secs_f64() * 1e3);
                    drop(out);
                }
                _ => {
                    let mut img = input.clone();
                    let t = std::time::Instant::now();
                    spektrafilm_core::prep::apply_linear(&mut img, &p.prep, &p.io.input_color_space).unwrap();
                    stage_ms.push(t.elapsed().as_secs_f64() * 1e3);
                }
            }
            let copy = input.clone();
            let t = std::time::Instant::now();
            let out = pipe.process(copy, &CpuBackend);
            total_ms.push(t.elapsed().as_secs_f64() * 1e3);
            drop(out);
        }
        p.post = Default::default();
        let show = |v: &[f64]| v.iter().map(|x| format!("{x:.1}")).collect::<Vec<_>>().join(" ");
        println!("{name} stage {}", show(&stage_ms));
        println!("{name} total {}", show(&total_ms));
    }
}

/// The tone graph (`tone_curve.rs`) of each line, every value as its bits.
fn tones(list: &str, data: &Path, out: &Path) {
    use spektrafilm_core::tone_curve;
    for text in std::fs::read_to_string(list).unwrap().lines() {
        let Some(line) = Line::parse(text) else { continue };
        let mut p = RuntimeParams::default();
        for (k, v) in &line.keys {
            if !matches!(*k, "count" | "bins" | "hev" | "seed") {
                assert!(setting(&mut p, k, v), "unknown key {k}");
            }
        }
        let load = |key: &str, or: &str| profile::load_profile_by_name(data, line.get(key).unwrap_or(or)).unwrap();
        let pipe = Pipeline::new_with_spectral(
            load("film", "kodak_portra_400"),
            load("paper", "kodak_portra_endura"),
            tone_curve::tone_params(&p),
            data,
        )
        .unwrap();
        let curve = tone_curve::tone_curve(&pipe, line.num("count", 64));
        let mut all: Vec<u64> = Vec::new();
        all.extend(curve.film.iter().flatten().map(|v| v.to_bits()));
        all.extend(curve.paper.iter().flatten().flatten().map(|v| v.to_bits()));
        all.extend(curve.rgb.iter().flatten().map(|v| v.to_bits()));
        let stops = tone_curve::raw_stops(&scene(24, 16, line.num("seed", 1), "scene"));
        all.extend(stops.iter().flatten().map(|v| u64::from(v.to_bits())));
        let counts = tone_curve::film_histogram(&stops, line.num("hev", 0.0), line.num("bins", 64));
        all.extend(counts.iter().flatten().map(|&v| u64::from(v)));
        let text: String = all.iter().map(|v| format!("{v}\n")).collect();
        std::fs::write(out.join(format!("{}.rust.txt", line.name)), text).unwrap();
        std::fs::write(out.join(format!("{}.in.f32", line.name)), bytes(&scene(24, 16, line.num("seed", 1), "scene").data)).unwrap();
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("stages") => stages(&a[2], Path::new(&a[3])),
        Some("renders") => renders(&a[2], Path::new(&a[3]), Path::new(&a[4])),
        Some("tone") => tones(&a[2], Path::new(&a[3]), Path::new(&a[4])),
        Some("time") => time(
            a[2].parse().unwrap(),
            a[3].parse().unwrap(),
            Path::new(&a[4]),
            a[5].parse().unwrap(),
            a.get(6).map_or("", String::as_str),
        ),
        _ => panic!("usage: blood_prep stages|renders|time ..."),
    }
}
