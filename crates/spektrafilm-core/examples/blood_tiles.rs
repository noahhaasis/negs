//! References for the Blood port of dodge and burn, heal and tiled rendering.
//!
//! `blood_tiles renders <list> <data-dir> <out-dir>`: whole CPU renders, one
//! `<name> key=value...` per line. The settings are `blood_sweep`'s, plus
//! `scene=<seed>` (the input), `kind=` (nan/inf/...), and `dodge=<list>` as
//! `spektra.dodge.parse` reads it. Writes `params.txt`, the tables, `in.f32`
//! and `out.f32`.
use spektrafilm_core::dodge_burn::{Acts, Adjustment, DodgeBurn};
use spektrafilm_core::params::{
    ConvertCastChannel, ConvertCastFit, LabAutoBalance, LabScannerModel, OutputAdaptation, ROUTE_CONVERT_PRINT, RuntimeParams, SpectralBoundary,
};
use spektrafilm_core::heal::{self, Repair};
use spektrafilm_core::{blood_ref, image_size, pipeline::Pipeline, profile};
use spektrafilm_core::convert::Edge;
use spektrafilm_core::lut_export;
use spektrafilm_math::precision::{from_f64, srgb_decode};
use spektrafilm_core::film_edge;
use spektrafilm_core::pipeline::clip_to_display;
use spektrafilm_core::post::PostProcess;
use spektrafilm_core::prep::TiledPrep;
use spektrafilm_core::tiled_export::{
    export_tiled_to_file_with_progress, needs_grain_usm_pass, quantize_scalar_u16, usm_totals_to_f32, ExportFinish,
    ExportSource, TileGrid, TileSpec,
};
use spektrafilm_math::edge_mask::EdgeGuide;
use spektrafilm_gpu::cpu_backend::CpuBackend;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::light_mask::{Shape, Stroke};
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

fn adjustments(v: &[f64]) -> Vec<Adjustment> {
    let mut at = 1;
    let mut next = || {
        at += 1;
        v[at - 1]
    };
    let count = v[0] as usize;
    (0..count)
        .map(|_| {
            let stops = next();
            let on = next() != 0.0;
            let acts = if next() != 0.0 { Acts::Print } else { Acts::Unknown };
            let edges = next() != 0.0;
            let shape = match next() as u32 {
                0 => {
                    let n = next() as usize;
                    Shape::Brush {
                        strokes: (0..n)
                            .map(|_| {
                                let (radius, softness, erase) = (next(), next(), next() != 0.0);
                                let points = next() as usize;
                                Stroke { points: (0..points).map(|_| [next(), next()]).collect(), radius, softness, erase }
                            })
                            .collect(),
                    }
                }
                1 => Shape::Gradient { full: [next(), next()], none: [next(), next()] },
                _ => Shape::Ellipse {
                    centre: [next(), next()],
                    radii: [next(), next()],
                    angle: next(),
                    softness: next(),
                    outside: next() != 0.0,
                },
            };
            Adjustment { stops, on, acts, edges, shape }
        })
        .collect()
}

/// One line's `key=value` settings.
struct Case {
    params: RuntimeParams,
    film: String,
    paper: String,
    w: u32,
    h: u32,
    scene: u64,
    kind: String,
    dodge: Vec<f64>,
    pixel_scale: f64,
    wb: Option<[[f64; 3]; 3]>,
    /// Tiled renders only: `target=` pixels per tile and `halo=` at most.
    target: u64,
    halo: u32,
}

fn case<'a>(tokens: impl Iterator<Item = &'a str>) -> Case {
    let (mut target, mut halo) = (16_000_000u64, 512u32);
        let (mut scene_seed, mut kind) = (1u64, "plain".to_string());
        let mut dodge: Vec<f64> = Vec::new();
        let (mut pixel_scale, mut wb) = (1.0f64, None);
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
                "ps" => pixel_scale = f(),
                "target" => target = v.parse().unwrap(),
                "halo" => halo = v.parse().unwrap(),
                "wb" => wb = Some(matrix(v)),
                "scene" => scene_seed = v.parse().unwrap(),
                "kind" => kind = v.into(),
                "dodge" => dodge = v.split(',').map(|x| x.parse().unwrap()).collect(),
                other => panic!("unknown key {other}"),
            }
        }
    Case { params: p, film, paper, w, h, scene: scene_seed, kind, dodge, pixel_scale, wb, target, halo }
}

