/// Scanning stage: convert print/film density back to RGB.
///
/// Dispatches the spectral integration to the GPU backend when available.
use rayon::prelude::*;
use spektrafilm_gpu::ComputeBackend;
use spektrafilm_math::colorspace::{self, RgbColourspace};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::tetra3d::tetrahedral_interp;
use spektrafilm_math::precision::{Scalar, from_f64};
use spektrafilm_math::spectral;

use crate::params::{OutputAdaptation, RuntimeParams};
use crate::profile::Profile;

/// Build a `steps × steps² × 3` ImageBuf holding the LUT-input cmy grid.
/// Same layout as the enlarger LUT helper in `printing.rs`.
fn build_lut_grid(steps: usize, data_min: [f64; 3], data_max: [f64; 3]) -> ImageBuf {
    let mut grid = ImageBuf::new(steps as u32, (steps * steps) as u32);
    let step_inv = (steps - 1) as f64;
    for i in 0..steps {
        let x_r = data_min[0] + (data_max[0] - data_min[0]) * (i as f64) / step_inv;
        for j in 0..steps {
            let x_g = data_min[1] + (data_max[1] - data_min[1]) * (j as f64) / step_inv;
            for k in 0..steps {
                let x_b = data_min[2] + (data_max[2] - data_min[2]) * (k as f64) / step_inv;
                let row = i * steps + j;
                let base = (row * steps + k) * 3;
                grid.data[base] = from_f64(x_r);
                grid.data[base + 1] = from_f64(x_g);
                grid.data[base + 2] = from_f64(x_b);
            }
        }
    }
    grid
}

/// Scanner LUT bounds. When scan_film=true: `-grain.density_min` to
/// `nanmax(film.density_curves)`. Else: `nanmin..nanmax` of
/// `print.density_curves`. Mirrors Python `ScanningStage._density_to_rgb`.
fn scanner_lut_bounds(profile: &Profile, params: &RuntimeParams) -> ([f64; 3], [f64; 3]) {
    let curves = profile.density_curves_f64();
    let mut dmin_curves = [f64::INFINITY; 3];
    let mut dmax_curves = [f64::NEG_INFINITY; 3];
    for row in &curves {
        for c in 0..3 {
            if !row[c].is_nan() {
                if row[c] < dmin_curves[c] {
                    dmin_curves[c] = row[c];
                }
                if row[c] > dmax_curves[c] {
                    dmax_curves[c] = row[c];
                }
            }
        }
    }
    let (data_min, data_max) = if params.io.scan_film {
        // On the scan_film path `profile` is the film.
        let gmin = crate::grain::density_min(profile, params);
        ([-gmin[0], -gmin[1], -gmin[2]], dmax_curves)
    } else {
        (dmin_curves, dmax_curves)
    };
    let mut dm = data_min;
    let mut dx = data_max;
    for c in 0..3 {
        if !dm[c].is_finite() {
            dm[c] = 0.0;
        }
        if !dx[c].is_finite() {
            dx[c] = 1.0;
        }
        if dx[c] <= dm[c] {
            dx[c] = dm[c] + 1.0;
        }
    }
    (dm, dx)
}

