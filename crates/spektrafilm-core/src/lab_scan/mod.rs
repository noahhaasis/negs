//! Direct lab-scanner output (bypassing paper printing).
//!
//! Pipeline from developed film densities to display-linear output:
//! 1. **Sensor + grey-axis inverse (L1):** 33³ tetrahedral LUT mapping film dye
//!    CMY → ISO 5-3 Status M net density above exact film base → scene stops
//!    (`0.0` at film mid-grey). Slides & B&W reversal skip L1 and enter from
//!    colorimetric linear Rec.709 RGB via `log2(rgb / 0.18)`.
//! 2. **Balance + operator keys:** `e -= b_auto + keys` (colour 1/12 stop per
//!    click, density 1/6 stop per click).
//! 3. **HyperTone:** `e -= h · φ(guide - guide_mid)` using the frame's
//!    blurred-luma guide from `LabMeter`.
//! 4. **Scanner look:** row-normalized 3×3 colour matrix, shadow/highlight
//!    tints, and smooth soft-clip tone curve `y = 0.18 · 2^f(s)`.
//! 5. **Output:** convert linear Rec.709 → output colour space, then run the
//!    existing gamut compression, scanner blur/denoise/USM, and output curve.

pub mod frontier_lut;
pub mod look;
pub mod lut;
pub mod meter;
pub mod status_m;

use std::sync::Arc;

use rayon::prelude::*;
use spektrafilm_gpu::ComputeBackend;
use spektrafilm_math::colorspace::{icc_rgb_to_rgb, RgbColourspace};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::from_f64;

use crate::gamut_compression::OutputGamutCompress;
use crate::params::{LabKeysParams, RuntimeParams};
use crate::pipeline::Pipeline;
use frontier_lut::{FrontierColorLut, FRONTIER_LUT_EMAX, FRONTIER_LUT_STEPS};
use look::{hypertone_phi, FilmKind, ScannerColorLut, ScannerLook, HYPERTONE_MAX_GAIN, MIDGRAY};
use lut::LabExposureLut;
use meter::LabMeter;

/// One click of a C/M/Y colour key in stops (`1/12` stop ≈ 0.025 log10).
pub const COLOR_KEY_STEP_STOPS: f64 = 1.0 / 12.0;

/// One click of the density key in stops (`1/6` stop ≈ 0.05 log10).
pub const DENSITY_KEY_STEP_STOPS: f64 = 1.0 / 6.0;

/// Operator key offsets in stops subtracted from `[R, G, B]` exposure stops:
/// `+D` darkens every channel; `+C/+M/+Y` adds cyan/magenta/yellow by
/// subtracting light from red/green/blue.
pub fn key_offsets_stops(keys: &LabKeysParams) -> [f64; 3] {
    let d = keys.d as f64 * DENSITY_KEY_STEP_STOPS;
    [
        d + keys.c as f64 * COLOR_KEY_STEP_STOPS,
        d + keys.m as f64 * COLOR_KEY_STEP_STOPS,
        d + keys.y as f64 * COLOR_KEY_STEP_STOPS,
    ]
}

/// Linear Rec.709 (sRGB primaries, D65) → `output_color_space` 3×3 matrix.
pub fn rec709_to_output_matrix(output_color_space: &str) -> [[f64; 3]; 3] {
    let rec709 = RgbColourspace::output("sRGB");
    let output = RgbColourspace::output(output_color_space);
    if output == rec709 {
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
    } else {
        icc_rgb_to_rgb(rec709, output)
    }
}

/// Convert a developed film buffer into scene-exposure stops for metering.
/// For negatives / B&W negatives this evaluates L1; for positive/slide inputs
/// `input` is linear Rec.709 RGB from `scan_spectral`.
pub fn to_stops_image(input: &ImageBuf, lut: Option<&LabExposureLut>) -> ImageBuf {
    let mut out = ImageBuf::new(input.width, input.height);
    match lut {
        Some(l1) => {
            out.data
                .par_chunks_exact_mut(3)
                .zip(input.data.par_chunks_exact(3))
                .for_each(|(dst, src)| {
                    let s = l1.stops([src[0] as f64, src[1] as f64, src[2] as f64]);
                    dst[0] = from_f64(s[0]);
                    dst[1] = from_f64(s[1]);
                    dst[2] = from_f64(s[2]);
                });
        }
        None => {
            out.data
                .par_chunks_exact_mut(3)
                .zip(input.data.par_chunks_exact(3))
                .for_each(|(dst, src)| {
                    for c in 0..3 {
                        let v = (src[c] as f64).max(1e-6);
                        dst[c] = from_f64((v / MIDGRAY).log2());
                    }
                });
        }
    }
    out
}

