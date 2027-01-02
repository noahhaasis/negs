//! Freezes a calibrated pipeline and the input and output of every CPU stage
//! to a directory, for checking the Blood port (`blood/`) stage by stage.
//!
//! `params.txt` holds `key v1 v2 ...` (f64, shortest round-trip form; f32
//! parameters are widened exactly; strings are bare words). Arrays are raw
//! little-endian blobs named `<name>.f32` / `<name>.f64`.
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Instant;

use spektrafilm_gpu::{ComputeBackend, cpu_backend::CpuBackend};
use spektrafilm_math::colorspace::{self, RgbColourspace};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::spectral;

use crate::illuminants::{select_illuminant, select_illuminant_f64};
use crate::pipeline::Pipeline;
use crate::stages::{filming, printing, scanning};

struct Bundle {
    dir: PathBuf,
    text: String,
}

impl Bundle {
    fn num(&mut self, key: &str, values: &[f64]) {
        write!(self.text, "{key}").unwrap();
        for v in values {
            write!(self.text, " {v:?}").unwrap();
        }
        self.text.push('\n');
    }
    fn flag(&mut self, key: &str, v: bool) {
        self.num(key, &[f64::from(u8::from(v))]);
    }
    fn word(&mut self, key: &str, v: &str) {
        writeln!(self.text, "{key} {}", v.replace(' ', "_")).unwrap();
    }
    fn mat(&mut self, key: &str, m: &[[f64; 3]; 3]) {
        self.num(key, &m.concat());
    }
    fn f64s(&self, name: &str, v: &[f64]) {
        let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        std::fs::write(self.dir.join(format!("{name}.f64")), bytes).unwrap();
    }
    fn rows(&self, name: &str, v: &[[f64; 3]]) {
        self.f64s(name, &v.concat());
    }
    fn image(&self, name: &str, v: &ImageBuf) {
        self.f32s(name, &v.data.iter().map(|&x| x as f32).collect::<Vec<_>>());
    }
    fn f32s(&self, name: &str, v: &[f32]) {
        let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        std::fs::write(self.dir.join(format!("{name}.f32")), bytes).unwrap();
    }
    fn diffusion(&mut self, key: &str, p: &crate::params::DiffusionFilterParams) {
        self.flag(&format!("{key}.active"), p.active);
        let d = p.to_model();
        self.word(&format!("{key}.family"), d.family);
        self.num(
            &format!("{key}.values"),
            &[d.strength, d.spatial_scale, d.halo_warmth, d.core_intensity, d.core_size,
              d.halo_intensity, d.halo_size, d.bloom_intensity, d.bloom_size],
        );
    }
}

fn channel_density(p: &crate::profile::Profile) -> Vec<[f64; 3]> {
    p.data.channel_density.iter()
        .map(|r| std::array::from_fn(|c| r.get(c).copied().unwrap_or(0.0)))
        .collect()
}