/// The scan through Python's `cmy_to_log_xyz`, then `10^log_xyz → CAT →
/// xyz_to_rgb` to get RGB, with the B&W/slide luminance remap on the
/// pre-CAT XYZ in between. With `lut` (`(data_min, data_max, steps)`),
/// `log_xyz` comes from a `steps³` LUT interpolated tetrahedrally per pixel
/// (Python's `use_scanner_lut`); without it, it's computed per pixel, as
/// Python does with the LUT off. Glare is added after this returns in RGB
/// space — algebraically equivalent to Python's add_glare-in-XYZ
/// because the matrices are linear (see comment in `scan()` below).
///
/// This LUTs the *same intermediate quantity* Python LUTs
/// (`cmy_to_log_xyz`), not the post-`10^x`/post-matrix RGB output —
/// interpolating the smoother log10-domain surface, for bit-identical
/// parity with Python's LUT path.
#[allow(clippy::too_many_arguments)]
fn scan_spectral_log_xyz(
    density_cmy: ImageBuf,
    channel_density: &[[f64; 3]],
    base_density: &[f64],
    illuminant: &[f64],
    normalization: f64,
    cat: &[[f64; 3]; 3],
    xyz_to_rgb: &[[f64; 3]; 3],
    lut: Option<([f64; 3], [f64; 3], usize)>,
    color_ref: &crate::color_reference::ColorReference,
) -> ImageBuf {
    let log_xyz_of = |image: &ImageBuf| {
        spektrafilm_gpu::cpu_backend::scan_log_xyz_cpu(
            image,
            channel_density,
            base_density,
            illuminant,
            normalization,
        )
    };
    // Exactly per pixel, or a log_xyz LUT — the same function Python LUTs.
    enum Source {
        Exact(Vec<f64>),
        Lut { table: Vec<f64>, steps: usize, data_min: [f64; 3], inv: [f64; 3] },
    }
    let source = match lut {
        None => Source::Exact(log_xyz_of(&density_cmy)),
        Some((data_min, data_max, steps)) => {
            let scale = (steps - 1) as f64;
            Source::Lut {
                table: log_xyz_of(&build_lut_grid(steps, data_min, data_max)),
                steps,
                data_min,
                inv: [
                    scale / (data_max[0] - data_min[0]),
                    scale / (data_max[1] - data_min[1]),
                    scale / (data_max[2] - data_min[2]),
                ],
            }
        }
    };
    let mut out = density_cmy;
    out.data.par_chunks_exact_mut(3).enumerate().for_each(|(i, dst)| {
        let log_xyz = match &source {
            Source::Exact(all) => [all[3 * i], all[3 * i + 1], all[3 * i + 2]],
            Source::Lut { table, steps, data_min, inv } => {
                let r = (dst[0] as f64 - data_min[0]) * inv[0];
                let g = (dst[1] as f64 - data_min[1]) * inv[1];
                let b = (dst[2] as f64 - data_min[2]) * inv[2];
                tetrahedral_interp(table, *steps, r, g, b)
            }
        };
        // Post-LUT: 10^log_xyz → CAT → xyz_to_rgb, mirroring Python's
        // `_density_to_rgb` AFTER the LUT call. bw_correction and
        // glare run after this returns (RGB space).
        let mut xyz = [
            10.0f64.powf(log_xyz[0]),
            10.0f64.powf(log_xyz[1]),
            10.0f64.powf(log_xyz[2]),
        ];
        // B&W/slide luminance remap on the pre-CAT scan XYZ (Python's
        // black_white_xyz_correction). Scalar scale from the Y channel;
        // no-op when color_ref has no remap.
        let scale = color_ref.xyz_scale(xyz[1]);
        if scale != 1.0 {
            xyz[0] *= scale;
            xyz[1] *= scale;
            xyz[2] *= scale;
        }
        let xa = cat[0][0] * xyz[0] + cat[0][1] * xyz[1] + cat[0][2] * xyz[2];
        let ya = cat[1][0] * xyz[0] + cat[1][1] * xyz[1] + cat[1][2] * xyz[2];
        let za = cat[2][0] * xyz[0] + cat[2][1] * xyz[1] + cat[2][2] * xyz[2];
        dst[0] = from_f64(xyz_to_rgb[0][0] * xa + xyz_to_rgb[0][1] * ya + xyz_to_rgb[0][2] * za);
        dst[1] = from_f64(xyz_to_rgb[1][0] * xa + xyz_to_rgb[1][1] * ya + xyz_to_rgb[1][2] * za);
        dst[2] = from_f64(xyz_to_rgb[2][0] * xa + xyz_to_rgb[2][1] * ya + xyz_to_rgb[2][2] * za);
    });
    out
}