/// Per-pixel lab scan evaluator shared by CPU processing and unit tests.
pub struct LabScanPixel {
    pub lut: Option<Arc<LabExposureLut>>,
    pub look: ScannerLook,
    pub total_offset: [f64; 3],
    pub to_output: [[f64; 3]; 3],
}

impl LabScanPixel {
    pub fn new(pipeline: &Pipeline, meter: &LabMeter) -> Self {
        let kind = FilmKind::of(&pipeline.film);
        let lut = if kind.is_positive() {
            None
        } else {
            Some(LabExposureLut::for_pipeline(pipeline))
        };
        let look = ScannerLook::resolve(&pipeline.params.lab_scan, kind);
        let bal = meter.effective_balance(pipeline.params.lab_scan.auto, kind.is_bw(), kind.is_positive());
        let keys = key_offsets_stops(&pipeline.params.lab_scan.keys);
        let total_offset = [bal[0] + keys[0], bal[1] + keys[1], bal[2] + keys[2]];
        let to_output = rec709_to_output_matrix(&pipeline.params.io.output_color_space);
        Self { lut, look, total_offset, to_output }
    }

    /// Evaluate one pixel (film CMY density for negatives/B&W, or linear Rec.709
    /// RGB for slides) at optional HyperTone guide value `guide_stops`.
    #[inline]
    pub fn scan_pixel(&self, input: [f64; 3], guide_delta: f64) -> [f64; 3] {
        let raw_stops = match &self.lut {
            Some(l1) => l1.stops(input),
            None => input.map(|v| (v.max(1e-6) / MIDGRAY).log2()),
        };
        let ht = if self.look.hypertone > 0.0 {
            self.look.hypertone * HYPERTONE_MAX_GAIN * hypertone_phi(guide_delta)
        } else {
            0.0
        };
        let e = [
            raw_stops[0] - self.total_offset[0] - ht,
            raw_stops[1] - self.total_offset[1] - ht,
            raw_stops[2] - self.total_offset[2] - ht,
        ];
        let rec709 = self.look.apply(e);
        let m = &self.to_output;
        [
            m[0][0] * rec709[0] + m[0][1] * rec709[1] + m[0][2] * rec709[2],
            m[1][0] * rec709[0] + m[1][1] * rec709[1] + m[1][2] * rec709[2],
            m[2][0] * rec709[0] + m[2][1] * rec709[1] + m[2][2] * rec709[2],
        ]
    }
}

