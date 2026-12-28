//! A portable, per-pixel version of the current film/paper look.
use std::{fmt::Write, path::Path};

use spektrafilm_gpu::cpu_backend::CpuBackend;
use spektrafilm_math::{image::ImageBuf, precision::from_f64};

use crate::{
    params::{LabAutoBalance, RuntimeParams},
    pipeline::Pipeline,
    profile,
};

/// Keep color and tone controls, removing operations that depend on an image's
/// dimensions, other pixels, or random noise. DIR's color inhibition is retained;
/// only its spatial diffusion is removed. Prep/Post edits are outside the film look.
///
/// Mirrors Python's `digest_params(lut_mode)` (experimental 28bf883,
/// `runtime/params_builder.py:103-138`) with one deliberate difference: the
/// manual exposure controls (camera exposure, print exposure and its
/// compensation) are kept, so the LUT matches the preview's tone. Upstream
/// resets them and re-adds exposure only as its LUT creator's input gain.
pub fn per_pixel_params(mut params: RuntimeParams) -> RuntimeParams {
    params.camera.auto_exposure = false;
    params.camera.lens_blur_um = 0.0;
    params.camera.diffusion_filter.active = false;
    params.film_render.grain.active = false;
    params.film_render.halation.active = false;
    params.film_render.halation.boost_ev = 0.0;
    params.film_render.dir_couplers.diffusion_size_um = 0.0;
    params.film_render.dir_couplers.diffusion_tail_um = 0.0;
    params.film_render.glare.active = false;
    params.enlarger.lens_blur = 0.0;
    params.enlarger.diffusion_filter.active = false;
    params.print_render.glare.active = false;
    params.scanner.lens_blur = 0.0;
    params.scanner.unsharp_mask = [0.0, 0.0];
    params.scanner.chroma_noise_reduction = 0.0;
    params.scanner.white_correction = false;
    params.scanner.black_correction = false;
    // A lab scanner's Auto balance and HyperTone meter the photograph, which
    // here would be the grid itself: its size would change the colours.
    params.lab_scan.auto = LabAutoBalance::Off;
    params.lab_scan.hypertone = Some(0.0);
    // Per-image trims: representable in a LUT, but corrections for one
    // negative. A LUT is image-agnostic, so upstream bakes them neutral.
    params.enlarger.y_filter_shift = 0.0;
    params.enlarger.m_filter_shift = 0.0;
    params.enlarger.preflash_exposure = 0.0;
    params.enlarger.preflash_y_filter_shift = 0.0;
    params.enlarger.preflash_m_filter_shift = 0.0;
    // Exact spectral compute: the acceleration LUTs would bake their
    // interpolation error into the sampled transform.
    params.settings.use_enlarger_lut = false;
    params.settings.use_scanner_lut = false;
    params.io.input_color_space = "sRGB".into();
    // Like the PNG loader, cube() decodes sRGB before calling the pipeline,
    // so the engine mustn't decode it again.
    params.io.input_cctf_decoding = false;
    params.io.output_color_space = "sRGB".into();
    params.io.output_cctf_encoding = true;
    params.io.upscale_factor = 1.0;
    params.io.photo_long_side_px = None;
    params.io.crop = false;
    params.io.rotate_cw = 0;
    params.io.flip = false;
    params.settings.preview_mode = false;
    params.post = Default::default();
    params.vignette = Default::default();
    params.prep = Default::default();
    params
}

fn grid(size: u32) -> Result<ImageBuf, String> {
    if !(2..=129).contains(&size) {
        return Err("LUT size must be between 2 and 129".into());
    }
    let mut image = ImageBuf::new(size, size * size);
    // CUBE order: red changes fastest, then green, then blue.
    for (i, pixel) in image.pixels_mut().enumerate() {
        let s = size as usize;
        let rgb = [i % s, (i / s) % s, i / (s * s)];
        for c in 0..3 {
            pixel[c] = from_f64(rgb[c] as f64 / (size - 1) as f64);
        }
    }
    Ok(image)
}

/// Build one spectral pipeline and render the complete grid in one pass.
/// No photograph or GPU is required. The caller commits the completed text to disk.
pub fn cube(
    data: &Path,
    film: &str,
    paper: &str,
    params: RuntimeParams,
    size: u32,
) -> Result<String, String> {
    let mut input = grid(size)?;
    for value in &mut input.data {
        *value = spektrafilm_math::precision::srgb_decode(*value);
    }
    let params = per_pixel_params(params);
    let scan_film = params.io.scan_film;
    let scanner = params.lab_scan.active.then(|| params.lab_scan.scanner.display_name());
    let print = if scan_film { film } else { paper };
    let pipeline = Pipeline::new_with_spectral(
        profile::load_profile_by_name(data, film).map_err(|e| e.to_string())?,
        profile::load_profile_by_name(data, print).map_err(|e| e.to_string())?,
        params,
        data,
    )?;
    let output = pipeline.process(input, &CpuBackend);
    // A lab scanner reads the film whatever else is chosen.
    let output_name = scanner.unwrap_or(if scan_film { "direct scan" } else { paper });
    let title = format!("Negs {film} - {output_name}").replace(['"', '\n', '\r'], " ");
    let metered = if scanner.is_some() {
        "# Excludes the lab scanner's Auto balance and HyperTone, which meter a photograph.\n"
    } else {
        ""
    };
    let mut text = format!(
        "# Created by Negs / spektrafilm\n\
         # Input: sRGB encoded, range 0..1. Output: sRGB encoded.\n\
         # Uses the current film/paper color and tone settings, including manual exposure.\n\
         # Excludes auto exposure, grain, halation, scatter, highlight boost, glare,\n\
         # diffusion, lens blur, sharpening, RAW development, resizing and Prep/Post edits.\n\
         {metered}\
         # Print filter shifts, preflash and scanner white/black correction are neutral.\n\
         # DIR color inhibition is retained without spatial diffusion.\n\
         TITLE \"{title}\"\nLUT_3D_SIZE {size}\n\
         DOMAIN_MIN 0.0 0.0 0.0\nDOMAIN_MAX 1.0 1.0 1.0\n\n"
    );
    for pixel in output.pixels() {
        if pixel.iter().any(|v| !v.is_finite()) {
            return Err("The selected settings produced non-finite LUT values".into());
        }
        // The scan is unclipped; like upstream's LUT creator (`np.clip(code,
        // 0, 1)` in `_bake_sublut`), the table holds [0, 1], which is what
        // applications expect within DOMAIN_MIN..DOMAIN_MAX.
        let [r, g, b] = [pixel[0], pixel[1], pixel[2]].map(|v| v.clamp(from_f64(0.0), from_f64(1.0)));
        writeln!(text, "{r:.8} {g:.8} {b:.8}").unwrap();
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_grid_has_red_fastest_and_rejects_unsafe_sizes() {
        for size in [0, 1, 130, u32::MAX] {
            assert!(grid(size).is_err());
        }
        let grid = grid(3).unwrap();
        assert_eq!((grid.width, grid.height), (3, 9));
        assert_eq!(grid.get(0, 0), [from_f64(0.0); 3]);
        assert_eq!(
            grid.get(1, 0),
            [from_f64(0.5), from_f64(0.0), from_f64(0.0)]
        );
        assert_eq!(
            grid.get(0, 1),
            [from_f64(0.0), from_f64(0.5), from_f64(0.0)]
        );
        assert_eq!(
            grid.get(0, 3),
            [from_f64(0.0), from_f64(0.0), from_f64(0.5)]
        );
        assert_eq!(grid.get(2, 8), [from_f64(1.0); 3]);
    }
}