/// The scan's luminance normalization `Σ illuminant·ȳ` and the viewing
/// illuminant's white (Y = 1), in f64 from the exact CMFs. Shared with the
/// GPU-resident chain's set-up so both scans normalise alike.
///
/// The white is computed at runtime (matches Python's
/// `XYZ_to_xy(integrate(illu, CMFs)/norm) → xy_to_xyZ`). The pre-computed
/// `illuminant_xyz_f64` constant is 3 ULPs off the runtime value because
/// Python's `contract(...)/norm` rounds Y slightly off 1.0, which xy_to_xyY
/// then corrects — replaying that chain is bit-exact.
pub(crate) fn scan_normalization_and_white(illuminant: &[f64], n_wl: usize) -> (f64, [f64; 3]) {
    // Python parity (81-element sum), with the f64 CMF_Y for the same
    // precision reason as the illuminant.
    let normalization: f64 = (0..n_wl)
        .map(|i| illuminant[i] * spectral::CMF_Y_F64[i])
        .sum();
    let mut illu_xyz_runtime = [0.0f64; 3];
    for i in 0..n_wl {
        illu_xyz_runtime[0] += illuminant[i] * spectral::CMF_X_F64[i];
        illu_xyz_runtime[1] += illuminant[i] * spectral::CMF_Y_F64[i];
        illu_xyz_runtime[2] += illuminant[i] * spectral::CMF_Z_F64[i];
    }
    for c in 0..3 {
        illu_xyz_runtime[c] /= normalization;
    }
    // XYZ_to_xy then xy_to_xyz roundtrip (renormalizes Y to exactly 1).
    let sum_xyz = illu_xyz_runtime[0] + illu_xyz_runtime[1] + illu_xyz_runtime[2];
    let vx = illu_xyz_runtime[0] / sum_xyz;
    let vy = illu_xyz_runtime[1] / sum_xyz;
    (normalization, colorspace::xy_to_xyz_f64(vx, vy))
}

/// The scanner's colour noise reduction for a `width` × `height` scan, its
/// radius taken from µm on the film. `None` when it's off. The CPU scan and
/// the GPU chains both use it.
pub fn chroma_denoise_params(
    params: &RuntimeParams,
    width: u32,
    height: u32,
) -> Option<spektrafilm_gpu::chroma_denoise::ChromaDenoiseParams> {
    let scanner = &params.scanner;
    let pix_um = crate::stages::filming::pixel_size_um(params.camera.film_format_mm, width, height);
    let luma = RgbColourspace::output(&params.io.output_color_space).rgb_to_xyz[1].map(|v| v as f32);
    spektrafilm_gpu::chroma_denoise::ChromaDenoiseParams::new(
        scanner.chroma_noise_reduction,
        scanner.chroma_noise_radius_um / pix_um,
        luma,
    )
}

pub fn scan(
    density_cmy: ImageBuf,
    profile: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    color_ref: &crate::color_reference::ColorReference,
    gamut: &crate::gamut_compression::OutputGamutCompress,
) -> ImageBuf {
    scan_tiled(density_cmy, profile, params, backend, color_ref, gamut, None, None, 1.0)
}

/// Colorimetric film scan to unclamped linear Rec.709 (sRGB primaries, D65),
/// with no glare, gamut compression, blur, sharpening, or output curve.
/// Used for slides and B&W reversal films entering the lab-scanner back end.
pub(crate) fn scan_film_linear_rec709(
    density_cmy: ImageBuf,
    film: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    color_ref: &crate::color_reference::ColorReference,
) -> ImageBuf {
    let channel_density: Vec<[f64; 3]> = film
        .data
        .channel_density
        .iter()
        .map(|row| {
            [
                row.first().copied().unwrap_or(0.0),
                row.get(1).copied().unwrap_or(0.0),
                row.get(2).copied().unwrap_or(0.0),
            ]
        })
        .collect();
    let base_density = crate::bases::film_base_density(film, params);
    let illuminant: Vec<f64> =
        crate::illuminants::select_illuminant_f64(&film.info.viewing_illuminant).into_owned();
    let n_wl = illuminant
        .len()
        .min(channel_density.len())
        .min(spectral::N_WAVELENGTHS);
    let (normalization, viewing_white) = scan_normalization_and_white(&illuminant, n_wl);
    let rec709 = RgbColourspace::output("sRGB");
    let adapt = output_adaptation(viewing_white, rec709, params.settings.output_adaptation);
    if color_ref.has_remap() {
        scan_spectral_log_xyz(
            density_cmy,
            &channel_density,
            &base_density,
            &illuminant,
            normalization,
            &adapt,
            &rec709.xyz_to_rgb,
            None,
            color_ref,
        )
    } else {
        backend.scan_spectral(
            &density_cmy,
            &channel_density,
            &base_density,
            &illuminant,
            normalization,
            &adapt,
            &rec709.xyz_to_rgb,
        )
    }
}