/// CPU lab scan stage, matching `stages::scanning` post-steps (gamut
/// compression, scanner blur, chroma denoise, unsharp mask, output encoding).
pub fn process_cpu(
    mut input: ImageBuf,
    pipeline: &Pipeline,
    meter: &LabMeter,
    backend: &dyn ComputeBackend,
    gamut: &OutputGamutCompress,
    tile: Option<(u32, u32, u32, u32)>,
    light: Option<&[f32]>,
) -> ImageBuf {
    let pixel = LabScanPixel::new(pipeline, meter);
    if let Some(light) = light {
        assert_eq!(light.len(), input.pixel_count(), "one light value per pixel");
    }
    let compress = gamut.is_active();
    let w = input.width;
    let h = input.height;
    let (full_w, full_h, ox, oy) = tile.unwrap_or((w, h, 0, 0));
    let inv_fw = 1.0 / (full_w.max(1) as f64);
    let inv_fh = 1.0 / (full_h.max(1) as f64);
    let use_ht = pixel.look.hypertone > 0.0;
    let guide_mid = meter.guide_mid as f64;

    input
        .data
        .par_chunks_exact_mut(w as usize * 3)
        .enumerate()
        .for_each(|(y, row)| {
            let v = (y as u32 + oy) as f64 * inv_fh + 0.5 * inv_fh;
            for x in 0..w as usize {
                let off = x * 3;
                let gd = if use_ht {
                    let u = (x as u32 + ox) as f64 * inv_fw + 0.5 * inv_fw;
                    meter.sample_guide(u, v) - guide_mid
                } else {
                    0.0
                };
                let mut out = pixel.scan_pixel(
                    [row[off] as f64, row[off + 1] as f64, row[off + 2] as f64],
                    gd,
                );
                // Dodging and burning, with no paper: the scan's linear light,
                // before the clip (`crate::dodge_burn`).
                if let Some(light) = light {
                    let m = f64::from(light[y * w as usize + x]);
                    for c in &mut out {
                        *c *= m;
                    }
                }
                if compress {
                    out = gamut.compress(out);
                } else {
                    for c in &mut out {
                        *c = c.clamp(0.0, 1.0);
                    }
                }
                row[off] = from_f64(out[0]);
                row[off + 1] = from_f64(out[1]);
                row[off + 2] = from_f64(out[2]);
            }
        });

    let params: &RuntimeParams = &pipeline.params;
    use crate::stages::scanning::sigma_px;
    if params.scanner.lens_blur > 0.0 {
        input = backend.gaussian_blur_owned(input, sigma_px(params.scanner.lens_blur, pipeline.pixel_scale()));
    }
    if let Some(cd) = crate::stages::scanning::chroma_denoise_params(params, full_w, full_h) {
        spektrafilm_gpu::chroma_denoise::apply(&mut input, &cd);
    }
    let [usm_sigma, usm_amount] = params.scanner.unsharp_mask;
    if usm_sigma > 0.0 && usm_amount > 0.0 {
        input = spektrafilm_model::diffusion::apply_unsharp_mask(input, sigma_px(usm_sigma, pipeline.pixel_scale()), usm_amount, backend);
    }
    if params.io.output_cctf_encoding {
        crate::stages::scanning::encode_output(&mut input, &params.io.output_color_space);
    }
    input
}

/// Owned GPU upload payload for `spektrafilm_gpu::LabScanGpuParams`.
pub struct OwnedLabScanGpu {
    pub is_slide: bool,
    pub is_bw: bool,
    pub sat_in_film: bool,
    pub has_color_lut: bool,
    pub lut_rgba: Vec<f32>,
    pub lut_steps: u32,
    pub lut_min: [f32; 3],
    pub lut_inv: [f32; 3],
    pub color_lut_rgba: &'static [f32],
    pub color_lut_steps: u32,
    pub color_lut_emax: f32,
    pub total_offset: [f32; 3],
    pub gamma: f32,
    pub midtone_contrast: f32,
    pub white: f32,
    pub black: f32,
    pub s_white: f32,
    pub s_black: f32,
    pub p_s: f32,
    pub p_t: f32,
    pub matrix: [[f32; 3]; 3],
    pub shadow_tint: [f32; 3],
    pub midtone_tint: [f32; 3],
    pub highlight_tint: [f32; 3],
    pub bw_tint: [f32; 3],
    pub subtractive_sat: f32,
    pub sat_damping: f32,
    pub skin_protect: f32,
    pub blue_protect: f32,
    pub shadow_desat: f32,
    pub highlight_desat: f32,
    pub hypertone: f32,
    pub guide: Vec<f32>,
    pub guide_w: u32,
    pub guide_h: u32,
    pub guide_mid: f32,
    pub to_output: [[f32; 3]; 3],
    pub full_w: u32,
    pub full_h: u32,
    pub tile_ox: u32,
    pub tile_oy: u32,
}