/// Writes the frozen calibration, the stage taps and the final image, and
/// checks that chaining the taps gives exactly `Pipeline::process`.
pub fn write(p: &Pipeline, input: &ImageBuf, dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let cpu = CpuBackend;
    let mut b = Bundle { dir: dir.into(), text: String::new() };
    let params = &p.params;
    let (w, h) = (input.width, input.height);
    let io = &params.io;
    let st = &params.settings;

    b.num("size", &[w as f64, h as f64]);
    b.word("film.stock", p.film.info.stock.as_deref().unwrap_or("?"));
    b.word("print.stock", p.print.info.stock.as_deref().unwrap_or("?"));
    b.flag("film.positive", p.film.is_positive());
    b.flag("print.positive", p.print.is_positive());
    b.flag("film.bw", p.film.is_bw());
    b.flag("print.bw", p.print.is_bw());
    b.flag("scan_film", io.scan_film);
    b.word("input_color_space", &io.input_color_space);
    b.flag("input_cctf_decoding", io.input_cctf_decoding);
    b.word("output_color_space", &io.output_color_space);
    b.flag("output_cctf_encoding", io.output_cctf_encoding);
    b.flag("use_enlarger_lut", st.use_enlarger_lut);
    b.flag("use_scanner_lut", st.use_scanner_lut);
    b.num("lut_resolution", &[st.lut_resolution as f64]);
    assert!(p.params.prep.is_identity(), "Prep isn't part of the port");

    // Filming.
    let front = select_illuminant(p.front_illuminant_name());
    let out_cs = RgbColourspace::output(&io.output_color_space);
    let src_white = spectral::colorspace_white_xyz_f64(&io.input_color_space);
    let dst_white = spectral::illuminant_xyz_f64(&front);
    let adapt = if st.use_cat16 {
        colorspace::chromatic_adaptation_matrix_cat16_f64(src_white, dst_white)
    } else {
        colorspace::chromatic_adaptation_matrix_f64(src_white, dst_white)
    };
    b.mat("input.rgb_to_xyz", &spectral::colorspace_to_xyz_f64(&io.input_color_space));
    b.mat("input.adapt", &adapt);
    b.flag("input.guard", st.spectral_boundary == crate::params::SpectralBoundary::Guard);
    let lut = p.tc_lut().expect("spectral pipeline");
    b.num("tc_lut.size", &[lut.size as f64]);
    b.f64s("tc_lut", &lut.data);
    b.flag("autoexposure.active", params.camera.auto_exposure);
    b.word("autoexposure.method", &params.camera.auto_exposure_method);
    let ev = p.frame_autoexposure_ev(input);
    b.num("autoexposure.ev", &[ev]);
    b.num("exposure_compensation_ev", &[params.camera.exposure_compensation_ev as f64]);
    b.num("film_format_mm", &[params.camera.film_format_mm as f64]);
    let pix_um = filming::pixel_size_um(params.camera.film_format_mm, w, h);
    b.num("pixel_um", &[pix_um as f64]);
    b.num("lens_blur_um", &[params.camera.lens_blur_um as f64]);
    b.diffusion("camera_diffusion", &params.camera.diffusion_filter);
    let hal = &params.film_render.halation;
    b.flag("halation.active", hal.active);
    b.num("halation.boost", &[hal.boost_ev as f64, hal.boost_range as f64, hal.protect_ev as f64]);
    b.num("halation.scatter", &[hal.scatter_amount, hal.scatter_spatial_scale]);
    b.num("halation.scatter_core_um", &hal.scatter_core_um);
    b.num("halation.scatter_tail_um", &hal.scatter_tail_um);
    b.num("halation.scatter_tail_weight", &hal.scatter_tail_weight);
    b.num("halation.halation", &[hal.halation_amount, hal.halation_spatial_scale]);
    b.num("halation.strength", &hal.strength());
    b.num("halation.first_sigma_um", &hal.first_sigma_um());
    b.num("halation.bounces", &[hal.halation_n_bounces as f64, hal.halation_bounce_decay]);
    b.flag("halation.renormalize", hal.halation_renormalize);

    // Development.
    let log_exposure = p.film.log_exposure_f64();
    let norm = spektrafilm_model::density_curves::normalize_density_curves_f64(&p.film.density_curves_f64());
    b.f64s("film.log_exposure", &log_exposure);
    b.rows("film.density_curves", &p.film.density_curves_f64());
    b.rows("film.norm_curves", &norm);
    let dir_p = &params.film_render.dir_couplers;
    b.flag("dir.active", dir_p.active);
    b.num("dir.diffusion", &[dir_p.diffusion_size_um, dir_p.diffusion_tail_um, dir_p.diffusion_tail_weight]);
    let dm = filming::dir_couplers_model(dir_p, &norm, &log_exposure, p.film.is_positive());
    b.mat("dir.matrix", &dm.matrix);
    b.num("dir.density_max", &dm.density_max);
    for (key, l) in [("dir.donor", dm.donor), ("dir.receiver", dm.receiver)] {
        if let Some(l) = l {
            b.num(&format!("{key}.k"), &l.k);
            b.num(&format!("{key}.x_ref"), &l.x_ref);
        }
    }
    b.rows("dir.curves_0", &dm.density_curves_0);
    b.flag("grain.active", crate::grain::grain_active(params));
    b.flag("grain.monochrome", params.film_render.grain.monochrome);
    b.num("grain.pixel_um", &[filming::grain_pixel_size_um(params, w, h)]);
    let g = crate::grain::grain_settings_for_runtime(&p.film, params, 1.0);
    b.num("grain.rms_granularity", &g.rms_granularity);
    b.num("grain.density_min", &g.density_min);
    b.num("grain.uniformity", &g.uniformity);
    b.num("grain.particle_scale_sublayers", &g.particle_scale_sublayers);
    b.num("grain.micro_structure", &g.micro_structure);
    for (key, v) in [
        ("blur", g.blur), ("mult_usm_sigma", g.mult_usm_sigma), ("mult_usm_amount", g.mult_usm_amount),
        ("blur_dye_clouds_um", g.blur_dye_clouds_um), ("amount", g.amount), ("luma_grain", g.luma_grain),
        ("clump_spread", g.clump_spread), ("clump_range", g.clump_range), ("sparkle", g.sparkle),
        ("scan_blur", g.scan_blur),
    ] {
        b.num(&format!("grain.{key}"), &[v]);
    }
    if let Some(u) = g.scan_usm {
        b.num("grain.scan_usm", &u);
    }
    let gc = crate::grain::grain_curves(&p.film);
    b.num("grain.n_layers", &[gc.n_layers as f64]);
    b.rows("grain.curves_total", &gc.total);
    b.rows("grain.curves_layers", &gc.layers);

    // Printing.
    let color_ref = crate::color_reference::ColorReference::compute(
        &p.film, &p.print, params, p.print_illuminant_slice(), p.print_exposure_factor(), p.preflash_raw());
    b.num("color_ref.filming", &[color_ref.filming_exposure_correction]);
    b.num("color_ref.printing", &[color_ref.printing_exposure_correction]);
    if let Some((m, q)) = color_ref.xyz_remap() {
        b.num("color_ref.remap", &[m, q]);
    }
    b.rows("film.channel_density", &channel_density(&p.film));
    b.f64s("film.base_density", &crate::bases::film_base_density(&p.film, params));
    b.f64s("print.illuminant", p.print_illuminant_slice());
    let sens: Vec<[f64; 3]> = p.print.log_sensitivity_f64().iter()
        .map(|r| r.map(|v| { let x = 10.0f64.powf(v); if x.is_nan() { 0.0 } else { x } }))
        .collect();
    b.rows("print.sensitivity", &sens);
    b.num("print.exposure_factor", &[p.print_exposure_factor()]);
    b.num("print.preflash", &p.preflash_raw());
    b.num("print.exposure", &[params.enlarger.print_exposure as f64]);
    b.diffusion("enlarger_diffusion", &params.enlarger.diffusion_filter);
    let (lo, hi) = printing::enlarger_lut_bounds(&p.film, params);
    b.num("enlarger_lut.min", &lo);
    b.num("enlarger_lut.max", &hi);
    let ple = p.print.log_exposure_f64();
    b.f64s("print.log_exposure", &ple);
    b.rows("print.develop_curves", &printing::develop_curves(&p.print, params));

    // Scanning.
    let sp = if io.scan_film { &p.film } else { &p.print };
    let illum: Vec<f64> = select_illuminant_f64(&sp.info.viewing_illuminant).into_owned();
    let cd = channel_density(sp);
    b.rows("scan.channel_density", &cd);
    b.f64s("scan.base_density", &if io.scan_film {
        crate::bases::film_base_density(sp, params)
    } else {
        crate::bases::print_base_density(sp, params)
    });
    b.f64s("scan.illuminant", &illum);
    let n_wl = illum.len().min(cd.len()).min(spectral::N_WAVELENGTHS);
    let cmf: Vec<f64> = (0..spectral::N_WAVELENGTHS)
        .flat_map(|i| [spectral::CMF_X_F64[i], spectral::CMF_Y_F64[i], spectral::CMF_Z_F64[i]])
        .collect();
    b.f64s("scan.cmf", &cmf);
    let (normalization, white) = scanning::scan_normalization_and_white(&illum, n_wl);
    b.num("scan.normalization", &[normalization]);
    b.mat("scan.adapt", &scanning::output_adaptation(white, out_cs, st.output_adaptation));
    b.mat("scan.xyz_to_rgb", &out_cs.xyz_to_rgb);
    b.mat("scan.rgb_to_xyz", &out_cs.rgb_to_xyz);
    b.mat("scan.rgb_to_rgb_self", &out_cs.rgb_to_rgb_self);
    b.word("scan.cctf", &format!("{:?}", out_cs.cctf).replace(['(', ')', '{', '}', ','], "_"));
    let (lo, hi) = scanning::scanner_lut_bounds(sp, params);
    b.num("scanner_lut.min", &lo);
    b.num("scanner_lut.max", &hi);
    let gl = if io.scan_film { &params.film_render.glare } else { &params.print_render.glare };
    b.flag("glare.active", gl.active);
    b.num("glare.values", &[gl.percent as f64, gl.roughness as f64, gl.blur as f64]);
    p.output_gamut().export(|k, v| b.num(k, v), |v| std::fs::write(
        dir.join("gamut.cmax.f64"), v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap());
    b.num("gamut.cam16_d_rgb", &out_cs.cam16_d_rgb);
    b.num("gamut.cam16_a_w", &[out_cs.cam16_a_w]);
    b.num("scanner.lens_blur", &[params.scanner.lens_blur as f64]);
    b.num("scanner.unsharp", &params.scanner.unsharp_mask.map(f64::from));
    if let Some(c) = scanning::chroma_denoise_params(params, w, h) {
        b.num("chroma", &[c.strength as f64, c.factor as f64, c.radius_cells as f64, c.radius as f64, c.range_k as f64, c.upsample_k as f64]);
        b.num("chroma.luma", &c.luma.map(f64::from));
    }
    assert!(params.post.is_identity(), "Post isn't part of the port");
    std::fs::write(dir.join("params.txt"), &b.text).unwrap();

    // Stage taps, each the input of the next.
    let t = run_stages(p, input, ev, &color_ref, &cpu, &mut |_, _| {});
    b.image("in", input);
    // Big frames: 290 MB a tap at 24 MP.
    if std::env::var_os("BLOOD_REF_LEAN").is_none() {
        b.image("film_raw", &t.film_raw);
        b.image("film_log_raw", &t.film_log_raw);
        b.image("film_pre_grain", &t.film_pre_grain);
        b.image("film_density", &t.film_density);
        if let Some((log_raw, density)) = &t.print {
            b.image("print_log_raw", log_raw);
            b.image("print_density", density);
        }
    }
    b.image("out", &t.out);
    let whole = p.process(input.clone(), &cpu);
    assert!(
        whole.data.iter().zip(&t.out.data).all(|(a, b)| a.to_bits() == b.to_bits()),
        "the taps must chain to exactly what the pipeline returns"
    );
}

struct Taps {
    film_raw: ImageBuf,
    film_log_raw: ImageBuf,
    film_pre_grain: ImageBuf,
    film_density: ImageBuf,
    print: Option<(ImageBuf, ImageBuf)>,
    out: ImageBuf,
}

/// The CPU chain of `Pipeline::process_scan`, stage by stage. `done(name, ms)`
/// gets each stage's time; copies made only for the taps are outside it.
fn run_stages(
    p: &Pipeline,
    input: &ImageBuf,
    ev: f64,
    color_ref: &crate::color_reference::ColorReference,
    cpu: &CpuBackend,
    done: &mut dyn FnMut(&str, f64),
) -> Taps {
    let params = &p.params;
    let front = select_illuminant(p.front_illuminant_name());
    let mut time = |name: &str, t: Instant| done(name, t.elapsed().as_secs_f64() * 1e3);

    let rgb = input.clone();
    let t = Instant::now();
    let rgb = filming::prepare_input(rgb, params, ev).unwrap();
    let film_raw = filming::rgb_to_film_raw(&rgb, params, cpu, p.tc_lut(), &front).unwrap();
    time("film_raw", t);
    drop(rgb);

    let copy = input.clone();
    let t = Instant::now();
    let film_log_raw = filming::expose_tiled(copy, &p.film, params, cpu, p.tc_lut(), &front,
        color_ref.filming_exposure_correction, ev, None, false);
    time("film_raw+optics", t);

    let copy = film_log_raw.clone();
    let t = Instant::now();
    let film_pre_grain = filming::develop_pre_grain_tiled(copy, &p.film, params, cpu, None);
    time("develop", t);

    let copy = film_pre_grain.clone();
    let t = Instant::now();
    let film_density = if crate::grain::grain_active(params) {
        spektrafilm_model::grain::apply_grain(
            copy,
            filming::grain_pixel_size_um(params, input.width, input.height),
            &crate::grain::grain_settings_for_runtime(&p.film, params, 1.0),
            &crate::grain::grain_curves(&p.film),
            p.film.is_positive(),
            params.film_render.grain.monochrome,
            params.settings.serial_grain,
        )
    } else {
        copy
    };
    time("grain", t);

    let (scanned, print) = if params.io.scan_film {
        (film_density.clone(), None)
    } else {
        let copy = film_density.clone();
        let t = Instant::now();
        let log_raw = printing::expose_calibrated(copy, &p.film, &p.print, params, cpu,
            p.print_illuminant_slice(), p.print_exposure_factor(), p.preflash_raw(),
            color_ref.printing_exposure_correction, None);
        time("print_expose", t);
        let t = Instant::now();
        let density = printing::develop(&log_raw, &p.print, params, cpu);
        time("print_develop", t);
        (density.clone(), Some((log_raw, density)))
    };
    let sp = if params.io.scan_film { &p.film } else { &p.print };
    let t = Instant::now();
    let out = scanning::scan_tiled(scanned, sp, params, cpu, color_ref, p.output_gamut(), None, None, 1.0);
    time("scan", t);
    Taps { film_raw, film_log_raw, film_pre_grain, film_density, print, out }
}

/// Prints one `name ms ms ...` line per stage and `total` for
/// `Pipeline::process`, over `reps` runs.
pub fn time(p: &Pipeline, input: &ImageBuf, reps: usize) {
    let cpu = CpuBackend;
    let ev = p.frame_autoexposure_ev(input);
    let color_ref = crate::color_reference::ColorReference::compute(
        &p.film, &p.print, &p.params, p.print_illuminant_slice(), p.print_exposure_factor(), p.preflash_raw());
    let mut rows: Vec<(String, Vec<f64>)> = Vec::new();
    let mut add = |name: &str, ms: f64| match rows.iter_mut().find(|(n, _)| n == name) {
        Some((_, v)) => v.push(ms),
        None => rows.push((name.into(), vec![ms])),
    };
    for _ in 0..reps {
        drop(run_stages(p, input, ev, &color_ref, &cpu, &mut add));
        let copy = input.clone();
        let t = Instant::now();
        let out = p.process(copy, &cpu as &dyn ComputeBackend);
        add("total", t.elapsed().as_secs_f64() * 1e3);
        drop(out);
    }
    for (name, v) in rows {
        let all: Vec<String> = v.iter().map(|x| format!("{x:.1}")).collect();
        println!("{name} {}", all.join(" "));
    }
}

/// For `examples/blood_prep.rs`: the crate-private scene preparation.
pub fn blood_prep_prepare_input_from(
    image: &ImageBuf,
    params: &crate::params::RuntimeParams,
    autoexposure_ev: f64,
    input_matrix: Option<[[f64; 3]; 3]>,
) -> Result<ImageBuf, String> {
    crate::stages::filming::prepare_input_from(image, params, autoexposure_ev, input_matrix)
}

/// For `examples/blood_lab.rs`: rewrites a bundle `write` made of the same
/// settings with the lab scanner (or the convert route) off, adding what
/// those routes read and replacing the colour reference and the final image.
pub fn lab_extra(p: &Pipeline, input: &ImageBuf, dir: &Path) {
    let cpu = CpuBackend;
    let params = &p.params;
    let old = std::fs::read_to_string(dir.join("params.txt")).unwrap();
    let mut b = Bundle { dir: dir.into(), text: String::new() };
    for line in old.lines() {
        if !line.starts_with("color_ref.") {
            b.text.push_str(line);
            b.text.push('\n');
        }
    }
    let color_ref = crate::color_reference::ColorReference::compute(
        &p.film, &p.print, params, p.print_illuminant_slice(), p.print_exposure_factor(), p.preflash_raw());
    b.num("color_ref.filming", &[color_ref.filming_exposure_correction]);
    b.num("color_ref.printing", &[color_ref.printing_exposure_correction]);
    if let Some((m, q)) = color_ref.xyz_remap() {
        b.num("color_ref.remap", &[m, q]);
    }
    if params.workflow.converts_film() && params.io.scan_film {
        // The CPU scan stage goes by `scan_film` alone.
        b.text = b.text.lines()
            .filter(|l| !["scanner_lut.", "glare."].iter().any(|k| l.starts_with(k)))
            .map(|l| format!("{l}\n"))
            .collect();
        b.f64s("scan.base_density", &crate::bases::film_base_density(&p.print, params));
        let (lo, hi) = scanning::scanner_lut_bounds(&p.print, params);
        b.num("scanner_lut.min", &lo);
        b.num("scanner_lut.max", &hi);
        let gl = &params.film_render.glare;
        b.flag("glare.active", gl.active);
        b.num("glare.values", &[gl.percent as f64, gl.roughness as f64, gl.blur as f64]);
    }
    let positive = p.film.is_positive();
    let l = &params.lab_scan;
    if l.active {
        b.flag("lab.active", true);
        b.word("lab.scanner", l.scanner.id());
        b.word("lab.auto", l.auto.id());
        b.num("lab.keys", &[l.keys.c, l.keys.m, l.keys.y, l.keys.d].map(f64::from));
        b.num("lab.steps", &[l.contrast, l.midtone_contrast, l.highlights, l.shadows].map(f64::from));
        if let Some(h) = l.hypertone {
            b.num("lab.hypertone", &[f64::from(h)]);
        }
        let t = &l.tuning;
        for (key, v) in [
            ("gamma", t.gamma), ("white", t.white), ("black", t.black), ("shoulder", t.shoulder),
            ("toe", t.toe), ("saturation", t.saturation), ("sat_damping", t.sat_damping),
            ("skin_protect", t.skin_protect), ("blue_protect", t.blue_protect),
            ("shadow_desat", t.shadow_desat), ("highlight_desat", t.highlight_desat),
        ] {
            if let Some(v) = v {
                b.num(&format!("lab.tuning.{key}"), &[f64::from(v)]);
            }
        }
        if let Some(v) = t.sat_in_film {
            b.flag("lab.tuning.sat_in_film", v);
        }
        for (key, v) in [("shadow_tint", t.shadow_tint), ("midtone_tint", t.midtone_tint), ("highlight_tint", t.highlight_tint)] {
            if let Some(v) = v {
                b.num(&format!("lab.tuning.{key}"), &v.map(f64::from));
            }
        }
        b.mat("lab.to_output", &crate::lab_scan::rec709_to_output_matrix(&params.io.output_color_space));
        let kind = crate::lab_scan::look::FilmKind::of(&p.film);
        let look = crate::lab_scan::look::ScannerLook::resolve(l, kind);
        if !look.is_bw && look.color_lut == crate::lab_scan::look::ScannerColorLut::Frontier350 {
            // As `FrontierColorLut::decode`.
            let raw = include_bytes!("../../../data/scanners/frontier_350_rec709.bin");
            let table: Vec<f64> = raw.chunks_exact(2)
                .map(|c| { let v = u16::from_le_bytes([c[0], c[1]]) as f64 * (1.0 / 65535.0); v * v })
                .collect();
            b.f64s("lab.frontier", &table);
        }
        if positive {
            let illum: Vec<f64> = select_illuminant_f64(&p.film.info.viewing_illuminant).into_owned();
            let cd = channel_density(&p.film);
            let n_wl = illum.len().min(cd.len()).min(spectral::N_WAVELENGTHS);
            let (normalization, white) = scanning::scan_normalization_and_white(&illum, n_wl);
            let rec709 = RgbColourspace::output("sRGB");
            b.f64s("lab.slide.illuminant", &illum);
            b.num("lab.slide.normalization", &[normalization]);
            b.mat("lab.slide.adapt", &scanning::output_adaptation(white, rec709, params.settings.output_adaptation));
            b.mat("lab.slide.xyz_to_rgb", &rec709.xyz_to_rgb);
        } else {
            let status = crate::lab_scan::status_m::StatusM::global();
            b.f64s("lab.status_m", &status.weights.concat());
        }
    }
    if params.workflow.converts_film() {
        // As `FilmConverter::new` and `ScanModel::new`.
        use crate::illuminants::standard_illuminant_f64;
        let cv = &params.film_render.convert;
        let light = standard_illuminant_f64(&cv.scan_illuminant).unwrap();
        let cd = &p.film.data.channel_density;
        let n = spectral::N_WAVELENGTHS.min(light.len()).min(cd.len());
        let norm: f64 = (0..n).map(|w| light[w] * spectral::CMF_Y_F64[w]).sum();
        let mut white = [0.0; 3];
        for w in 0..n {
            white[0] += light[w] * spectral::CMF_X_F64[w];
            white[1] += light[w] * spectral::CMF_Y_F64[w];
            white[2] += light[w] * spectral::CMF_Z_F64[w];
        }
        let white = white.map(|v| v / norm);
        let sum = white[0] + white[1] + white[2];
        let from = colorspace::xy_to_xyz_f64(white[0] / sum, white[1] / sum);
        let space = RgbColourspace::input(&params.io.input_color_space);
        let cat = colorspace::chromatic_adaptation_matrix_f64(from, space.whitepoint_xyz);
        let dye: Vec<f64> = (0..n).flat_map(|w| [0, 1, 2].map(|c| cd[w].get(c).copied().unwrap_or(f64::NAN))).collect();
        b.flag("convert.active", true);
        b.f64s("convert.illuminant", &light);
        b.f64s("convert.dye", &dye);
        b.num("convert.norm", &[norm]);
        b.mat("convert.matrix", &colorspace::mat3_mul3_f64(&space.xyz_to_rgb, &cat));
        b.num("convert.gain", &[2f64.powf(cv.exposure_compensation_ev)]);
        b.mat("convert.calibration", &crate::convert::parse_calibration_matrix(&cv.calibration));
        let (scale, fit) = match cv.cast_fit {
            Some(fit) if fit.confidence.is_finite() && fit.confidence > 0.0 => {
                ((cv.cast_removal as f64).clamp(0.0, 1.0) * fit.confidence.clamp(0.0, 1.0), fit)
            }
            _ => (0.0, crate::params::ConvertCastFit::default()),
        };
        b.num("convert.cast_scale", &[scale]);
        let (r, bl) = (fit.r, fit.b);
        b.num("convert.cast", &[r.d_mid, r.a, r.b, r.u_lo, r.u_hi, bl.d_mid, bl.a, bl.b, bl.u_lo, bl.u_hi]);
    }
    if l.active && !positive {
        let axis = crate::negative::NeutralAxis::new(p);
        let rows: Vec<[f64; 3]> = (0..129)
            .map(|i| axis.density([crate::tone_curve::STOPS.0 + i as f64 * 0.125; 3]))
            .collect();
        b.rows("axis.density", &rows);
    }
    std::fs::write(dir.join("params.txt"), &b.text).unwrap();
    if l.active {
        let ev = if params.workflow.converts_film() { 0.0 } else { p.frame_autoexposure_ev(input) };
        let preview = filming::metering_preview_with_matrix(input, None);
        let m = p.meter_lab_scan(&preview, ev);
        let guide: Vec<f64> = m.guide.iter().map(|&v| f64::from(v)).collect();
        let mut t = Bundle { dir: dir.into(), text: String::new() };
        t.num("density", &[m.density_stops]);
        t.num("color", &m.color_stops);
        t.num("size", &[f64::from(m.guide_w), f64::from(m.guide_h)]);
        t.num("mid", &[f64::from(m.guide_mid)]);
        t.num("guide", &guide);
        std::fs::write(dir.join("meter.txt"), &t.text).unwrap();
    }
    b.image("out", &p.process(input.clone(), &cpu));
}