/// A scanner length in the export's pixels, in this frame's
/// ([`Pipeline::with_pixel_scale`](crate::pipeline::Pipeline::with_pixel_scale)).
pub(crate) fn sigma_px(sigma: f32, pixel_scale: f64) -> f32 {
    if pixel_scale >= 1.0 {
        return sigma;
    }
    spektrafilm_model::preview_scale::sigma(sigma as f64, pixel_scale) as f32
}

/// The glare's roughness and blur in a frame `pixel_scale` the export's size.
/// Its unevenness is drawn per pixel with one spread whatever the pixel's
/// size, so a reduced frame's is weakened to what averaging leaves of it.
pub(crate) fn glare_px(
    glare: &crate::params::GlareParams,
    scanner: &crate::params::ScannerParams,
    pixel_scale: f64,
) -> (f32, f32) {
    if pixel_scale >= 1.0 {
        return (glare.roughness, glare.blur);
    }
    let [usm_sigma, usm_amount] = scanner.unsharp_mask.map(f64::from);
    let filters = spektrafilm_model::preview_scale::NoiseFilters {
        blurs: vec![glare.blur.max(0.0) as f64, scanner.lens_blur.max(0.0) as f64],
        unsharp: if usm_sigma > 0.0 && usm_amount > 0.0 { vec![[usm_sigma, usm_amount]] } else { Vec::new() },
        bands: Vec::new(),
    };
    let spread = pixel_scale * spektrafilm_model::preview_scale::noise_gain(&filters, pixel_scale);
    ((glare.roughness as f64 * spread) as f32, sigma_px(glare.blur, pixel_scale))
}