fn renders(list: &str, data: &str, out: &str) {
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let Case { params: p, film, paper, w, h, scene: scene_seed, kind, dodge, pixel_scale, wb, .. } = case(tokens);
        // A setting Rust refuses (or panics on) is reported and skipped.
        let done = std::panic::catch_unwind(move || -> Result<(), String> {
            let load = |stock: &str| profile::load_profile_by_name(Path::new(data), stock).map_err(|e| e.to_string());
            // The writer of the reference takes no Prep, Post or Image Size.
            let mut base = p.clone();
            let plain = RuntimeParams::default();
            base.prep = plain.prep.clone();
            base.post = plain.post.clone();
            base.lab_scan = plain.lab_scan.clone();
            base.workflow = plain.workflow.clone();
            base.film_render.convert = plain.film_render.convert.clone();
            base.io.upscale_factor = plain.io.upscale_factor;
            base.io.photo_long_side_px = None;
            let pipe = Pipeline::new_with_spectral(load(&film)?, load(&paper)?, base, Path::new(data)).map_err(|e| e.to_string())?;
            let img = scene(w, h, scene_seed, &kind);
            let dir = Path::new(out).join(name);
            blood_ref::write(&pipe, &img, &dir);
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let file = path.file_name().unwrap().to_string_lossy().to_string();
                if file.ends_with(".f32") && file != "in.f32" && file != "out.f32" {
                    std::fs::remove_file(path).unwrap();
                }
            }
            if !dodge.is_empty() {
                let list = adjustments(&dodge);
                for a in &list {
                    a.validate()?;
                }
                let full = Pipeline::new_with_spectral(load(&film)?, load(&paper)?, p, Path::new(data))
                    .map_err(|e| e.to_string())?
                    .with_input_wb_matrix(wb)
                    .with_pixel_scale(pixel_scale)
                    .with_dodge_burn(DodgeBurn::new(&list));
                let got = full.process(img.clone(), &CpuBackend);
                if let Ok(reps) = std::env::var("TILES_REPS") {
                    let (mut light, mut whole) = (String::new(), String::new());
                    for _ in 0..reps.parse::<usize>().unwrap() {
                        let t = std::time::Instant::now();
                        std::hint::black_box(full.light_mask_for(&img));
                        light.push_str(&format!(" {:.1}", t.elapsed().as_secs_f64() * 1e3));
                        let copy = img.clone();
                        let t = std::time::Instant::now();
                        std::hint::black_box(full.process(copy, &CpuBackend));
                        whole.push_str(&format!(" {:.1}", t.elapsed().as_secs_f64() * 1e3));
                    }
                    println!("{name} rust light{light}\n{name} rust render{whole}");
                }
                let v: Vec<f32> = got.data.iter().map(|&x| x as f32).collect();
                std::fs::write(dir.join("out.f32"), bytes(&v)).unwrap();
                let mut text = std::fs::read_to_string(dir.join("params.txt")).unwrap();
                text.push_str("dodge.values");
                for x in &dodge {
                    text.push_str(&format!(" {x:?}"));
                }
                text.push('\n');
                std::fs::write(dir.join("params.txt"), text).unwrap();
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

/// `count`, then per repair `radius source_x source_y n x y...`.
fn repairs(v: &[f64]) -> Vec<Repair> {
    let mut at = 1;
    let mut next = || {
        at += 1;
        v[at - 1]
    };
    (0..v[0] as usize)
        .map(|_| {
            let (radius, source) = (next(), [next(), next()]);
            let n = next() as usize;
            Repair { points: (0..n).map(|_| [next(), next()]).collect(), radius, source }
        })
        .collect()
}

/// `heal <list> <out-dir>`: per line `<name> w= h= scene= kind=
/// repairs=<list> find=<most,radius,x,y,...>`: `in.f32`, the repaired
/// `out.f32` and `found.f64` (x, y, misfit per place, searched on the
/// repaired picture).
fn heal_cases(list: &str, out: &str) {
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let (mut w, mut h, mut seed, mut kind) = (64u32, 48u32, 1u64, "plain".to_string());
        let (mut list, mut find) = (vec![0.0f64], Vec::<f64>::new());
        for t in tokens {
            let (k, v) = t.split_once('=').unwrap();
            let nums = || v.split(',').map(|x| x.parse().unwrap()).collect::<Vec<f64>>();
            match k {
                "w" => w = v.parse().unwrap(),
                "h" => h = v.parse().unwrap(),
                "scene" => seed = v.parse().unwrap(),
                "kind" => kind = v.into(),
                "repairs" => list = nums(),
                "find" => find = nums(),
                other => panic!("unknown key {other}"),
            }
        }
        let done = std::panic::catch_unwind(move || -> Result<(), String> {
            let dir = Path::new(out).join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let img = scene(w, h, seed, &kind);
            let raw = |i: &ImageBuf| bytes(&i.data.iter().map(|&x| x as f32).collect::<Vec<_>>());
            std::fs::write(dir.join("in.f32"), raw(&img)).unwrap();
            let list = repairs(&list);
            for r in &list {
                r.validate()?;
            }
            let reps: usize = std::env::var("TILES_REPS").ok().map_or(0, |r| r.parse().unwrap());
            let mut healed = img.clone();
            heal::apply(&mut healed, &list);
            std::fs::write(dir.join("out.f32"), raw(&healed)).unwrap();
            let points: Vec<[f64; 2]> = find.get(2..).map_or(Vec::new(), |p| p.chunks(2).map(|p| [p[0], p[1]]).collect());
            if !find.is_empty() {
                let found = heal::find_sources(&healed, &points, find[1], find[0] as usize);
                let v: Vec<u8> = found.iter().flat_map(|f| [f.source[0], f.source[1], f.misfit]).flat_map(f64::to_le_bytes).collect();
                std::fs::write(dir.join("found.f64"), v).unwrap();
            }
            if reps > 0 {
                let (mut a, mut b) = (String::new(), String::new());
                for _ in 0..reps {
                    let mut copy = img.clone();
                    let t = std::time::Instant::now();
                    heal::apply(&mut copy, &list);
                    a.push_str(&format!(" {:.1}", t.elapsed().as_secs_f64() * 1e3));
                    if !find.is_empty() {
                        let t = std::time::Instant::now();
                        std::hint::black_box(heal::find_sources(&healed, &points, find[1], find[0] as usize));
                        b.push_str(&format!(" {:.1}", t.elapsed().as_secs_f64() * 1e3));
                    }
                }
                println!("{name} rust apply{a}\n{name} rust find{b}");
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

/// `export_tiled_to_file_with_progress` between decoding and finishing: the
/// scan at the working size, every tile's interior put in its place. Also the
/// grid and whether the grain needed a first pass.
fn export_tiled(source: ExportSource, c: &Case, data: &str) -> Result<(ImageBuf, TileGrid, bool), String> {
    let mut params = c.params.clone();
    params.settings.serial_grain = false;
    let post = params.post.clone();
    params.post = Default::default();
    params.vignette = Default::default();
    params.prep.validate()?;
    let (full_w, full_h) = source.full_size();
    let size = image_size::resolve(&params, (full_w, full_h), None).map_err(|e| e.to_string())?;
    image_size::clear(&mut params);
    let extract = |s: &ExportSource, x, y, w, h| s.extract_rect(x, y, w, h).map_err(|e| e.to_string());
    let source = if size.working != (full_w, full_h) {
        let full = extract(&source, 0, 0, full_w, full_h)?;
        ExportSource::from_image(spektrafilm_io::resize::catmull_rom(&full, size.working))
    } else {
        source
    };
    let (work_w, work_h) = source.full_size();
    let dodge_burn = if c.dodge.is_empty() {
        None
    } else {
        let list = adjustments(&c.dodge);
        for a in &list {
            a.validate()?;
        }
        DodgeBurn::new(&list)
    };
    let dodge_burn = match dodge_burn {
        Some(db) if db.needs_guide() && !db.has_prepared_edges() => {
            let guide = EdgeGuide::from_bands(
                work_w,
                work_h,
                &params.io.input_color_space,
                params.io.input_cctf_decoding,
                |y0, rows| source.extract_rect(0, y0, work_w, rows),
            )
            .map_err(|e| e.to_string())?;
            Some(db.with_edges(std::sync::Arc::new(guide), None))
        }
        other => other,
    };
    let load = |stock: &str| profile::load_profile_by_name(Path::new(data), stock).map_err(|e| e.to_string());
    let pipeline = Pipeline::new_with_spectral(load(&c.film)?, load(&c.paper)?, params.clone(), Path::new(data))
        .map_err(|e| e.to_string())?
        .with_pixel_scale(c.pixel_scale)
        .with_dodge_burn(dodge_burn);
    let converting = params.workflow.converts_film();
    let ae_ev = if !converting && params.camera.auto_exposure {
        pipeline.autoexposure_ev(&source.metering_preview().map_err(|e| e.to_string())?)
    } else {
        0.0
    };
    let pipeline = if params.lab_scan.active {
        let preview = source.metering_preview().map_err(|e| e.to_string())?;
        let meter = pipeline.meter_lab_scan(&preview, ae_ev);
        pipeline.with_lab_meter(std::sync::Arc::new(meter))
    } else {
        pipeline
    };
    let tiled_prep = if !converting && !params.prep.is_identity() && !params.prep.is_exposure_only() {
        Some(TiledPrep::build(work_w, work_h, &params, ae_ev, |y0, rows| source.extract_rect(0, y0, work_w, rows))?)
    } else {
        None
    };
    let grid = TileGrid::plan_with_min_halo(work_w, work_h, &pipeline, c.target, c.halo, 0);
    let tile_pipe = |tile: &TileSpec| {
        pipeline.clone().with_autoexposure_ev(ae_ev).with_tile(work_w, work_h, tile.ox, tile.oy)
    };
    let two_pass = needs_grain_usm_pass(&pipeline, &grid);
    let sums = if two_pass {
        let mut totals = [0u64; 6];
        for idx in 0..grid.total() {
            let tile = grid.tile(idx);
            let mut buf = extract(&source, tile.ox, tile.oy, tile.padded_w, tile.padded_h)?;
            let mut tpipe = tile_pipe(&tile);
            if let Some(prep) = &tiled_prep {
                prep.apply_tile(&mut buf, tile.ox, tile.oy)?;
                tpipe = tpipe.with_prep_applied();
            }
            let s = tpipe.grain_usm_sums_cpu(buf, (tile.src_dx, tile.src_dy, tile.copy_w, tile.copy_h));
            for c in 0..6 {
                totals[c] = totals[c].wrapping_add(s[c]);
            }
        }
        Some(usm_totals_to_f32(totals))
    } else {
        None
    };
    let encoded = params.io.output_cctf_encoding;
    let post = (!post.is_identity()).then(|| PostProcess::new(&post, encoded, &params.io.output_color_space));
    let mut out = ImageBuf::new(work_w, work_h);
    for idx in 0..grid.total() {
        let tile = grid.tile(idx);
        let mut buf = extract(&source, tile.ox, tile.oy, tile.padded_w, tile.padded_h)?;
        let mut tpipe = tile_pipe(&tile);
        if let Some(sums) = sums {
            tpipe = tpipe.with_grain_usm_sums(sums);
        }
        if let Some(prep) = &tiled_prep {
            if tpipe.dodge_burn().is_some_and(DodgeBurn::needs_guide) {
                let light = tpipe.light_mask_for(&buf);
                tpipe = tpipe.with_precomputed_light_mask(light);
            }
            prep.apply_tile(&mut buf, tile.ox, tile.oy)?;
            tpipe = tpipe.with_prep_applied();
        }
        let (mut scan, _) = tpipe.process_with_backend(buf, &CpuBackend);
        clip_to_display(&mut scan, encoded);
        if let Some(post) = &post {
            post.apply(&mut scan);
        }
        for y in 0..tile.copy_h {
            let from = (((tile.src_dy + y) * scan.width + tile.src_dx) * 3) as usize;
            let to = (((tile.iy0 + y) * work_w + tile.ix0) * 3) as usize;
            let n = (tile.copy_w * 3) as usize;
            out.data[to..to + n].copy_from_slice(&scan.data[from..from + n]);
        }
    }
    Ok((out, grid, two_pass))
}

fn floats(i: &ImageBuf) -> Vec<u8> {
    bytes(&i.data.iter().map(|&x| x as f32).collect::<Vec<_>>())
}

/// `tiled <list> <data-dir> <out-dir>`: `renders` through the tiled export.
/// `in.f32` is the source, `out.f32` the assembled scan at the working size.
fn tiled(list: &str, data: &str, out: &str) {
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let mut c = case(tokens);
        let done = std::panic::catch_unwind(move || -> Result<(), String> {
            let load = |stock: &str| profile::load_profile_by_name(Path::new(data), stock).map_err(|e| e.to_string());
            let mut base = c.params.clone();
            let plain = RuntimeParams::default();
            base.prep = plain.prep.clone();
            base.post = plain.post.clone();
            base.lab_scan = plain.lab_scan.clone();
            base.workflow = plain.workflow.clone();
            base.film_render.convert = plain.film_render.convert.clone();
            base.io.upscale_factor = plain.io.upscale_factor;
            base.io.photo_long_side_px = None;
            let pipe = Pipeline::new_with_spectral(load(&c.film)?, load(&c.paper)?, base, Path::new(data)).map_err(|e| e.to_string())?;
            let img = scene(c.w, c.h, c.scene, &c.kind);
            let dir = Path::new(out).join(name);
            blood_ref::write(&pipe, &img, &dir);
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                let file = path.file_name().unwrap().to_string_lossy().to_string();
                if file.ends_with(".f32") && file != "in.f32" && file != "out.f32" {
                    std::fs::remove_file(path).unwrap();
                }
            }
            let source = match c.wb {
                Some(m) => spektrafilm_io::applied_wb_image(&img, &m),
                None => img.clone(),
            };
            c.wb = None;
            let (got, grid, two_pass) = export_tiled(ExportSource::from_image(source.clone()), &c, data)?;
            std::fs::write(dir.join("out.f32"), floats(&got)).unwrap();
            println!("GRID {name} {} {} halo {} sums {}", grid.cols, grid.rows, grid.halo, two_pass as u8);
            if let Ok(reps) = std::env::var("TILES_REPS") {
                let mut whole = String::new();
                for _ in 0..reps.parse::<usize>().unwrap() {
                    let copy = source.clone();
                    let t = std::time::Instant::now();
                    std::hint::black_box(export_tiled(ExportSource::from_image(copy), &c, data)?);
                    whole.push_str(&format!(" {:.1}", t.elapsed().as_secs_f64() * 1e3));
                }
                println!("{name} rust tiled{whole}");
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

/// `driver <list> <data-dir> <out-dir>`: `export_tiled` against the real
/// export, both from one 16-bit PNG to 16-bit values.
fn driver(list: &str, data: &str, out: &str) {
    std::fs::create_dir_all(out).unwrap();
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let c = case(tokens);
        let done = std::panic::catch_unwind(move || -> Result<(), String> {
            let input = Path::new(out).join(format!("{name}-in.png"));
            let output = Path::new(out).join(format!("{name}-out.png"));
            let img = scene(c.w, c.h, c.scene, &c.kind);
            let raw: Vec<u16> = img.data.iter().map(|&v| ((v as f32).clamp(0.0, 1.0) * 65535.0).round() as u16).collect();
            image::ImageBuffer::<image::Rgb<u16>, _>::from_raw(c.w, c.h, raw).unwrap().save(&input).map_err(|e| e.to_string())?;
            let mut finish = ExportFinish { post: c.params.post.clone(), ..Default::default() };
            finish.save_options.color_space = c.params.io.output_color_space.clone();
            finish.save_options.bit_depth = Some(16);
            let dodge = if c.dodge.is_empty() { None } else { DodgeBurn::new(&adjustments(&c.dodge)) };
            export_tiled_to_file_with_progress(
                &input, &output, &c.film, &c.paper, c.params.clone(), &[], dodge, finish, Path::new(data), &CpuBackend,
                c.target, c.halo, |_, _, _| {}, || false,
            )
            .map_err(|e| e.to_string())?;
            let (source, colour, _) = ExportSource::open_path(
                &input, c.params.io.raw_white_balance, c.params.io.lens_correction, &c.params.io.input_interpretation, usize::MAX,
            )
            .map_err(|e| e.to_string())?;
            let mut c = c;
            c.params.io.apply_input_colour(&colour);
            let (got, grid, _) = export_tiled(source, &c, data)?;
            let real = image::open(&output).map_err(|e| e.to_string())?.to_rgb16();
            let differ = got.data.iter().zip(real.as_raw()).filter(|&(&a, &b)| quantize_scalar_u16(a) != b).count();
            println!("DRIVER {name} {} tiles, {} of {} values differ", grid.total(), differ, got.data.len());
            std::fs::remove_file(input).unwrap();
            std::fs::remove_file(output).unwrap();
            Ok(())
        });
        match done {
            Ok(Ok(())) => {}
            Ok(Err(e)) => println!("RUSTERR {name}: {e}"),
            Err(_) => println!("RUSTERR {name}: panic"),
        }
    }
}

/// A synthetic scan of a negative: holder, film with rebate and gaps, a
/// tilted picture, sometimes sprocket holes and bare light past the film.
fn negative(w: u32, h: u32, seed: u64) -> ImageBuf {
    let mut s = 0x2545_f491_4f6c_dd1du64 ^ seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 40) as f64 / (1u64 << 24) as f64
    };
    for _ in 0..8 {
        next();
    }
    let base = [0.3 + 0.4 * next(), 0.15 + 0.2 * next(), 0.07 + 0.08 * next()];
    let mut margin = |chance: f64, most: f64| if next() < chance { most * next() } else { 0.0 };
    // Holder, then clear film, at left, right, top and bottom.
    let hold = [margin(0.5, 0.08), margin(0.5, 0.08), margin(0.5, 0.08), margin(0.5, 0.08)];
    let clear = [margin(0.7, 0.2), margin(0.6, 0.2), margin(0.8, 0.16), margin(0.8, 0.16)];
    let angle = if next() < 0.3 { 0.0 } else { (next() - 0.5) * 6.0f64.to_radians() };
    let holes = next() < 0.3;
    let bare_side = if next() < 0.2 { (next() * 4.0) as usize } else { 9 };
    let (dmin, dspan) = (if next() < 0.2 { 0.02 } else { 0.15 + 0.3 * next() }, 0.1 + 0.6 * next());
    let (noise, falloff) = (next() * 0.04, next() * 0.12);
    let flat = next() < 0.3;
    let odd = next();
    let phase = next() * 6.0;
    let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
    let mut img = ImageBuf::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
            let u = (dx * angle.cos() + dy * angle.sin() + cx) / w as f64;
            let v = (-dx * angle.sin() + dy * angle.cos() + cy) / h as f64;
            let edge = [u, 1.0 - u, v, 1.0 - v];
            let n = next();
            let held = (0..4).any(|i| edge[i] < hold[i]);
            let rebate = (0..4).any(|i| edge[i] < hold[i] + clear[i]);
            let mut c = if held {
                [0.003; 3]
            } else if rebate {
                let hole = holes && (edge[2] < hold[2] + clear[2] * 0.6 || edge[3] < hold[3] + clear[3] * 0.6) && (u * 19.0).fract() < 0.45;
                let past = bare_side < 4 && edge[bare_side] < hold[bare_side] + clear[bare_side] * 0.4;
                if hole || past { [0.95, 0.9, 0.85] } else { base }
            } else {
                let wave = (u * 23.0 + phase).sin() * (v * 17.0 - phase).cos();
                let mut d = dmin + dspan * (0.5 + 0.5 * wave) + 0.1 * (n - 0.5);
                if flat && v < 0.4 {
                    d = dmin + 0.05 * u;
                }
                [0, 1, 2].map(|i| base[i] * 10f64.powf(-d * (1.0 + 0.1 * i as f64)))
            };
            let light = 1.0 - falloff * (u - 0.5) * (u - 0.5) * 4.0 + noise * (next() - 0.5);
            c = c.map(|v| v * light);
            if odd < 0.04 && next() < 0.002 {
                c[(next() * 3.0) as usize % 3] = f64::NAN;
            } else if odd < 0.06 && odd >= 0.04 {
                c = base;
            }
            img.set(x, y, c.map(|v| v as f32 as _));
        }
    }
    img
}

/// `edges <list> <out-dir>`: per line `<name> w= h= seed=`: `in.f32` and
/// `found.f64`, the finder's answer as numbers.
fn edge_cases(list: &str, out: &str) {
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut tokens = line.split_whitespace();
        let Some(name) = tokens.next() else { continue };
        let (mut w, mut h, mut seed) = (900u32, 600u32, 1u64);
        for t in tokens {
            let (k, v) = t.split_once('=').unwrap();
            match k {
                "w" => w = v.parse().unwrap(),
                "h" => h = v.parse().unwrap(),
                "seed" => seed = v.parse().unwrap(),
                other => panic!("unknown key {other}"),
            }
        }
        let dir = Path::new(out).join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let img = negative(w, h, seed);
        std::fs::write(dir.join("in.f32"), floats(&img)).unwrap();
        let found = film_edge::find(&img);
        let mut v: Vec<f64> = Vec::new();
        let edges = |v: &mut Vec<f64>, list: &[Edge]| {
            v.push(list.len() as f64);
            v.extend(list.iter().map(|e| match e {
                Edge::Left => 0.0,
                Edge::Right => 1.0,
                Edge::Top => 2.0,
                Edge::Bottom => 3.0,
            }));
        };
        match &found.clear_film {
            Some(c) => {
                v.push(1.0);
                v.extend(c.rgb);
                edges(&mut v, &c.edges);
            }
            None => v.push(0.0),
        }
        match &found.picture {
            Some(p) => {
                v.push(1.0);
                v.extend([p.x0, p.y0, p.x1, p.y1, p.angle_deg]);
                edges(&mut v, &p.edges);
            }
            None => v.push(0.0),
        }
        std::fs::write(dir.join("found.f64"), v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        println!(
            "FOUND {name} clear {} picture {} tilted {}",
            found.clear_film.is_some() as u8,
            found.picture.is_some() as u8,
            found.picture.as_ref().is_some_and(|p| p.angle_deg != 0.0) as u8
        );
        if let Ok(reps) = std::env::var("TILES_REPS") {
            let mut times = String::new();
            for _ in 0..reps.parse::<usize>().unwrap() {
                let t = std::time::Instant::now();
                std::hint::black_box(film_edge::find(&img));
                times.push_str(&format!(" {:.1}", t.elapsed().as_secs_f64() * 1e3));
            }
            println!("{name} rust edges{times}");
        }
    }
}

/// `lut <list> <data-dir> <out-dir>`: per line `<name> key=... size=N`:
/// `out.f32`, the cube's values as floats, checked against `lut_export::cube`'s
/// text.
fn lut_cases(list: &str, data: &str, out: &str) {
    for line in std::fs::read_to_string(list).unwrap().lines() {
        let mut tokens = line.split_whitespace().peekable();
        let Some(name) = tokens.next() else { continue };
        let mut size = 33u32;
        let rest: Vec<&str> = tokens.filter(|t| match t.strip_prefix("size=") {
            Some(v) => {
                size = v.parse().unwrap();
                false
            }
            None => true,
        }).collect();
        let c = case(rest.into_iter());
        let done = std::panic::catch_unwind(move || -> Result<(), String> {
            let data = Path::new(data);
            let dir = Path::new(out).join(name);
            std::fs::create_dir_all(&dir).unwrap();
            let t = std::time::Instant::now();
            let text = lut_export::cube(data, &c.film, &c.paper, c.params.clone(), size)?;
            let first = t.elapsed().as_secs_f64() * 1e3;
            let params = lut_export::per_pixel_params(c.params.clone());
            let print = if params.io.scan_film { &c.film } else { &c.paper };
            let load = |stock: &str| profile::load_profile_by_name(data, stock).map_err(|e| e.to_string());
            let pipeline = Pipeline::new_with_spectral(load(&c.film)?, load(print)?, params, data)?;
            let s = size as usize;
            let mut grid = ImageBuf::new(size, size * size);
            for (i, pixel) in grid.pixels_mut().enumerate() {
                let rgb = [i % s, (i / s) % s, i / (s * s)];
                for c in 0..3 {
                    pixel[c] = srgb_decode(from_f64(rgb[c] as f64 / (size - 1) as f64));
                }
            }
            let mut got = pipeline.process(grid, &CpuBackend);
            for v in &mut got.data {
                *v = v.clamp(from_f64(0.0), from_f64(1.0));
            }
            std::fs::write(dir.join("out.f32"), floats(&got)).unwrap();
            let lines: Vec<String> = got.pixels().map(|p| format!("{:.8} {:.8} {:.8}", p[0], p[1], p[2])).collect();
            let body: Vec<&str> = text.split("\n\n").nth(1).unwrap().lines().collect();
            let wrong = body.iter().zip(&lines).filter(|(a, b)| **a != b.as_str()).count() + body.len().abs_diff(lines.len());
            println!("LUT {name} size {size} text lines differing {wrong}");
            if let Ok(reps) = std::env::var("TILES_REPS") {
                let mut times = format!(" {first:.1}");
                for _ in 1..reps.parse::<usize>().unwrap() {
                    let t = std::time::Instant::now();
                    std::hint::black_box(lut_export::cube(data, &c.film, &c.paper, c.params.clone(), size)?);
                    times.push_str(&format!(" {:.1}", t.elapsed().as_secs_f64() * 1e3));
                }
                println!("{name} rust lut{times}");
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

/// `decode <raw file> <out.f32>`: the photograph both sides render.
fn decode(raw: &str, out: &str) {
    let img = spektrafilm_io::load_raw_bytes(&std::fs::read(raw).unwrap(), Default::default()).unwrap();
    std::fs::write(out, floats(&img)).unwrap();
    println!("{} {}", img.width, img.height);
}

/// `photo <in.f32> <data-dir> <cpu|gpu> <reps> <out.f32|-> key=value...`: one
/// photograph through the settings, `target=` for the tiled render. Prints
/// the milliseconds of building the pipeline and of rendering per repeat.
fn photo(a: &[String]) {
    let keys: Vec<&str> = a[5..].iter().map(String::as_str).collect();
    let is_tiled = keys.iter().any(|k| k.starts_with("target="));
    let c = case(keys.into_iter());
    let raw = std::fs::read(&a[0]).unwrap();
    let v: Vec<_> = raw.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap()) as _).collect();
    let img = ImageBuf::from_data(c.w, c.h, v);
    let data = Path::new(&a[1]);
    let gpu;
    let backend: &dyn spektrafilm_gpu::ComputeBackend = if a[2] == "gpu" {
        gpu = spektrafilm_gpu::select_backend();
        gpu.as_ref()
    } else {
        &CpuBackend
    };
    for _ in 0..a[3].parse::<usize>().unwrap() {
        let copy = img.clone();
        let t = std::time::Instant::now();
        let (setup, out) = if is_tiled {
            (0.0, export_tiled(ExportSource::from_image(copy), &c, &a[1]).unwrap().0)
        } else {
            let load = |stock: &str| profile::load_profile_by_name(data, stock).unwrap();
            let pipe = Pipeline::new_with_spectral(load(&c.film), load(&c.paper), c.params.clone(), data)
                .unwrap()
                .with_dodge_burn(if c.dodge.is_empty() { None } else { DodgeBurn::new(&adjustments(&c.dodge)) });
            let setup = t.elapsed().as_secs_f64() * 1e3;
            (setup, pipe.process_with_backend(copy, backend).0)
        };
        println!("setup {setup:.1} total {:.1}", t.elapsed().as_secs_f64() * 1e3);
        if a[4] != "-" {
            std::fs::write(&a[4], floats(&out)).unwrap();
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("renders") if a.len() == 5 => renders(&a[2], &a[3], &a[4]),
        Some("heal") if a.len() == 4 => heal_cases(&a[2], &a[3]),
        Some("tiled") if a.len() == 5 => tiled(&a[2], &a[3], &a[4]),
        Some("edges") if a.len() == 4 => edge_cases(&a[2], &a[3]),
        Some("lut") if a.len() == 5 => lut_cases(&a[2], &a[3], &a[4]),
        Some("driver") if a.len() == 5 => driver(&a[2], &a[3], &a[4]),
        Some("decode") if a.len() == 4 => decode(&a[2], &a[3]),
        Some("photo") if a.len() > 7 => photo(&a[2..]),
        _ => panic!("usage: blood_tiles renders|tiled|driver <list> <data-dir> <out-dir> | heal <list> <out-dir>"),
    }
}