impl OwnedLabScanGpu {
    pub fn build(
        pipeline: &Pipeline,
        meter: &LabMeter,
        width: u32,
        height: u32,
        tile: Option<(u32, u32, u32, u32)>,
    ) -> Self {
        let pixel = LabScanPixel::new(pipeline, meter);
        let (is_slide, lut_rgba, lut_steps, lut_min, lut_inv) = match &pixel.lut {
            Some(l1) => (
                false,
                l1.to_gpu_rgba_f32(),
                l1.steps as u32,
                l1.data_min.map(|v| v as f32),
                l1.inv.map(|v| v as f32),
            ),
            None => (true, vec![0.0f32; 4], 1, [0.0; 3], [0.0; 3]),
        };
        let (has_color_lut, color_lut_rgba, color_lut_steps, color_lut_emax) =
            if !pixel.look.is_bw && pixel.look.color_lut == ScannerColorLut::Frontier350 {
                (
                    true,
                    FrontierColorLut::global().gpu_rgba_f32(),
                    FRONTIER_LUT_STEPS as u32,
                    FRONTIER_LUT_EMAX as f32,
                )
            } else {
                (false, &[][..], 1, 1.0)
            };
        let (full_w, full_h, tile_ox, tile_oy) = tile.unwrap_or((width, height, 0, 0));
        let f3 = |v: [f64; 3]| v.map(|x| x as f32);
        Self {
            is_slide,
            is_bw: pixel.look.is_bw,
            sat_in_film: pixel.look.sat_in_film,
            has_color_lut,
            lut_rgba,
            lut_steps,
            lut_min,
            lut_inv,
            color_lut_rgba,
            color_lut_steps,
            color_lut_emax,
            total_offset: f3(pixel.total_offset),
            gamma: pixel.look.gamma as f32,
            midtone_contrast: pixel.look.midtone_contrast as f32,
            white: pixel.look.white as f32,
            black: pixel.look.black as f32,
            s_white: pixel.look.s_white() as f32,
            s_black: pixel.look.s_black() as f32,
            p_s: pixel.look.p_s as f32,
            p_t: pixel.look.p_t as f32,
            matrix: pixel.look.matrix.map(f3),
            shadow_tint: f3(pixel.look.shadow_tint),
            midtone_tint: f3(pixel.look.midtone_tint),
            highlight_tint: f3(pixel.look.highlight_tint),
            bw_tint: f3(pixel.look.bw_tint),
            subtractive_sat: pixel.look.subtractive_sat as f32,
            sat_damping: pixel.look.sat_damping as f32,
            skin_protect: pixel.look.skin_protect as f32,
            blue_protect: pixel.look.blue_protect as f32,
            shadow_desat: pixel.look.shadow_desat as f32,
            highlight_desat: pixel.look.highlight_desat as f32,
            hypertone: (pixel.look.hypertone * HYPERTONE_MAX_GAIN) as f32,
            guide: meter.guide.clone(),
            guide_w: meter.guide_w,
            guide_h: meter.guide_h,
            guide_mid: meter.guide_mid,
            to_output: pixel.to_output.map(f3),
            full_w,
            full_h,
            tile_ox,
            tile_oy,
        }
    }

    pub fn as_gpu(&self) -> spektrafilm_gpu::LabScanGpuParams<'_> {
        spektrafilm_gpu::LabScanGpuParams {
            is_slide: self.is_slide,
            is_bw: self.is_bw,
            sat_in_film: self.sat_in_film,
            has_color_lut: self.has_color_lut,
            lut_rgba: &self.lut_rgba,
            lut_steps: self.lut_steps,
            lut_min: self.lut_min,
            lut_inv: self.lut_inv,
            color_lut_rgba: self.color_lut_rgba,
            color_lut_steps: self.color_lut_steps,
            color_lut_emax: self.color_lut_emax,
            total_offset: self.total_offset,
            gamma: self.gamma,
            midtone_contrast: self.midtone_contrast,
            white: self.white,
            black: self.black,
            s_white: self.s_white,
            s_black: self.s_black,
            p_s: self.p_s,
            p_t: self.p_t,
            matrix: self.matrix,
            shadow_tint: self.shadow_tint,
            midtone_tint: self.midtone_tint,
            highlight_tint: self.highlight_tint,
            bw_tint: self.bw_tint,
            subtractive_sat: self.subtractive_sat,
            sat_damping: self.sat_damping,
            skin_protect: self.skin_protect,
            blue_protect: self.blue_protect,
            shadow_desat: self.shadow_desat,
            highlight_desat: self.highlight_desat,
            hypertone: self.hypertone,
            guide: &self.guide,
            guide_w: self.guide_w,
            guide_h: self.guide_h,
            guide_mid: self.guide_mid,
            to_output: self.to_output,
            full_w: self.full_w,
            full_h: self.full_h,
            tile_ox: self.tile_ox,
            tile_oy: self.tile_oy,
        }
    }
}