pub(crate) fn scan_tiled(
    density_cmy: ImageBuf,
    profile: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    color_ref: &crate::color_reference::ColorReference,
    gamut: &crate::gamut_compression::OutputGamutCompress,
    tile: Option<(u32, u32, u32, u32)>,
    light: Option<&[f32]>,
    pixel_scale: f64,
) -> ImageBuf {
    // Python parity — channel_density / base_density are f64 in the JSON profile.
    let channel_density: Vec<[f64; 3]> = profile
        .data
        .channel_density
        .iter()
        .map(|row| {
            [
                row.get(0).copied().unwrap_or(0.0),
                row.get(1).copied().unwrap_or(0.0),
                row.get(2).copied().unwrap_or(0.0),
            ]
        })
        .collect();
    // `profile` is the film when scanning the film, else the print.
    let base_density = if params.io.scan_film {
        crate::bases::film_base_density(profile, params)
    } else {
        crate::bases::print_base_density(profile, params)
    };

    // Use the full-precision f64 illuminant — the f32 → f64 promotion of
    // the f32 constants drops ~7 digits per sample and accumulates ~5e-6
    // of drift in the scan stage after the 81-wavelength reduction.
    let illuminant: Vec<f64> =
        crate::illuminants::select_illuminant_f64(&profile.info.viewing_illuminant).into_owned();
    let n_wl = illuminant
        .len()
        .min(channel_density.len())
        .min(spectral::N_WAVELENGTHS);

    let (normalization, viewing_white) = scan_normalization_and_white(&illuminant, n_wl);
    // Build XYZ→RGB matrix with chromatic adaptation from viewing illuminant to output colorspace white.
    // Python's `colour.XYZ_to_RGB` applies CAT and the XYZ→RGB matrix as
    // TWO sequential matrix multiplies per pixel; pre-combining them
    // into one (M_rgb @ M_cat) loses ~1 ULP per output channel and
    // accumulates to ~5e-6 scan-stage drift. We keep them split for
    // CPU bit-parity; the GPU path can collapse them for performance.
    let output = RgbColourspace::output(&params.io.output_color_space);
    let adapt = output_adaptation(viewing_white, output, params.settings.output_adaptation);
    let base_xyz_to_rgb = output.xyz_to_rgb;

    // Dispatch spectral integration to backend (GPU or CPU). The backend
    // applies the two matrices in sequence — we pass them separately.
    //
    // `use_scanner_lut` path: evaluate `scan_spectral` on a 17³ CMY
    // grid and interpolate tetrahedrally per pixel. Glare is added in RGB
    // space after this returns (the existing post-step at the bottom
    // of this function), so swapping to the LUT path is glare-safe.
    // The faithful B&W/slide luminance remap (color_ref.has_remap) applies
    // per-pixel on the scan XYZ inside scan_spectral_log_xyz, the only path
    // that exposes the pre-CAT XYZ, so it runs whenever the remap is active,
    // with the LUT only if use_scanner_lut asks for it.
    let mut rgb = if color_ref.has_remap() || params.settings.use_scanner_lut {
        let lut = params.settings.use_scanner_lut.then(|| {
            let (data_min, data_max) = scanner_lut_bounds(profile, params);
            (data_min, data_max, params.settings.lut_resolution as usize)
        });
        scan_spectral_log_xyz(
            density_cmy,
            &channel_density,
            &base_density,
            &illuminant,
            normalization,
            &adapt,
            &base_xyz_to_rgb,
            lut,
            color_ref,
        )
    } else {
        let rgb = backend.scan_spectral(
            &density_cmy,
            &channel_density,
            &base_density,
            &illuminant,
            normalization,
            &adapt,
            &base_xyz_to_rgb,
        );
        drop(density_cmy);
        rgb
    };

    // Dodging and burning a scan with no paper (`crate::dodge_burn`): its
    // linear light, before glare, gamut compression and the output's curve.
    if let Some(light) = light {
        multiply_light(&mut rgb, light);
    }

    // White/black correction is fully handled by color_ref's XYZ luminance
    // remap (applied inside the scan paths above). For the combos where no
    // remap is built we apply nothing: scan_film+negative because upstream
    // Python explicitly skips it (`black_white_xyz_correction`: "do not
    // correct negative film scans"), and a positive print paper because
    // upstream crashes there (its printing exposure correction returns None)
    // — unsupported, and unrepresentable with the shipped profiles anyway.

    // Viewing glare (Python: `add_glare(xyz, illuminant_xyz, glare)` between scan_spectral
    // and chromatic adapt + matrix). Since CAT+matrix is linear, we equivalently add
    // glare in RGB space by pre-multiplying the illuminant XYZ through the same matrix.
    //   Python: rgb = M @ (xyz + g*illu) = M@xyz + g*(M@illu)
    //   Rust:   rgb = M @ xyz; then rgb += g * (M@illu)
    let glare = if params.io.scan_film {
        &params.film_render.glare
    } else {
        &params.print_render.glare
    };
    if glare.active && glare.percent > 0.0 {
        let (roughness, blur) = glare_px(glare, &params.scanner, pixel_scale);
        // Illuminant XYZ (Y=1) from the SPD (matches Python `contract('k,kl->l', illu, CMFs)/norm`).
        // Use the unnormalized integration here — the scaling cancels because we apply M next.
        let mut illu_xyz = [0.0f64; 3];
        for i in 0..n_wl {
            illu_xyz[0] += illuminant[i] * spectral::CMF_X_F64[i];
            illu_xyz[1] += illuminant[i] * spectral::CMF_Y_F64[i];
            illu_xyz[2] += illuminant[i] * spectral::CMF_Z_F64[i];
        }
        for c in 0..3 {
            illu_xyz[c] /= normalization;
        }
        // Two-step: M_base @ M_cat @ illu_xyz — same order as the
        // per-pixel scan path so the glare offset stays consistent.
        let xyz_adapt = [
            adapt[0][0] * illu_xyz[0] + adapt[0][1] * illu_xyz[1] + adapt[0][2] * illu_xyz[2],
            adapt[1][0] * illu_xyz[0] + adapt[1][1] * illu_xyz[1] + adapt[1][2] * illu_xyz[2],
            adapt[2][0] * illu_xyz[0] + adapt[2][1] * illu_xyz[1] + adapt[2][2] * illu_xyz[2],
        ];
        let glare_rgb_offset: [Scalar; 3] = [
            from_f64(
                base_xyz_to_rgb[0][0] * xyz_adapt[0]
                    + base_xyz_to_rgb[0][1] * xyz_adapt[1]
                    + base_xyz_to_rgb[0][2] * xyz_adapt[2],
            ),
            from_f64(
                base_xyz_to_rgb[1][0] * xyz_adapt[0]
                    + base_xyz_to_rgb[1][1] * xyz_adapt[1]
                    + base_xyz_to_rgb[1][2] * xyz_adapt[2],
            ),
            from_f64(
                base_xyz_to_rgb[2][0] * xyz_adapt[0]
                    + base_xyz_to_rgb[2][1] * xyz_adapt[1]
                    + base_xyz_to_rgb[2][2] * xyz_adapt[2],
            ),
        ];
        let glare_amount = if let Some((fw, _, ox, oy)) = tile {
            spektrafilm_model::glare::compute_random_glare_amount_tiled(
                rgb.width,
                rgb.height,
                glare.percent,
                roughness,
                blur,
                42,
                (ox, oy, fw),
            )
        } else {
            spektrafilm_model::glare::compute_random_glare_amount(
                rgb.width,
                rgb.height,
                glare.percent,
                roughness,
                blur,
                42, // fixed seed for reproducible parity tests; Python uses np.random which differs
            )
        };
        spektrafilm_model::glare::add_glare_with_amount(&mut rgb, &glare_amount, glare_rgb_offset);
    }

    // Output gamut compression — mirrors Python's `compress_rgb` after
    // XYZ→RGB and glare, before blur/unsharp. No-op when inactive.
    if gamut.is_active() {
        rgb.data.par_chunks_exact_mut(3).for_each(|px| {
            let out = gamut.compress([px[0] as f64, px[1] as f64, px[2] as f64]);
            px[0] = from_f64(out[0]);
            px[1] = from_f64(out[1]);
            px[2] = from_f64(out[2]);
        });
    }

    // Lens blur
    if params.scanner.lens_blur > 0.0 {
        rgb = backend.gaussian_blur_owned(rgb, sigma_px(params.scanner.lens_blur, pixel_scale));
    }

    // Colour noise reduction: the scanner software's, before it sharpens.
    let (phys_w, phys_h) = tile.map_or((rgb.width, rgb.height), |(fw, fh, _, _)| (fw, fh));
    if let Some(chroma) = chroma_denoise_params(params, phys_w, phys_h) {
        spektrafilm_gpu::chroma_denoise::apply(&mut rgb, &chroma);
    }

    // Unsharp mask
    let [usm_sigma, usm_amount] = params.scanner.unsharp_mask;
    if usm_sigma > 0.0 && usm_amount > 0.0 {
        rgb = spektrafilm_model::diffusion::apply_unsharp_mask(rgb, sigma_px(usm_sigma, pixel_scale), usm_amount, backend);
    }

    if params.io.output_cctf_encoding {
        encode_output(&mut rgb, &params.io.output_color_space);
    }

    rgb
}

