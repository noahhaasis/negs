//! Tier 2 photographic "desired effect" evaluation harness.
//!
//! Run explicitly with:
//! `cargo test -p spektrafilm-core --test desired_effect_eval -- --ignored --nocapture`
//!
//! Renders real sample photos + a synthetic photographic colour/skin/sky/ramp
//! chart + realistic crossover-corrupted negative scans, prints quantitative
//! metrics, and saves labeled comparison PNGs to `NEGS_EVAL_OUT` (or `/tmp/negs_eval`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use spektrafilm_core::convert::FilmConverter;
use spektrafilm_core::negative::{self, PictureBounds};
use spektrafilm_core::params::{
    LabAutoBalance, LabScannerModel, RuntimeParams, ROUTE_CONVERT_PRINT,
};
use spektrafilm_core::pipeline::Pipeline;
use spektrafilm_core::profile::load_profile_by_name;
use spektrafilm_gpu::cpu_backend::CpuBackend;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f64, to_f64};

fn data_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")
}

fn out_dir() -> PathBuf {
    let dir = std::env::var("NEGS_EVAL_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/tmp/negs_eval"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn load_resized_jpg(path: &Path, max_long: u32) -> ImageBuf {
    let dyn_img = image::open(path).unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    let rgb = dyn_img.resize(max_long, max_long, image::imageops::FilterType::Triangle).to_rgb8();
    let (w, h) = rgb.dimensions();
    let data = rgb.as_raw().iter().map(|&b| from_f64(b as f64 / 255.0)).collect();
    ImageBuf::from_data(w, h, data)
}

fn save_srgb_png(path: &Path, img: &ImageBuf) {
    let mut raw = Vec::with_capacity(img.data.len());
    for &v in &img.data {
        let u = (to_f64(v).clamp(0.0, 1.0) * 255.0).round() as u8;
        raw.push(u);
    }
    let buf: image::RgbImage = image::ImageBuffer::from_raw(img.width, img.height, raw).unwrap();
    buf.save(path).unwrap();
}

/// Concatenate same-size images horizontally with a 4px dark separator bar.
fn hstack(imgs: &[&ImageBuf]) -> ImageBuf {
    let gap = 4u32;
    let h = imgs[0].height;
    let total_w: u32 = imgs.iter().map(|i| i.width).sum::<u32>() + gap * (imgs.len().saturating_sub(1)) as u32;
    let mut out = ImageBuf::new(total_w, h);
    let mut ox = 0u32;
    for img in imgs {
        for y in 0..h {
            for x in 0..img.width {
                let si = ((y * img.width + x) * 3) as usize;
                let di = ((y * total_w + ox + x) * 3) as usize;
                out.data[di..di + 3].copy_from_slice(&img.data[si..si + 3]);
            }
        }
        ox += img.width + gap;
    }
    out
}

fn srgb_median_and_rms_contrast(img: &ImageBuf) -> (f64, f64) {
    let mut lums: Vec<f64> = img
        .data
        .chunks_exact(3)
        .map(|p| 0.2126 * to_f64(p[0]) + 0.7152 * to_f64(p[1]) + 0.0722 * to_f64(p[2]))
        .collect();
    let mean = lums.iter().sum::<f64>() / lums.len().max(1) as f64;
    let rms = (lums.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / lums.len().max(1) as f64).sqrt();
    let mid = lums.len() / 2;
    let med = *lums.select_nth_unstable_by(mid, f64::total_cmp).1;
    (med, rms)
}

fn clipped_fraction(img: &ImageBuf) -> f64 {
    let mut n_clip = 0usize;
    let total = img.data.len() / 3;
    for p in img.data.chunks_exact(3) {
        let r = to_f64(p[0]);
        let g = to_f64(p[1]);
        let b = to_f64(p[2]);
        if r <= 0.001 || g <= 0.001 || b <= 0.001 || r >= 0.999 || g >= 0.999 || b >= 0.999 {
            n_clip += 1;
        }
    }
    n_clip as f64 / total.max(1) as f64
}

fn srgb_decode_f64(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn oklab_lch_srgb(rgb_srgb: [f64; 3]) -> (f64, f64, f64) {
    let rgb = rgb_srgb.map(srgb_decode_f64);
    let l = (0.4121764592 * rgb[0] + 0.5362739743 * rgb[1] + 0.0514403723 * rgb[2]).cbrt();
    let m = (0.2119091996 * rgb[0] + 0.6807178710 * rgb[1] + 0.1073998439 * rgb[2]).cbrt();
    let s = (0.0883448141 * rgb[0] + 0.2818539631 * rgb[1] + 0.6302808688 * rgb[2]).cbrt();
    let cap_l = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    let c = a.hypot(b);
    let h = b.atan2(a).to_degrees().rem_euclid(360.0);
    (cap_l, c, h)
}

/// Build a synthetic photographic chart (320x240, sRGB encoded) with:
/// Row 0: 8-step neutral grey ramp (-3 to +2.5 stops)
/// Row 1: 4 skin tones (very dark, dark, medium, light)
/// Row 2: Foliage green, sky blue, cobalt blue, vivid red
/// Row 3: Deep tinted shadows & bright tinted highlights
fn build_photo_chart() -> ImageBuf {
    let (w, h) = (320u32, 240u32);
    let srgb_enc = |x: f64| -> f64 {
        let c = x.clamp(0.0, 1.0);
        if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
    };
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let row = (y * 4 / h).min(3);
        for x in 0..w {
            let lin = match row {
                0 => {
                    let step = (x * 8 / w).min(7) as f64;
                    let stop = -3.0 + step * (5.5 / 7.0);
                    let v = 0.18 * stop.exp2();
                    [v, v, v]
                }
                1 => match (x * 4 / w).min(3) {
                    0 => [0.09, 0.05, 0.03],   // very dark skin
                    1 => [0.22, 0.12, 0.08],   // dark skin
                    2 => [0.45, 0.28, 0.19],   // medium skin
                    _ => [0.72, 0.56, 0.45],   // light skin
                },
                2 => match (x * 4 / w).min(3) {
                    0 => [0.08, 0.24, 0.07],   // foliage green
                    1 => [0.20, 0.42, 0.80],   // sky blue
                    2 => [0.06, 0.14, 0.62],   // cobalt blue
                    _ => [0.58, 0.07, 0.08],   // vivid red
                },
                _ => match (x * 4 / w).min(3) {
                    0 => [0.006, 0.011, 0.007], // green-tinted deep shadow
                    1 => [0.008, 0.006, 0.014], // blue-tinted deep shadow
                    2 => [0.95, 0.88, 0.72],    // warm bright highlight
                    _ => [0.78, 0.88, 0.98],    // cool bright highlight
                },
            };
            for c in lin {
                data.push(from_f64(srgb_enc(c)));
            }
        }
    }
    ImageBuf::from_data(w, h, data)
}

#[test]
#[ignore]
fn evaluate_lab_scanner_looks_and_real_negative_cast_removal() {
    let dir = data_dir();
    let out = out_dir();
    let portra = load_profile_by_name(&dir, "kodak_portra_400").unwrap();
    let endura = load_profile_by_name(&dir, "kodak_portra_endura").unwrap();
    let trix = load_profile_by_name(&dir, "kodak_trix").unwrap();
    let provia = load_profile_by_name(&dir, "fujifilm_provia_100f").unwrap();

    println!("\n=== PART 1: LAB SCANNER LOOKS ON REAL PHOTOS + PHOTO CHART ===");
    let photos: Vec<(String, ImageBuf)> = [
        ("chart", None),
        ("colosseum", Some("design/proposals/r14/colosseum.jpg")),
        ("mirror", Some("design/proposals/r14/mirror.jpg")),
        ("roofs", Some("design/proposals/r14/roofs.jpg")),
        ("stairs", Some("design/proposals/r14/stairs.jpg")),
    ]
    .into_iter()
    .filter_map(|(name, rel)| match rel {
        Some(r) => {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(r);
            p.exists().then(|| (name.to_string(), load_resized_jpg(&p, 480)))
        }
        None => Some((name.to_string(), build_photo_chart())),
    })
    .collect();

    for (name, img) in &photos {
        let render = |lab_active: bool, scanner: LabScannerModel, film: &spektrafilm_core::profile::Profile| {
            let mut p = RuntimeParams::default();
            p.camera.auto_exposure = false;
            p.film_render.grain.active = false;
            p.film_render.glare.active = false;
            p.print_render.glare.active = false;
            p.lab_scan.active = lab_active;
            p.lab_scan.scanner = scanner;
            p.lab_scan.auto = LabAutoBalance::Off;
            let pipe = Pipeline::new_with_spectral(film.clone(), endura.clone(), p, &dir).unwrap();
            let pipe = if lab_active {
                let m = Arc::new(pipe.meter_lab_scan(img, 0.0));
                pipe.with_lab_meter(m)
            } else {
                pipe
            };
            pipe.process_with_backend(img.clone(), &CpuBackend).0
        };

        let paper_out = render(false, LabScannerModel::Neutral, &portra);
        let neutral_out = render(true, LabScannerModel::Neutral, &portra);
        let frontier_out = render(true, LabScannerModel::Frontier, &portra);
        let noritsu_out = render(true, LabScannerModel::Noritsu, &portra);

        for (label, buf) in [
            ("PaperPrint", &paper_out),
            ("Neutral   ", &neutral_out),
            ("Frontier  ", &frontier_out),
            ("Noritsu   ", &noritsu_out),
        ] {
            let (med, rms) = srgb_median_and_rms_contrast(buf);
            let clip = clipped_fraction(buf) * 100.0;
            println!("  {name:10} | {label} | median={med:.3} | rms_contrast={rms:.3} | clipped={clip:.2}%");
        }

        // Strip order: PaperPrint | Neutral | Frontier | Noritsu
        let strip = hstack(&[&paper_out, &neutral_out, &frontier_out, &noritsu_out]);
        save_srgb_png(&out.join(format!("eval_lab_{name}.png")), &strip);

        if name == "chart" {
            // Measure skin vs foliage & blue chroma on Neutral vs Frontier (protected) vs Frontier (unprotected).
            let patch_avg = |buf: &ImageBuf, row: usize, col: usize| {
                let y = row * 60 + 30;
                let x = col * 80 + 40;
                let i = (y * buf.width as usize + x) * 3;
                [to_f64(buf.data[i]), to_f64(buf.data[i + 1]), to_f64(buf.data[i + 2])]
            };
            let mut p_prot = RuntimeParams::default();
            p_prot.camera.auto_exposure = false;
            p_prot.film_render.grain.active = false;
            p_prot.lab_scan.active = true;
            p_prot.lab_scan.scanner = LabScannerModel::Frontier;
            p_prot.lab_scan.tuning.saturation = Some(1.30);
            let pipe_prot = Pipeline::new_with_spectral(portra.clone(), endura.clone(), p_prot.clone(), &dir).unwrap();
            let m = Arc::new(pipe_prot.meter_lab_scan(img, 0.0));
            let fr_prot = pipe_prot.with_lab_meter(Arc::clone(&m)).process_with_backend(img.clone(), &CpuBackend).0;

            let mut p_un = p_prot;
            p_un.lab_scan.tuning.skin_protect = Some(0.0);
            p_un.lab_scan.tuning.blue_protect = Some(0.0);
            let pipe_un = Pipeline::new_with_spectral(portra.clone(), endura.clone(), p_un, &dir).unwrap();
            let fr_un = pipe_un.with_lab_meter(m).process_with_backend(img.clone(), &CpuBackend).0;

            let (_, skin_c_n, skin_h_n) = oklab_lch_srgb(patch_avg(&neutral_out, 1, 2));
            let (_, skin_c_f, _) = oklab_lch_srgb(patch_avg(&fr_prot, 1, 2));
            let (_, skin_c_u, _) = oklab_lch_srgb(patch_avg(&fr_un, 1, 2));
            let (_, fol_c_n, fol_h_n) = oklab_lch_srgb(patch_avg(&neutral_out, 2, 0));
            let (_, fol_c_f, _) = oklab_lch_srgb(patch_avg(&fr_prot, 2, 0));
            let (_, sky_c_f, sky_h_f) = oklab_lch_srgb(patch_avg(&fr_prot, 2, 1));
            let (_, sky_c_u, _) = oklab_lch_srgb(patch_avg(&fr_un, 2, 1));
            let (_, blue_c_f, blue_h_f) = oklab_lch_srgb(patch_avg(&fr_prot, 2, 2));
            let (_, blue_c_u, _) = oklab_lch_srgb(patch_avg(&fr_un, 2, 2));
            println!(
                "  [chart protection] medium skin (h={skin_h_n:.1}°): Neutral={skin_c_n:.4}, Frontier(prot)={skin_c_f:.4}, Frontier(unprot)={skin_c_u:.4}"
            );
            println!(
                "  [chart protection] foliage (h={fol_h_n:.1}°): Neutral={fol_c_n:.4} -> Frontier={fol_c_f:.4} | sky (h={sky_h_f:.1}°): prot={sky_c_f:.4} vs unprot={sky_c_u:.4} | cobalt (h={blue_h_f:.1}°): prot={blue_c_f:.4} vs unprot={blue_c_u:.4}"
            );
            assert!(skin_c_f < skin_c_u, "skin protection should reduce medium skin chroma on Frontier");
            assert!(blue_c_f < blue_c_u, "blue protection should reduce cobalt chroma on Frontier");
            assert!(fol_c_f > fol_c_n, "Frontier with saturation boost should still enrich green foliage");
        }
    }

    // Also render B&W (Tri-X) and Slide (Provia 100F) on colosseum (or chart if sample photos absent).
    let sample_for_bw_slide = photos.iter().find(|(n, _)| n == "colosseum").unwrap_or(&photos[0]);
    let colosseum = &sample_for_bw_slide.1;
    for (tag, stock) in [("bw_trix", &trix), ("slide_provia", &provia)] {
        let mut strips = Vec::new();
        for scanner in [LabScannerModel::Neutral, LabScannerModel::Frontier, LabScannerModel::Noritsu] {
            let mut p = RuntimeParams::default();
            p.camera.auto_exposure = false;
            p.film_render.grain.active = false;
            p.lab_scan.active = true;
            p.lab_scan.scanner = scanner;
            let pipe = Pipeline::new_with_spectral(stock.clone(), endura.clone(), p, &dir).unwrap();
            let m = Arc::new(pipe.meter_lab_scan(colosseum, 0.0));
            let img = pipe.with_lab_meter(m).process_with_backend(colosseum.clone(), &CpuBackend).0;
            let (med, rms) = srgb_median_and_rms_contrast(&img);
            println!("  {tag:12} | {scanner:?}: median={med:.3} rms={rms:.3}");
            strips.push(img);
        }
        let refs: Vec<&ImageBuf> = strips.iter().collect();
        save_srgb_png(&out.join(format!("eval_lab_{tag}.png")), &hstack(&refs));
    }

    println!("\n=== PART 2: REAL NEGATIVE 3-BAND CAST REMOVAL (CLEAN vs CORRUPTED) ===");
    let part2_targets: Vec<&(String, ImageBuf)> = photos
        .iter()
        .filter(|(n, _)| matches!(n.as_str(), "chart" | "colosseum" | "mirror" | "stairs"))
        .collect();
    for (name, img) in part2_targets {
        // Film the real photo onto Portra 400 density; evaluate BOTH clean and
        // crossover-corrupted scans (with a 6% clear rebate strip).
        let mut film_p = RuntimeParams::default();
        film_p.camera.auto_exposure = false;
        film_p.film_render.grain.active = false;
        film_p.film_render.glare.active = false;
        let film_pipe = Pipeline::new_with_spectral(portra.clone(), endura.clone(), film_p.clone(), &dir).unwrap();
        // `img` is sRGB-encoded and `film_p.io.input_cctf_decoding` is true, so pass directly.
        let cmy_clean = film_pipe.film_scene(img.clone());

        // Find median channel densities on the real photo so crossover pivots around its midtones.
        let mut ch_vals = [Vec::new(), Vec::new(), Vec::new()];
        for p in cmy_clean.data.chunks_exact(3) {
            for c in 0..3 {
                ch_vals[c].push(to_f64(p[c]));
            }
        }
        let mut mid_d = [0.8; 3];
        for c in 0..3 {
            let m = ch_vals[c].len() / 2;
            mid_d[c] = *ch_vals[c].select_nth_unstable_by(m, f64::total_cmp).1;
        }

        let conv_p = {
            let mut p = RuntimeParams::default();
            p.workflow.route = ROUTE_CONVERT_PRINT.into();
            p.io.input_cctf_decoding = false;
            p.film_render.grain.active = false;
            p.print_render.glare.active = false;
            p
        };
        let converter = FilmConverter::new(&portra, &conv_p).unwrap();
        let range = converter.density_range();
        let w = cmy_clean.width;
        let h = cmy_clean.height;
        let rebate_w = (w as f64 * 0.06).round() as u32;
        let total_w = w + rebate_w;

        let build_scan = |corrupt: bool| {
            let mut scan_data = Vec::with_capacity((total_w * h * 3) as usize);
            for y in 0..h {
                for x in 0..total_w {
                    let rgb = if x < rebate_w {
                        converter.forward([0.0; 3]).map(|v| v * 0.65)
                    } else {
                        let i = ((y * w + (x - rebate_w)) * 3) as usize;
                        let c = to_f64(cmy_clean.data[i]);
                        let m = to_f64(cmy_clean.data[i + 1]);
                        let yv = to_f64(cmy_clean.data[i + 2]);
                        let d = if corrupt {
                            let ur = c - mid_d[0];
                            let ub = yv - mid_d[2];
                            [
                                (c + 0.22 * ur + 0.14 * ur * ur).clamp(0.0, range[0] - 0.05),
                                m.clamp(0.0, range[1] - 0.05),
                                (yv - 0.18 * ub - 0.12 * ub * ub).clamp(0.0, range[2] - 0.05),
                            ]
                        } else {
                            [c, m, yv]
                        };
                        converter.forward(d).map(|v| v * 0.65)
                    };
                    for ch in rgb {
                        scan_data.push(from_f64(ch));
                    }
                }
            }
            ImageBuf::from_data(total_w, h, scan_data)
        };

        let clean_scan = build_scan(false);
        let mut p_clean = conv_p.clone();
        let f_clean = negative::detect_base(&portra, &p_clean, &clean_scan, None).unwrap();
        p_clean.film_render.base = f_clean.base;
        p_clean.film_render.convert.exposure_compensation_ev = f_clean.exposure_ev;
        let b_clean = f_clean
            .verdict
            .picture
            .as_ref()
            .and_then(|pic| PictureBounds::new([pic.x0, pic.y0, pic.x1, pic.y1]).ok())
            .unwrap_or_default();
        let fit_clean = negative::measure_cast(portra.clone(), endura.clone(), &p_clean, &dir, &clean_scan, &b_clean).unwrap();
        println!(
            "  {name:10} [clean  ] | conf={:.3}, r=(a={:+.3}, b={:+.3}), b=(a={:+.3}, b={:+.3})",
            fit_clean.confidence, fit_clean.r.a, fit_clean.r.b, fit_clean.b.a, fit_clean.b.b
        );

        let scan = build_scan(true);
        let mut p = conv_p.clone();
        let found = negative::detect_base(&portra, &p, &scan, None).unwrap();
        p.film_render.base = found.base;
        p.film_render.convert.exposure_compensation_ev = found.exposure_ev;
        let bounds = found
            .verdict
            .picture
            .as_ref()
            .and_then(|pic| PictureBounds::new([pic.x0, pic.y0, pic.x1, pic.y1]).ok())
            .unwrap_or_default();
        let fit = negative::measure_cast(portra.clone(), endura.clone(), &p, &dir, &scan, &bounds).unwrap();
        p.film_render.convert.cast_fit = Some(fit);
        println!(
            "  {name:10} [corrupt] | conf={:.3}, r=(a={:+.3}, b={:+.3}), b=(a={:+.3}, b={:+.3})",
            fit.confidence, fit.r.a, fit.r.b, fit.b.a, fit.b.b
        );
        if name == "chart" {
            assert!(fit.confidence > 0.65, "corrupted chart must measure with high confidence: {fit:?}");
            assert!(
                fit.r.a < -0.10 && fit.b.a > 0.10,
                "corrupted chart must recover correct inverse crossover signs: {fit:?}"
            );
        }

        let mut paper_strips = Vec::new();
        let mut lab_strips = Vec::new();
        for cr in [0.0f32, 0.5, 1.0] {
            let mut pp = p.clone();
            pp.film_render.convert.cast_removal = cr;
            let auto = negative::auto_print(portra.clone(), endura.clone(), &pp, &dir, &scan, &bounds).unwrap();
            pp.enlarger.m_filter_shift = auto.m_filter_shift as f32;
            pp.enlarger.y_filter_shift = auto.y_filter_shift as f32;
            pp.enlarger.print_exposure = auto.print_exposure as f32;
            paper_strips.push(
                Pipeline::new_with_spectral(portra.clone(), endura.clone(), pp, &dir)
                    .unwrap()
                    .process_with_backend(scan.clone(), &CpuBackend)
                    .0,
            );

            let mut pl = p.clone();
            pl.film_render.convert.cast_removal = cr;
            pl.lab_scan.active = true;
            pl.lab_scan.scanner = LabScannerModel::Frontier;
            pl.lab_scan.auto = LabAutoBalance::Off;
            let pipe = Pipeline::new_with_spectral(portra.clone(), endura.clone(), pl, &dir).unwrap();
            let m = Arc::new(pipe.meter_lab_scan(&scan, 0.0));
            lab_strips.push(pipe.with_lab_meter(m).process_with_backend(scan.clone(), &CpuBackend).0);
        }
        let pr: Vec<&ImageBuf> = paper_strips.iter().collect();
        let lr: Vec<&ImageBuf> = lab_strips.iter().collect();
        save_srgb_png(&out.join(format!("eval_cast_paper_{name}.png")), &hstack(&pr));
        save_srgb_png(&out.join(format!("eval_cast_lab_{name}.png")), &hstack(&lr));
    }
    println!("\nSaved evaluation PNGs to {}", out.display());
}