/// Each pixel's three values times its `light`.
pub(crate) fn multiply_light(rgb: &mut ImageBuf, light: &[f32]) {
    assert_eq!(light.len(), rgb.pixel_count(), "one light value per pixel");
    rgb.data.par_chunks_exact_mut(3).zip(light.par_iter()).for_each(|(px, &m)| {
        for v in px {
            *v = from_f64(*v as f64 * f64::from(m));
        }
    });
}

/// The scan's CCTF encoding, without a clip: like Python, the scan returns
/// what the physics produces, highlights above 1 and the unsharp mask's
/// undershoot below 0 included. Each output space's curve treats values
/// outside [0, 1] as colour's does: sRGB, BT.2020, ROMM, V-Log and DaVinci
/// Intermediate extend linearly below 0, and the pure gammas (Adobe RGB,
/// DCI-P3) give NaN there, which the writers' clip turns into 0, the code
/// clipping first would have given.
/// Integer files and displays clip (`pipeline::clip_to_display`, `save.rs`).
/// The pipeline uses it too when a GPU chain returns linear RGB.
///
/// Python's `_apply_cctf_encoding` calls
/// `colour.RGB_to_RGB(rgb, output_cs, output_cs, apply_cctf_encoding=True)`,
/// which, even with src == dst, multiplies by `matrix_RGB_to_RGB(cs, cs)`.
/// That isn't the identity where colour stores published, rounded matrices:
/// off-diagonals around 1e-5 for sRGB and 1e-4 for ProPhoto. We apply it
/// too (the GPU chains as well), then encode with the space's own curve.
pub fn encode_output(rgb: &mut ImageBuf, output_color_space: &str) {
    let output = RgbColourspace::output(output_color_space);
    let m = output.rgb_to_rgb_self;
    let cctf = output.cctf;
    let encode = |v: f64| from_f64(cctf.encode(from_f64(v) as f64));
    rgb.data.par_chunks_exact_mut(3).for_each(|px| {
        let r = px[0] as f64;
        let g = px[1] as f64;
        let b = px[2] as f64;
        px[0] = encode(m[0][0] * r + m[0][1] * g + m[0][2] * b);
        px[1] = encode(m[1][0] * r + m[1][1] * g + m[1][2] * b);
        px[2] = encode(m[2][0] * r + m[2][1] * g + m[2][2] * b);
    });
}

/// The scan's XYZ adaptation, from the viewing illuminant's white to
/// `output`'s white (see [`OutputAdaptation`]). The CPU scan and the GPU
/// chains both use it.
pub fn output_adaptation(viewing_white: [f64; 3], output: &RgbColourspace, mode: OutputAdaptation) -> [[f64; 3]; 3] {
    let d65 = RgbColourspace::output("sRGB").whitepoint_xyz;
    let is_d65 = (0..3).all(|i| (output.whitepoint_xyz[i] - d65[i]).abs() < 1e-9);
    if mode == OutputAdaptation::Direct || is_d65 {
        return colorspace::chromatic_adaptation_matrix_f64(viewing_white, output.whitepoint_xyz);
    }
    colorspace::mat3_mul3_f64(
        &colorspace::bradford_matrix(d65, output.whitepoint_xyz),
        &colorspace::chromatic_adaptation_matrix_f64(viewing_white, d65),
    )
}

/// Re-encode a finished `from` image in `to`, clipped to [0, 1]: decode,
/// convert through XYZ with Bradford between the whitepoints (as ICC does,
/// and as a [`OutputAdaptation::ViaD65`] render encodes a non-D65 space, so
/// a converted render matches one rendered in `to` within `from`'s gamut),
/// encode. `encoded` false means the image is linear and stays linear.
/// Converting doesn't widen the gamut: an sRGB render saved as Display P3
/// keeps sRGB's colours.
pub fn convert_output(rgb: &mut ImageBuf, from: &str, to: &str, encoded: bool) {
    let (from, to) = (RgbColourspace::output(from), RgbColourspace::output(to));
    if from == to {
        return;
    }
    let m = colorspace::icc_rgb_to_rgb(from, to);
    let (decode, encode) = (from.cctf, to.cctf);
    rgb.data.par_chunks_exact_mut(3).for_each(|px| {
        let lin = [0, 1, 2].map(|i| {
            let v = px[i] as f64;
            if encoded { decode.decode(v.clamp(0.0, 1.0)) } else { v }
        });
        for (i, row) in m.iter().enumerate() {
            let v = (row[0] * lin[0] + row[1] * lin[1] + row[2] * lin[2]).clamp(0.0, 1.0);
            px[i] = from_f64(if encoded { encode.encode(v) } else { v });
        }
    });
}

pub fn process(
    density_cmy: ImageBuf,
    profile: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    color_ref: &crate::color_reference::ColorReference,
    gamut: &crate::gamut_compression::OutputGamutCompress,
) -> ImageBuf {
    scan(density_cmy, profile, params, backend, color_ref, gamut)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn converted(rgb: [f64; 3], to: &str) -> [f64; 3] {
        let mut img = ImageBuf::from_data(1, 1, rgb.map(from_f64).to_vec());
        convert_output(&mut img, "sRGB", to, true);
        [0, 1, 2].map(|i| img.data[i] as f64)
    }

    #[test]
    fn convert_output_keeps_white_and_moves_primaries_inside() {
        for to in ["Display P3", "Adobe RGB (1998)", "ProPhoto RGB"] {
            for (a, b) in converted([1.0; 3], to).iter().zip([1.0; 3]) {
                assert!((a - b).abs() < 1e-3, "{to}: white");
            }
        }
        // sRGB red in Display P3, as Apple's ColorSync gives it.
        let red = converted([1.0, 0.0, 0.0], "Display P3");
        for (a, b) in red.iter().zip([0.9175, 0.2003, 0.1386]) {
            assert!((a - b).abs() < 1e-3, "{red:?}");
        }
        assert_eq!(converted([0.25, 0.5, 0.75], "sRGB"), [0.25, 0.5, 0.75].map(|v| from_f64(v) as f64));
    }
}
