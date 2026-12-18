//! Edge-following brush masks ("Keep to edges", Step 4 of r33).
//!
//! Two-stage refinement on a pre-Prep log guide image:
//! 1. **Local tone/colour similarity to the stroke's core:** along each paint
//!    stroke's centerline, sample the photograph's median log feature in a
//!    small core disk; attenuate pixels whose feature diverges strongly from
//!    their nearest core sample. Because the core is tracked locally along the
//!    stroke, smooth sky/sunset gradients stay evenly covered while roofs,
//!    trees and horizons drop cleanly to zero.
//! 2. **Guided filter via a fixed ~0.7 MP coefficient map:** compute smooth
//!    linear coefficients `(A, B)` once on a fixed-size guide map (~1024×683
//!    on 3:2) over the stroke's padded bounding box, then bilinearly sample
//!    `(A, B)` at any target render size or tile and evaluate
//!    `M_full * clamp(A · I_full + B, 0, 1)` against the target-resolution
//!    pre-Prep pixel `I_full` and exact target-resolution geometric brush
//!    `M_full`.
//!
//! Filtering the tone matte `T` (padded by `2R` beyond the brush) and
//! multiplying by exact `M_full` at evaluation time keeps firm brushes
//! (`softness = 0`) razor-sharp at full resolution, prevents small brushes
//! from attenuating in flat regions, and guarantees zero leakage outside the
//! painted area. Rubbing-out strokes (`erase: true`) multiply out cleanly at
//! target resolution after refinement so they never shift remaining strokes.

use rayon::prelude::*;

use crate::{
    colorspace::{Cctf, RgbColourspace},
    image::ImageBuf,
    light_mask::{self, Coverage, Grid, Rect, Stroke},
    precision::to_f64,
};

/// Target pixel count for the fixed guide map (~1024×683 on a 3:2 frame).
const GUIDE_TARGET_PIXELS: f64 = 1024.0 * 683.0;
/// Upper bound on either side of the guide map (keeps wide panoramas sharp
/// vertically without blowing up memory).
const GUIDE_MAX_SIDE: u32 = 2048;

/// Tunable parameters for the edge-following refinement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeParams {
    /// Guided filter box radius as a fraction of `sqrt(gw * gh)` (~12 px on 1024×683).
    pub radius_frac: f64,
    /// Guided filter regularization `eps` in stops².
    pub eps: f64,
    /// Feature distance (in stops) below which tone similarity is 1.0.
    pub tone_lo: f32,
    /// Feature distance (in stops) above which tone similarity is 0.0.
    pub tone_hi: f32,
    /// Weight on log chromaticity `(log2(R/Y), log2(B/Y))` relative to log
    /// luminance `log2(Y)`. `0.0` uses pure 1-channel log luminance.
    pub chroma_weight: f32,
}

impl Default for EdgeParams {
    fn default() -> Self {
        Self {
            radius_frac: 0.014,
            eps: 0.06,
            tone_lo: 0.50,
            tone_hi: 1.50,
            chroma_weight: 0.40,
        }
    }
}

/// Fixed-resolution pre-Prep guide map for one source photograph.
///
/// Built once from the decoded (and healed) photograph before Prep, film, or
/// paper, so changing film stock, paper, Print exposure, or Prep sliders never
/// shifts an edge-following mask, and every preview size and export tile shares
/// one consistent guide.
#[derive(Clone, Debug)]
pub struct EdgeGuide {
    pub width: u32,
    pub height: u32,
    /// Linear luminance weights (row 1 of `input_space.rgb_to_xyz`).
    pub luma_weights: [f32; 3],
    /// Transfer function to decode if input pixels are CCTF-encoded; `Linear`
    /// when input is already linear light.
    pub input_cctf: Cctf,
    /// Adaptive per-channel + luminance floors `[R, G, B, Y]` so underexposed
    /// RAWs and orange-masked colour negatives keep clean stops without
    /// crushing shadows or amplifying deep-shadow sensor noise.
    pub floors: [f32; 4],
    /// Downsampled linear RGB on `(width, height)`, stored as `[R, G, B]`
    /// channel planes so feature extraction for any `chroma_weight` is instant.
    pub r: Vec<f32>,
    pub g: Vec<f32>,
    pub b: Vec<f32>,
    pub y: Vec<f32>,
}

/// Dimensions of the fixed guide map for a source of `width × height`.
pub fn guide_dimensions(width: u32, height: u32) -> (u32, u32) {
    let w = width.max(1);
    let h = height.max(1);
    let area = f64::from(w) * f64::from(h);
    let max_side = w.max(h);
    if area <= GUIDE_TARGET_PIXELS && max_side <= GUIDE_MAX_SIDE {
        return (w, h);
    }
    let scale_area = (GUIDE_TARGET_PIXELS / area).sqrt();
    let scale_side = f64::from(GUIDE_MAX_SIDE) / f64::from(max_side);
    let scale = scale_area.min(scale_side);
    let gw = (f64::from(w) * scale).round().max(1.0) as u32;
    let gh = (f64::from(h) * scale).round().max(1.0) as u32;
    (gw, gh)
}

#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
    first_w: f64,
    last_w: f64,
    inv_len: f64,
}

fn box_spans(src: usize, dst: usize) -> Vec<Span> {
    let scale = src as f64 / dst as f64;
    (0..dst)
        .map(|i| {
            let lo = i as f64 * scale;
            let hi = (i + 1) as f64 * scale;
            let start = (lo.floor() as usize).min(src - 1);
            let end = (hi.ceil() as usize).clamp(start + 1, src);
            let first_w = ((start + 1) as f64).min(hi) - lo;
            let last_w = if end == start + 1 {
                first_w
            } else {
                hi - (end - 1) as f64
            };
            Span {
                start,
                end,
                first_w,
                last_w,
                inv_len: 1.0 / (hi - lo),
            }
        })
        .collect()
}

fn decode_linear_rgb(p: &[crate::Scalar], cctf: Cctf) -> [f32; 3] {
    let mut rgb = [to_f64(p[0]), to_f64(p[1]), to_f64(p[2])];
    if cctf != Cctf::Linear {
        for v in &mut rgb {
            *v = cctf.decode(*v);
        }
    }
    [
        if rgb[0].is_finite() { rgb[0].max(0.0) as f32 } else { 0.0 },
        if rgb[1].is_finite() { rgb[1].max(0.0) as f32 } else { 0.0 },
        if rgb[2].is_finite() { rgb[2].max(0.0) as f32 } else { 0.0 },
    ]
}

fn median_floor(values: &[f32]) -> f32 {
    if values.is_empty() {
        return 0.001;
    }
    // Sample up to ~16k evenly spaced pixels so finding the median is O(1) ms.
    let step = (values.len() / 16384).max(1);
    let mut sample: Vec<f32> = values.iter().step_by(step).copied().filter(|v| v.is_finite() && *v > 0.0).collect();
    if sample.is_empty() {
        return 0.001;
    }
    let mid = sample.len() / 2;
    let (_, med, _) = sample.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
    (*med * 0.005).clamp(1e-5, 0.01)
}

impl EdgeGuide {
    /// Builds the fixed guide map from a whole pre-Prep image.
    /// Bit-identical to [`Self::from_bands`].
    pub fn from_image(image: &ImageBuf, input_color_space: &str, decode_cctf: bool) -> Self {
        let space = RgbColourspace::input(input_color_space);
        let cctf = if decode_cctf { space.cctf } else { Cctf::Linear };
        let luma_weights = space.rgb_to_xyz[1].map(|v| v as f32);
        let (w, h) = (image.width as usize, image.height as usize);
        let (gw, gh) = guide_dimensions(image.width, image.height);
        let (gwu, ghu) = (gw as usize, gh as usize);
        let x_spans = box_spans(w, gwu);
        let y_spans = box_spans(h, ghu);

        let mut r = vec![0.0f32; gwu * ghu];
        let mut g = vec![0.0f32; gwu * ghu];
        let mut b = vec![0.0f32; gwu * ghu];
        let mut y = vec![0.0f32; gwu * ghu];

        r.par_chunks_mut(gwu)
            .zip(g.par_chunks_mut(gwu))
            .zip(b.par_chunks_mut(gwu))
            .zip(y.par_chunks_mut(gwu))
            .enumerate()
            .for_each(|(gy, (((rr, gg), bb), yy))| {
                downsample_row(
                    &image.data,
                    w,
                    0,
                    y_spans[gy],
                    &x_spans,
                    cctf,
                    luma_weights,
                    rr,
                    gg,
                    bb,
                    yy,
                );
            });

        let floors = [median_floor(&r), median_floor(&g), median_floor(&b), median_floor(&y)];
        Self { width: gw, height: gh, luma_weights, input_cctf: cctf, floors, r, g, b, y }
    }

    /// Streaming version for tiled export: reads horizontal bands via
    /// `extract_rows(y0, rows)` and produces a bit-identical [`EdgeGuide`]
    /// without materialising the full-resolution image in memory.
    pub fn from_bands<E>(
        width: u32,
        height: u32,
        input_color_space: &str,
        decode_cctf: bool,
        mut extract_rows: impl FnMut(u32, u32) -> Result<ImageBuf, E>,
    ) -> Result<Self, E> {
        let space = RgbColourspace::input(input_color_space);
        let cctf = if decode_cctf { space.cctf } else { Cctf::Linear };
        let luma_weights = space.rgb_to_xyz[1].map(|v| v as f32);
        let (w, h) = (width as usize, height as usize);
        let (gw, gh) = guide_dimensions(width, height);
        let (gwu, ghu) = (gw as usize, gh as usize);
        let x_spans = box_spans(w, gwu);
        let y_spans = box_spans(h, ghu);

        let mut r = vec![0.0f32; gwu * ghu];
        let mut g = vec![0.0f32; gwu * ghu];
        let mut b = vec![0.0f32; gwu * ghu];
        let mut y = vec![0.0f32; gwu * ghu];

        const STRIP_GUIDE_ROWS: usize = 32;
        let mut gy0 = 0;
        while gy0 < ghu {
            let gy1 = (gy0 + STRIP_GUIDE_ROWS).min(ghu);
            let src_y0 = y_spans[gy0].start;
            let src_y1 = y_spans[gy1 - 1].end;
            let band = extract_rows(src_y0 as u32, (src_y1 - src_y0) as u32)?;

            r[gy0 * gwu..gy1 * gwu]
                .par_chunks_mut(gwu)
                .zip(g[gy0 * gwu..gy1 * gwu].par_chunks_mut(gwu))
                .zip(b[gy0 * gwu..gy1 * gwu].par_chunks_mut(gwu))
                .zip(y[gy0 * gwu..gy1 * gwu].par_chunks_mut(gwu))
                .enumerate()
                .for_each(|(di, (((rr, gg), bb), yy))| {
                    downsample_row(
                        &band.data,
                        w,
                        src_y0,
                        y_spans[gy0 + di],
                        &x_spans,
                        cctf,
                        luma_weights,
                        rr,
                        gg,
                        bb,
                        yy,
                    );
                });
            gy0 = gy1;
        }

        let floors = [median_floor(&r), median_floor(&g), median_floor(&b), median_floor(&y)];
        Ok(Self { width: gw, height: gh, luma_weights, input_cctf: cctf, floors, r, g, b, y })
    }

    #[inline]
    fn feature_from_linear(&self, r: f32, g: f32, b: f32, chroma_weight: f32) -> [f32; 3] {
        let y = (self.luma_weights[0] * r + self.luma_weights[1] * g + self.luma_weights[2] * b).max(0.0);
        let l = (y + self.floors[3]).log2();
        if chroma_weight == 0.0 {
            [l, 0.0, 0.0]
        } else {
            // Per-channel proportional chroma floor prevents single-channel
            // shot noise from spiking log(R/Y) or log(B/Y) while remaining
            // invariant to orange-masked colour negatives.
            let inv_fy = 1.0 / self.floors[3].max(1e-6);
            let cy = self.floors[3].max(0.06 * y);
            let cr = self.floors[0].max(0.06 * y * (self.floors[0] * inv_fy));
            let cb = self.floors[2].max(0.06 * y * (self.floors[2] * inv_fy));
            let ly = (y + cy).log2();
            let lr = (r + cr).log2() - ly;
            let lb = (b + cb).log2() - ly;
            [l, chroma_weight * lr, chroma_weight * lb]
        }
    }

    #[inline]
    fn feature_at_guide(&self, idx: usize, chroma_weight: f32) -> [f32; 3] {
        let y = self.y[idx];
        let l = (y + self.floors[3]).log2();
        if chroma_weight == 0.0 {
            [l, 0.0, 0.0]
        } else {
            let inv_fy = 1.0 / self.floors[3].max(1e-6);
            let cy = self.floors[3].max(0.06 * y);
            let cr = self.floors[0].max(0.06 * y * (self.floors[0] * inv_fy));
            let cb = self.floors[2].max(0.06 * y * (self.floors[2] * inv_fy));
            let ly = (y + cy).log2();
            let lr = (self.r[idx] + cr).log2() - ly;
            let lb = (self.b[idx] + cb).log2() - ly;
            [l, chroma_weight * lr, chroma_weight * lb]
        }
    }

    #[inline]
    fn feature_from_pixel(&self, p: &[crate::Scalar], chroma_weight: f32) -> [f32; 3] {
        let [r, g, b] = decode_linear_rgb(p, self.input_cctf);
        self.feature_from_linear(r, g, b, chroma_weight)
    }
}

#[allow(clippy::too_many_arguments)]
fn downsample_row(
    band: &[crate::Scalar],
    src_w: usize,
    band_y0: usize,
    ys: Span,
    x_spans: &[Span],
    cctf: Cctf,
    luma_w: [f32; 3],
    out_r: &mut [f32],
    out_g: &mut [f32],
    out_b: &mut [f32],
    out_y: &mut [f32],
) {
    let gw = x_spans.len();
    let mut acc_r = vec![0.0f64; gw];
    let mut acc_g = vec![0.0f64; gw];
    let mut acc_b = vec![0.0f64; gw];
    for sy in ys.start..ys.end {
        let wy = if sy == ys.start {
            ys.first_w
        } else if sy + 1 == ys.end {
            ys.last_w
        } else {
            1.0
        };
        let row = &band[(sy - band_y0) * src_w * 3..(sy - band_y0 + 1) * src_w * 3];
        for (gx, xs) in x_spans.iter().enumerate() {
            let mut sr = 0.0f64;
            let mut sg = 0.0f64;
            let mut sb = 0.0f64;
            for sx in xs.start..xs.end {
                let wx = if sx == xs.start {
                    xs.first_w
                } else if sx + 1 == xs.end {
                    xs.last_w
                } else {
                    1.0
                };
                let [r, g, b] = decode_linear_rgb(&row[sx * 3..sx * 3 + 3], cctf);
                sr += f64::from(r) * wx;
                sg += f64::from(g) * wx;
                sb += f64::from(b) * wx;
            }
            let scale = wy * xs.inv_len * ys.inv_len;
            acc_r[gx] += sr * scale;
            acc_g[gx] += sg * scale;
            acc_b[gx] += sb * scale;
        }
    }
    for gx in 0..gw {
        let r = acc_r[gx] as f32;
        let g = acc_g[gx] as f32;
        let b = acc_b[gx] as f32;
        out_r[gx] = r;
        out_g[gx] = g;
        out_b[gx] = b;
        out_y[gx] = (luma_w[0] * r + luma_w[1] * g + luma_w[2] * b).max(0.0);
    }
}

/// Guided-filter coefficients on a tight bounding box of the guide map.
#[derive(Clone, Debug)]
enum Coeffs {
    /// Pure log-luminance: `S = clamp(a * I0 + b, 0, 1)`.
    Luma { a: Vec<f32>, b: Vec<f32> },
    /// Log-luminance + log-chroma: `S = clamp(a0*I0 + a1*I1 + a2*I2 + b, 0, 1)`.
    Color { a0: Vec<f32>, a1: Vec<f32>, a2: Vec<f32>, b: Vec<f32> },
}

/// One contiguous run of paint strokes, followed by any erase strokes that
/// immediately follow it in stroke order.
#[derive(Clone, Debug)]
struct PaintRun {
    paint_strokes: Vec<Stroke>,
    erase_after: Vec<Stroke>,
    /// Bounding box on the guide map `(gx, gy, gw, gh)` over which `coeffs`
    /// is defined (padded beyond the paint strokes so bilinear sampling never
    /// hits a boundary).
    coeff_rect: Rect,
    coeffs: Coeffs,
}

/// Precomputed edge-following brush mask ready to evaluate at any render size
/// or tile against the target-resolution pre-Prep image.
///
/// Depends only on the source [`EdgeGuide`] and the brush's strokes — never on
/// `stops`, film, paper, or Prep.
#[derive(Clone, Debug)]
pub struct PreparedEdgeBrush {
    guide_size: (u32, u32),
    chroma_weight: f32,
    runs: Vec<PaintRun>,
}

impl PreparedEdgeBrush {
    /// Builds edge-following coefficients for `strokes` on `guide`.
    /// Returns `None` if there are no paint strokes.
    pub fn build(strokes: &[Stroke], guide: &EdgeGuide, params: EdgeParams) -> Option<Self> {
        // Partition strokes into runs: [paint..., erase...], [paint..., erase...], ...
        let mut runs_raw: Vec<(Vec<Stroke>, Vec<Stroke>)> = Vec::new();
        for s in strokes {
            if s.erase {
                if let Some((_, erases)) = runs_raw.last_mut() {
                    erases.push(s.clone());
                }
                // Leading erase strokes before any paint cover nothing.
            } else {
                match runs_raw.last_mut() {
                    Some((paints, erases)) if erases.is_empty() => paints.push(s.clone()),
                    _ => runs_raw.push((vec![s.clone()], Vec::new())),
                }
            }
        }
        if runs_raw.is_empty() {
            return None;
        }

        let guide_area_side = (f64::from(guide.width) * f64::from(guide.height)).sqrt();
        let radius = (params.radius_frac * guide_area_side).round().max(1.0) as usize;

        let mut runs = Vec::with_capacity(runs_raw.len());
        for (paint_strokes, erase_after) in runs_raw {
            if let Some(run) = build_paint_run(paint_strokes, erase_after, guide, radius, params) {
                runs.push(run);
            }
        }
        if runs.is_empty() {
            return None;
        }
        Some(Self {
            guide_size: (guide.width, guide.height),
            chroma_weight: params.chroma_weight,
            runs,
        })
    }

    /// Evaluates the refined coverage `[0, 1]` on `grid`, reading pre-Prep RGB
    /// pixels from `pre_prep` (which must have dimensions `grid.size`).
    pub fn coverage(&self, grid: &Grid, pre_prep: &ImageBuf, guide: &EdgeGuide) -> Option<Coverage> {
        debug_assert_eq!((pre_prep.width, pre_prep.height), grid.size);
        let mut combined: Option<Coverage> = None;

        for run in &self.runs {
            let Some(mut geom) = light_mask::paint_coverage(&run.paint_strokes, grid) else {
                // Even if this paint run misses `grid`, its trailing erases might
                // still cut into an earlier paint run.
                if let Some(out) = combined.as_mut() {
                    light_mask::apply_erases(out, &run.erase_after, grid);
                }
                continue;
            };

            apply_guided_matte(&mut geom, grid, pre_prep, guide, self.guide_size, self.chroma_weight, run);

            combined = match combined {
                None => Some(geom),
                Some(prev) => Some(merge_max(prev, geom)),
            };
            if let Some(out) = combined.as_mut() {
                light_mask::apply_erases(out, &run.erase_after, grid);
            }
        }
        combined
    }
}

fn merge_max(a: Coverage, b: Coverage) -> Coverage {
    let x0 = a.rect.0.min(b.rect.0);
    let y0 = a.rect.1.min(b.rect.1);
    let x1 = (a.rect.0 + a.rect.2).max(b.rect.0 + b.rect.2);
    let y1 = (a.rect.1 + a.rect.3).max(b.rect.1 + b.rect.3);
    let (rw, rh) = (x1 - x0, y1 - y0);
    let mut values = vec![0.0f32; rw as usize * rh as usize];
    for c in [&a, &b] {
        let (cx, cy, cw, _) = c.rect;
        for (j, row) in c.values.chunks(cw as usize).enumerate() {
            let start = (cy - y0 + j as u32) as usize * rw as usize + (cx - x0) as usize;
            for (dst, &src) in values[start..start + cw as usize].iter_mut().zip(row) {
                if src > *dst {
                    *dst = src;
                }
            }
        }
    }
    Coverage { rect: (x0, y0, rw, rh), values }
}

fn apply_guided_matte(
    geom: &mut Coverage,
    grid: &Grid,
    pre_prep: &ImageBuf,
    guide: &EdgeGuide,
    guide_size: (u32, u32),
    chroma_weight: f32,
    run: &PaintRun,
) {
    let (rx, ry, rw, _) = geom.rect;
    let (rwu, tile_w) = (rw as usize, pre_prep.width as usize);
    let (full_w, full_h) = (f64::from(grid.full.0), f64::from(grid.full.1));
    let (gw, gh) = (f64::from(guide_size.0), f64::from(guide_size.1));
    let (cx, cy, cw, ch) = run.coeff_rect;
    let (cx_f, cy_f) = (f64::from(cx), f64::from(cy));
    let (max_x, max_y) = (cw.saturating_sub(1) as f64, ch.saturating_sub(1) as f64);
    let cwu = cw as usize;

    geom.values
        .par_chunks_mut(rwu)
        .enumerate()
        .for_each(|(j, row)| {
            let ly = ry as usize + j;
            let v = (f64::from(grid.origin.1) + ly as f64 + 0.5) / full_h;
            let gy = (v * gh - 0.5 - cy_f).clamp(0.0, max_y);
            let y0 = gy.floor() as usize;
            let y1 = (y0 + 1).min(ch as usize - 1);
            let ty = (gy - y0 as f64) as f32;
            let px_row = &pre_prep.data[ly * tile_w * 3..(ly + 1) * tile_w * 3];

            for (i, m) in row.iter_mut().enumerate() {
                if *m <= 0.0 {
                    continue;
                }
                let lx = rx as usize + i;
                let u = (f64::from(grid.origin.0) + lx as f64 + 0.5) / full_w;
                let gx = (u * gw - 0.5 - cx_f).clamp(0.0, max_x);
                let x0 = gx.floor() as usize;
                let x1 = (x0 + 1).min(cwu - 1);
                let tx = (gx - x0 as f64) as f32;

                let k00 = y0 * cwu + x0;
                let k10 = y0 * cwu + x1;
                let k01 = y1 * cwu + x0;
                let k11 = y1 * cwu + x1;

                let samp = |buf: &[f32]| -> f32 {
                    let top = buf[k00] + (buf[k10] - buf[k00]) * tx;
                    let bot = buf[k01] + (buf[k11] - buf[k01]) * tx;
                    top + (bot - top) * ty
                };

                let feat = guide.feature_from_pixel(&px_row[lx * 3..lx * 3 + 3], chroma_weight);
                let s = match &run.coeffs {
                    Coeffs::Luma { a, b } => samp(a) * feat[0] + samp(b),
                    Coeffs::Color { a0, a1, a2, b } => {
                        samp(a0) * feat[0] + samp(a1) * feat[1] + samp(a2) * feat[2] + samp(b)
                    }
                };
                *m *= s.clamp(0.0, 1.0);
            }
        });
}

/// Resampled stroke on the guide map, with median core features along its path.
struct GuideStroke {
    samples: Vec<[f64; 2]>,
    cores: Vec<[f32; 3]>,
    radius: f64,
    inner: f64,
    bounds: [f64; 4],
}

impl GuideStroke {
    fn new(stroke: &Stroke, guide: &EdgeGuide, chroma_weight: f32) -> Self {
        let (gw, gh) = (f64::from(guide.width), f64::from(guide.height));
        let long = gw.max(gh);
        let radius = stroke.radius * long;
        let inner = (radius * (1.0 - stroke.softness)).min(radius - 1.0);
        let pts: Vec<[f64; 2]> = stroke.points.iter().map(|p| [p[0] * gw, p[1] * gh]).collect();

        // Resample polyline at moderate spacing along the path.
        let step = (radius * 0.4).clamp(6.0, 24.0);
        let mut samples = Vec::new();
        if let Some(&first) = pts.first() {
            samples.push(first);
            for w in pts.windows(2) {
                let (a, b) = (w[0], w[1]);
                let len = (b[0] - a[0]).hypot(b[1] - a[1]);
                let n = (len / step).ceil().max(1.0) as usize;
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    samples.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                }
            }
        }

        // Median feature in a small core disk around each sample point, then
        // reject obstacle crossings (e.g. dragging a sky brush across a tree
        // trunk, lamppost, or corner foliage) while preserving smooth gradients.
        let r_core = (radius * 0.15).clamp(1.5, 6.0);
        let raw_cores: Vec<[f32; 3]> = samples
            .iter()
            .map(|&p| sample_core_median(guide, p, r_core, chroma_weight))
            .collect();
        let cores = filter_stroke_cores(&raw_cores);

        let bounds = pts.iter().fold(
            [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
            |b, p| [b[0].min(p[0] - radius), b[1].min(p[1] - radius), b[2].max(p[0] + radius), b[3].max(p[1] + radius)],
        );

        Self { samples, cores, radius, inner, bounds }
    }

    /// Nearest-point distance, geometric coverage, and interpolated core feature.
    #[inline]
    fn nearest(&self, x: f64, y: f64) -> (f64, f32, [f32; 3]) {
        if self.samples.len() == 1 {
            let p = self.samples[0];
            let dist = (x - p[0]).hypot(y - p[1]);
            let cov = if dist < self.radius {
                (1.0 - smoothstep(self.inner, self.radius, dist)) as f32
            } else {
                0.0
            };
            return (dist, cov, self.cores[0]);
        }
        let mut best_d2 = f64::INFINITY;
        let mut best_idx = 0usize;
        let mut best_t = 0.0f64;
        for i in 0..self.samples.len() - 1 {
            let a = self.samples[i];
            let b = self.samples[i + 1];
            // Fast axis-aligned bounding-box cull for long strokes.
            let ex = (a[0].min(b[0]) - x).max(x - a[0].max(b[0])).max(0.0);
            let ey = (a[1].min(b[1]) - y).max(y - a[1].max(b[1])).max(0.0);
            if ex * ex + ey * ey >= best_d2 {
                continue;
            }
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let len2 = dx * dx + dy * dy;
            let (px, py) = (x - a[0], y - a[1]);
            let t = if len2 > 1e-9 { ((px * dx + py * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
            let (qx, qy) = (px - dx * t, py - dy * t);
            let d2 = qx * qx + qy * qy;
            if d2 < best_d2 {
                best_d2 = d2;
                best_idx = i;
                best_t = t;
            }
        }
        let dist = best_d2.sqrt();
        let cov = if dist < self.radius {
            (1.0 - smoothstep(self.inner, self.radius, dist)) as f32
        } else {
            0.0
        };
        let c0 = self.cores[best_idx];
        let c1 = self.cores[best_idx + 1];
        let tf = best_t as f32;
        let core = [
            c0[0] + (c1[0] - c0[0]) * tf,
            c0[1] + (c1[1] - c0[1]) * tf,
            c0[2] + (c1[2] - c0[2]) * tf,
        ];
        (dist, cov, core)
    }
}

fn feat_dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d0 = a[0] - b[0];
    let d1 = a[1] - b[1];
    let d2 = a[2] - b[2];
    (d0 * d0 + d1 * d1 + d2 * d2).sqrt()
}

/// Filters centerline core samples so crossing a foreground obstacle (tree
/// trunk, lamppost, gable tip, corner foliage) does not hijack the stroke's
/// tone reference, while smooth scene gradients (like a sunset sky) are tracked
/// continuously along the stroke.
fn filter_stroke_cores(raw: &[[f32; 3]]) -> Vec<[f32; 3]> {
    let k = raw.len();
    if k <= 1 {
        return raw.to_vec();
    }

    // 1. Dominant cluster medoid (truncated L1 distance at 1.0 stop).
    // Subsample reference set if the stroke has many points so this stays O(1) ms.
    let stride = (k / 256).max(1);
    let mut best_idx = 0usize;
    let mut best_score = f32::INFINITY;
    for i in (0..k).step_by(stride) {
        let ci = raw[i];
        let score: f32 = raw.iter().step_by(stride).map(|&cj| feat_dist(ci, cj).min(1.0)).sum();
        if score < best_score {
            best_score = score;
            best_idx = i;
        }
    }
    let anchor = raw[best_idx];

    // 2. Seed valid samples close to the dominant tone, then grow continuously
    // along the stroke across smooth gradients (small step-to-step change),
    // stopping at sharp edge jumps onto obstacles.
    let mut valid = vec![false; k];
    for (i, &c) in raw.iter().enumerate() {
        if feat_dist(c, anchor) <= 0.65 {
            valid[i] = true;
        }
    }
    valid[best_idx] = true;

    const MAX_STEP: f32 = 0.25;
    const MAX_DRIFT: f32 = 1.8;
    for i in 1..k {
        if !valid[i] && valid[i - 1] && feat_dist(raw[i], raw[i - 1]) <= MAX_STEP && feat_dist(raw[i], anchor) <= MAX_DRIFT {
            valid[i] = true;
        }
    }
    for i in (0..k - 1).rev() {
        if !valid[i] && valid[i + 1] && feat_dist(raw[i], raw[i + 1]) <= MAX_STEP && feat_dist(raw[i], anchor) <= MAX_DRIFT {
            valid[i] = true;
        }
    }

    // 3. Interpolate obstacle samples from nearest valid neighbours.
    let mut out = raw.to_vec();
    for i in 0..k {
        if valid[i] {
            continue;
        }
        let left = (0..i).rev().find(|&j| valid[j]);
        let right = (i + 1..k).find(|&j| valid[j]);
        out[i] = match (left, right) {
            (Some(l), Some(r)) => {
                let t = (i - l) as f32 / (r - l) as f32;
                [
                    raw[l][0] + (raw[r][0] - raw[l][0]) * t,
                    raw[l][1] + (raw[r][1] - raw[l][1]) * t,
                    raw[l][2] + (raw[r][2] - raw[l][2]) * t,
                ]
            }
            (Some(l), None) => raw[l],
            (None, Some(r)) => raw[r],
            (None, None) => anchor,
        };
    }

    // 4. Light 1D smoothing along the stroke to remove core jitter.
    let mut tmp = out.clone();
    for _ in 0..2 {
        for i in 0..k {
            let l = out[i.saturating_sub(1)];
            let c = out[i];
            let r = out[(i + 1).min(k - 1)];
            tmp[i] = [
                0.25 * l[0] + 0.5 * c[0] + 0.25 * r[0],
                0.25 * l[1] + 0.5 * c[1] + 0.25 * r[1],
                0.25 * l[2] + 0.5 * c[2] + 0.25 * r[2],
            ];
        }
        std::mem::swap(&mut out, &mut tmp);
    }
    out
}

fn sample_core_median(guide: &EdgeGuide, p: [f64; 2], r_core: f64, chroma_weight: f32) -> [f32; 3] {
    let (gw, gh) = (guide.width as i64, guide.height as i64);
    let cx = p[0].clamp(0.5, gw as f64 - 0.5);
    let cy = p[1].clamp(0.5, gh as f64 - 0.5);
    let ri = r_core.ceil() as i64;
    let r2 = r_core * r_core;
    let x0 = ((cx - 0.5).floor() as i64 - ri).clamp(0, gw - 1);
    let x1 = ((cx - 0.5).ceil() as i64 + ri).clamp(0, gw - 1);
    let y0 = ((cy - 0.5).floor() as i64 - ri).clamp(0, gh - 1);
    let y1 = ((cy - 0.5).ceil() as i64 + ri).clamp(0, gh - 1);

    let mut v0 = Vec::with_capacity(64);
    let mut v1 = Vec::with_capacity(64);
    let mut v2 = Vec::with_capacity(64);
    for y in y0..=y1 {
        let dy = y as f64 + 0.5 - cy;
        for x in x0..=x1 {
            let dx = x as f64 + 0.5 - cx;
            if dx * dx + dy * dy <= r2 {
                let f = guide.feature_at_guide((y * gw + x) as usize, chroma_weight);
                v0.push(f[0]);
                if chroma_weight != 0.0 {
                    v1.push(f[1]);
                    v2.push(f[2]);
                }
            }
        }
    }
    if v0.is_empty() {
        let x = (cx - 0.5).round().clamp(0.0, (gw - 1) as f64) as usize;
        let y = (cy - 0.5).round().clamp(0.0, (gh - 1) as f64) as usize;
        return guide.feature_at_guide(y * gw as usize + x, chroma_weight);
    }
    let med = |v: &mut Vec<f32>| {
        let m = v.len() / 2;
        *v.select_nth_unstable_by(m, |a, b| a.total_cmp(b)).1
    };
    let f0 = med(&mut v0);
    if chroma_weight == 0.0 {
        [f0, 0.0, 0.0]
    } else {
        [f0, med(&mut v1), med(&mut v2)]
    }
}

fn build_paint_run(
    paint_strokes: Vec<Stroke>,
    erase_after: Vec<Stroke>,
    guide: &EdgeGuide,
    radius: usize,
    params: EdgeParams,
) -> Option<PaintRun> {
    let gstrokes: Vec<GuideStroke> = paint_strokes
        .iter()
        .map(|s| GuideStroke::new(s, guide, params.chroma_weight))
        .collect();
    let bounds = gstrokes.iter().map(|s| s.bounds).reduce(|a, b| {
        [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
    })?;

    // Pad bounding box by 2*radius + 2 so the two box-filter passes have clean
    // tone-matte context right past the brush boundary (keeping firm brushes crisp).
    let pad = (2 * radius + 2) as f64;
    let gx0 = (bounds[0] - pad).floor().clamp(0.0, f64::from(guide.width)) as u32;
    let gy0 = (bounds[1] - pad).floor().clamp(0.0, f64::from(guide.height)) as u32;
    let gx1 = (bounds[2] + pad).ceil().clamp(0.0, f64::from(guide.width)) as u32;
    let gy1 = (bounds[3] + pad).ceil().clamp(0.0, f64::from(guide.height)) as u32;
    if gx0 >= gx1 || gy0 >= gy1 {
        return None;
    }
    let (rw, rh) = ((gx1 - gx0) as usize, (gy1 - gy0) as usize);
    let n = rw * rh;

    // Stage 1: build the tone-similarity matte `t_matte` and extract guide
    // feature planes over the tight padded rect.
    let use_color = params.chroma_weight != 0.0;
    let mut i0 = vec![0.0f32; n];
    let mut i1 = if use_color { vec![0.0f32; n] } else { Vec::new() };
    let mut i2 = if use_color { vec![0.0f32; n] } else { Vec::new() };
    let mut t_matte = vec![0.0f32; n];

    let gw_full = guide.width as usize;
    let tone_lo = params.tone_lo;
    let tone_hi = params.tone_hi.max(tone_lo + 1e-4);

    // Parallel row computation of `i0, (i1, i2)` and `t_matte`.
    let row_data: Vec<(Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>)> = (0..rh)
        .into_par_iter()
        .map(|ly| {
            let gy = gy0 as usize + ly;
            let y = gy as f64 + 0.5;
            let mut r0 = vec![0.0f32; rw];
            let mut r1 = if use_color { vec![0.0f32; rw] } else { Vec::new() };
            let mut r2 = if use_color { vec![0.0f32; rw] } else { Vec::new() };
            let mut rt = vec![0.0f32; rw];

            for lx in 0..rw {
                let gx = gx0 as usize + lx;
                let x = gx as f64 + 0.5;
                let feat = guide.feature_at_guide(gy * gw_full + gx, params.chroma_weight);
                r0[lx] = feat[0];
                if use_color {
                    r1[lx] = feat[1];
                    r2[lx] = feat[2];
                }

                // Combine strokes: inside any brush, use max(m_s * T_s) / max(m_s);
                // in the padded halo outside all brushes, use T_s of the stroke
                // whose boundary is nearest.
                let mut max_m = 0.0f32;
                let mut max_mt = 0.0f32;
                let mut best_margin = f64::INFINITY;
                let mut halo_t = 0.0f32;

                for s in &gstrokes {
                    let margin_box = (s.bounds[0] - x)
                        .max(x - s.bounds[2])
                        .max(s.bounds[1] - y)
                        .max(y - s.bounds[3]);
                    if margin_box > best_margin && max_m > 0.0 {
                        continue;
                    }
                    let (dist, cov, core) = s.nearest(x, y);
                    let d0 = feat[0] - core[0];
                    let d1 = feat[1] - core[1];
                    let d2 = feat[2] - core[2];
                    let d = (d0 * d0 + d1 * d1 + d2 * d2).sqrt();
                    let ts = 1.0 - smoothstep_f32(tone_lo, tone_hi, d);
                    if cov > 0.0 {
                        max_m = max_m.max(cov);
                        max_mt = max_mt.max(cov * ts);
                    }
                    let margin = dist - s.radius;
                    if margin < best_margin {
                        best_margin = margin;
                        halo_t = ts;
                    }
                }
                rt[lx] = if max_m > 0.0 { max_mt / max_m } else { halo_t };
            }
            (r0, r1, r2, rt)
        })
        .collect();

    for (ly, (r0, r1, r2, rt)) in row_data.into_iter().enumerate() {
        let off = ly * rw;
        i0[off..off + rw].copy_from_slice(&r0);
        if use_color {
            i1[off..off + rw].copy_from_slice(&r1);
            i2[off..off + rw].copy_from_slice(&r2);
        }
        t_matte[off..off + rw].copy_from_slice(&rt);
    }

    // Stage 2: guided filter on `(I, t_matte)` over `(rw, rh)` with `radius` and `eps`.
    let coeffs = if use_color {
        guided_filter_color(&i0, &i1, &i2, &t_matte, rw, rh, radius, params.eps)
    } else {
        guided_filter_luma(&i0, &t_matte, rw, rh, radius, params.eps)
    };

    Some(PaintRun {
        paint_strokes,
        erase_after,
        coeff_rect: (gx0, gy0, gx1 - gx0, gy1 - gy0),
        coeffs,
    })
}

fn guided_filter_luma(i0: &[f32], p: &[f32], w: usize, h: usize, r: usize, eps: f64) -> Coeffs {
    let ii: Vec<f32> = i0.par_iter().map(|&v| v * v).collect();
    let ip: Vec<f32> = i0.par_iter().zip(p).map(|(&a, &b)| a * b).collect();
    let ((m_i, m_p), (m_ii, m_ip)) = rayon::join(
        || rayon::join(|| box_mean(i0, w, h, r), || box_mean(p, w, h, r)),
        || rayon::join(|| box_mean(&ii, w, h, r), || box_mean(&ip, w, h, r)),
    );
    let mut a = vec![0.0f32; w * h];
    let mut b = vec![0.0f32; w * h];
    a.par_iter_mut()
        .zip(b.par_iter_mut())
        .enumerate()
        .for_each(|(k, (ao, bo))| {
            let mi = f64::from(m_i[k]);
            let mp = f64::from(m_p[k]);
            let var = (f64::from(m_ii[k]) - mi * mi).max(0.0);
            let cov = f64::from(m_ip[k]) - mi * mp;
            let av = cov / (var + eps);
            *ao = av as f32;
            *bo = (mp - av * mi) as f32;
        });
    let (mean_a, mean_b) = rayon::join(|| box_mean(&a, w, h, r), || box_mean(&b, w, h, r));
    Coeffs::Luma { a: mean_a, b: mean_b }
}

#[allow(clippy::too_many_arguments)]
fn guided_filter_color(
    i0: &[f32],
    i1: &[f32],
    i2: &[f32],
    p: &[f32],
    w: usize,
    h: usize,
    r: usize,
    eps: f64,
) -> Coeffs {
    let mul = |a: &[f32], b: &[f32]| -> Vec<f32> {
        a.par_iter().zip(b).map(|(&x, &y)| x * y).collect()
    };

    let ((m0, m1), (m2, mp)) = rayon::join(
        || rayon::join(|| box_mean(i0, w, h, r), || box_mean(i1, w, h, r)),
        || rayon::join(|| box_mean(i2, w, h, r), || box_mean(p, w, h, r)),
    );

    let (((m00, m01), (m02, m11)), ((m12, m22), (m0p, (m1p, m2p)))) = rayon::join(
        || {
            rayon::join(
                || rayon::join(|| box_mean(&mul(i0, i0), w, h, r), || box_mean(&mul(i0, i1), w, h, r)),
                || rayon::join(|| box_mean(&mul(i0, i2), w, h, r), || box_mean(&mul(i1, i1), w, h, r)),
            )
        },
        || {
            rayon::join(
                || rayon::join(|| box_mean(&mul(i1, i2), w, h, r), || box_mean(&mul(i2, i2), w, h, r)),
                || {
                    rayon::join(
                        || box_mean(&mul(i0, p), w, h, r),
                        || rayon::join(|| box_mean(&mul(i1, p), w, h, r), || box_mean(&mul(i2, p), w, h, r)),
                    )
                },
            )
        },
    );

    let n = w * h;
    let mut a0 = vec![0.0f32; n];
    let mut a1 = vec![0.0f32; n];
    let mut a2 = vec![0.0f32; n];
    let mut b = vec![0.0f32; n];

    a0.par_iter_mut()
        .zip(a1.par_iter_mut())
        .zip(a2.par_iter_mut())
        .zip(b.par_iter_mut())
        .enumerate()
        .for_each(|(k, (((o0, o1), o2), ob))| {
            let (u0, u1, u2, up) = (f64::from(m0[k]), f64::from(m1[k]), f64::from(m2[k]), f64::from(mp[k]));
            let s00 = (f64::from(m00[k]) - u0 * u0).max(0.0) + eps;
            let s01 = f64::from(m01[k]) - u0 * u1;
            let s02 = f64::from(m02[k]) - u0 * u2;
            let s11 = (f64::from(m11[k]) - u1 * u1).max(0.0) + eps;
            let s12 = f64::from(m12[k]) - u1 * u2;
            let s22 = (f64::from(m22[k]) - u2 * u2).max(0.0) + eps;

            let c0 = f64::from(m0p[k]) - u0 * up;
            let c1 = f64::from(m1p[k]) - u1 * up;
            let c2 = f64::from(m2p[k]) - u2 * up;

            // Symmetric 3×3 inverse via cofactors (always SPD since eps > 0).
            let k00 = s11 * s22 - s12 * s12;
            let k01 = s02 * s12 - s01 * s22;
            let k02 = s01 * s12 - s02 * s11;
            let k11 = s00 * s22 - s02 * s02;
            let k12 = s01 * s02 - s00 * s12;
            let k22 = s00 * s11 - s01 * s01;
            let det = s00 * k00 + s01 * k01 + s02 * k02;
            let inv = if det > 1e-24 { 1.0 / det } else { 0.0 };

            let v0 = (k00 * c0 + k01 * c1 + k02 * c2) * inv;
            let v1 = (k01 * c0 + k11 * c1 + k12 * c2) * inv;
            let v2 = (k02 * c0 + k12 * c1 + k22 * c2) * inv;
            *o0 = v0 as f32;
            *o1 = v1 as f32;
            *o2 = v2 as f32;
            *ob = (up - (v0 * u0 + v1 * u1 + v2 * u2)) as f32;
        });

    let ((ma0, ma1), (ma2, mb)) = rayon::join(
        || rayon::join(|| box_mean(&a0, w, h, r), || box_mean(&a1, w, h, r)),
        || rayon::join(|| box_mean(&a2, w, h, r), || box_mean(&b, w, h, r)),
    );
    Coeffs::Color { a0: ma0, a1: ma1, a2: ma2, b: mb }
}

/// Separable `(2r+1) × (2r+1)` box mean with clamped/replicated borders, using
/// f64 running sums for zero drift and deterministic thread-independent output.
fn box_mean(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let divisor = (2 * r + 1) as f64;
    let mut horiz = vec![0.0f32; w * h];
    horiz
        .par_chunks_mut(w)
        .zip(src.par_chunks(w))
        .for_each(|(out, row)| {
            let mut sum = f64::from(row[0]) * (r + 1) as f64;
            sum += row[1..=r.min(w - 1)].iter().map(|&v| f64::from(v)).sum::<f64>();
            sum += f64::from(row[w - 1]) * r.saturating_sub(w - 1) as f64;
            for x in 0..w {
                out[x] = (sum / divisor) as f32;
                sum += f64::from(row[(x + r + 1).min(w - 1)]) - f64::from(row[x.saturating_sub(r)]);
            }
        });

    const STRIP: usize = 64;
    let strips: Vec<Vec<f32>> = (0..w.div_ceil(STRIP))
        .into_par_iter()
        .map(|strip| {
            let x0 = strip * STRIP;
            let sw = STRIP.min(w - x0);
            let mut sums = vec![0.0f64; sw];
            for (i, sum) in sums.iter_mut().enumerate() {
                let x = x0 + i;
                *sum = f64::from(horiz[x]) * (r + 1) as f64
                    + f64::from(horiz[(h - 1) * w + x]) * r.saturating_sub(h - 1) as f64;
            }
            for y in 1..=r.min(h - 1) {
                for (i, sum) in sums.iter_mut().enumerate() {
                    *sum += f64::from(horiz[y * w + x0 + i]);
                }
            }
            let mut out = vec![0.0f32; sw * h];
            for y in 0..h {
                let incoming = (y + r + 1).min(h - 1) * w + x0;
                let outgoing = y.saturating_sub(r) * w + x0;
                for (i, sum) in sums.iter_mut().enumerate() {
                    out[y * sw + i] = (*sum / divisor) as f32;
                    *sum += f64::from(horiz[incoming + i]) - f64::from(horiz[outgoing + i]);
                }
            }
            out
        })
        .collect();

    let mut out = vec![0.0f32; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (strip, values) in strips.iter().enumerate() {
            let x0 = strip * STRIP;
            let sw = STRIP.min(w - x0);
            row[x0..x0 + sw].copy_from_slice(&values[y * sw..(y + 1) * sw]);
        }
    });
    out
}

#[inline]
fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn smoothstep_f32(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::precision::from_f64;

    fn split_image(w: u32, h: u32, top_rgb: [f64; 3], bot_rgb: [f64; 3]) -> ImageBuf {
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            let rgb = if y < h / 2 { top_rgb } else { bot_rgb };
            for _ in 0..w {
                data.extend(rgb.map(from_f64));
            }
        }
        ImageBuf::from_data(w, h, data)
    }

    #[test]
    fn from_image_and_from_bands_are_bit_identical() {
        let (w, h) = (317u32, 211u32);
        let data: Vec<_> = (0..w * h * 3)
            .map(|i| from_f64(0.02 + ((i * 53 % 251) as f64) / 255.0))
            .collect();
        let img = ImageBuf::from_data(w, h, data);
        let whole = EdgeGuide::from_image(&img, "sRGB", false);
        let streamed = EdgeGuide::from_bands(w, h, "sRGB", false, |y0, rows| -> Result<_, ()> {
            let start = (y0 * w * 3) as usize;
            let end = ((y0 + rows) * w * 3) as usize;
            Ok(ImageBuf::from_data(w, rows, img.data[start..end].to_vec()))
        })
        .unwrap();
        assert_eq!(whole.width, streamed.width);
        assert_eq!(whole.height, streamed.height);
        assert_eq!(whole.floors, streamed.floors);
        assert_eq!(whole.r, streamed.r);
        assert_eq!(whole.g, streamed.g);
        assert_eq!(whole.b, streamed.b);
        assert_eq!(whole.y, streamed.y);
    }

    #[test]
    fn stops_at_strong_luminance_and_colour_edges() {
        // Sky (top half) vs dark roof (bottom half), stroke centered in sky overlapping roof.
        let img = split_image(200, 120, [0.15, 0.35, 0.80], [0.03, 0.03, 0.03]);
        let guide = EdgeGuide::from_image(&img, "sRGB", false);
        let strokes = vec![Stroke {
            points: vec![[0.1, 0.35], [0.9, 0.35]],
            radius: 0.25,
            softness: 0.7,
            erase: false,
        }];
        let prepared = PreparedEdgeBrush::build(&strokes, &guide, EdgeParams::default()).unwrap();
        let cov = prepared.coverage(&Grid::whole(200, 120), &img, &guide).unwrap();
        let at = |x: u32, y: u32| {
            let (rx, ry, rw, rh) = cov.rect;
            if x < rx || y < ry || x >= rx + rw || y >= ry + rh { 0.0 } else { cov.values[((y - ry) * rw + (x - rx)) as usize] }
        };
        assert!(at(100, 42) > 0.95, "sky core: {}", at(100, 42));
        assert!(at(100, 58) > 0.5, "sky right above roof: {}", at(100, 58));
        assert!(at(100, 62) < 0.02, "roof right below sky: {}", at(100, 62));
        assert!(at(100, 75) < 0.01, "deeper on roof: {}", at(100, 75));
    }

    #[test]
    fn firm_brush_in_flat_sky_matches_exact_geometry() {
        let img = split_image(200, 120, [0.3, 0.4, 0.6], [0.3, 0.4, 0.6]);
        let guide = EdgeGuide::from_image(&img, "sRGB", false);
        let strokes = vec![Stroke {
            points: vec![[0.5, 0.5]],
            radius: 0.12,
            softness: 0.0,
            erase: false,
        }];
        let grid = Grid::whole(200, 120);
        let plain = light_mask::paint_coverage(&strokes, &grid).unwrap();
        let edge = PreparedEdgeBrush::build(&strokes, &guide, EdgeParams::default())
            .unwrap()
            .coverage(&grid, &img, &guide)
            .unwrap();
        assert_eq!(plain.rect, edge.rect);
        let worst = plain.values.iter().zip(&edge.values).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(worst < 1e-5, "firm brush blurred in flat sky: max diff {worst}");
    }

    #[test]
    fn erase_stroke_does_not_shift_remaining_edge_mask() {
        let img = split_image(200, 120, [0.2, 0.4, 0.8], [0.02, 0.02, 0.02]);
        let guide = EdgeGuide::from_image(&img, "sRGB", false);
        let paint = Stroke { points: vec![[0.1, 0.35], [0.9, 0.35]], radius: 0.2, softness: 0.7, erase: false };
        let erase = Stroke { points: vec![[0.25, 0.35]], radius: 0.08, softness: 0.2, erase: true };
        let grid = Grid::whole(200, 120);
        let before = PreparedEdgeBrush::build(&[paint.clone()], &guide, EdgeParams::default())
            .unwrap()
            .coverage(&grid, &img, &guide)
            .unwrap();
        let after = PreparedEdgeBrush::build(&[paint, erase], &guide, EdgeParams::default())
            .unwrap()
            .coverage(&grid, &img, &guide)
            .unwrap();
        let at = |c: &Coverage, x: u32, y: u32| {
            let (rx, ry, rw, rh) = c.rect;
            if x < rx || y < ry || x >= rx + rw || y >= ry + rh { 0.0 } else { c.values[((y - ry) * rw + (x - rx)) as usize] }
        };
        assert_eq!(at(&after, 50, 42), 0.0, "erased centre");
        assert_eq!(at(&after, 150, 42), at(&before, 150, 42), "untouched side bit-identical");
        assert_eq!(at(&after, 150, 59), at(&before, 150, 59), "edge pixel bit-identical");
    }

    #[test]
    fn tile_matches_whole_bit_for_bit() {
        let img = split_image(240, 160, [0.2, 0.4, 0.8], [0.02, 0.02, 0.02]);
        let guide = EdgeGuide::from_image(&img, "sRGB", false);
        let strokes = vec![Stroke { points: vec![[0.1, 0.38], [0.9, 0.42]], radius: 0.2, softness: 0.8, erase: false }];
        let prepared = PreparedEdgeBrush::build(&strokes, &guide, EdgeParams::default()).unwrap();
        let whole = prepared.coverage(&Grid::whole(240, 160), &img, &guide).unwrap();
        let (ox, oy, tw, th) = (67u32, 33u32, 110u32, 95u32);
        let mut tile_img = ImageBuf::new(tw, th);
        for y in 0..th {
            for x in 0..tw {
                tile_img.set(x, y, img.get(ox + x, oy + y));
            }
        }
        let tile = prepared
            .coverage(&Grid { full: (240, 160), origin: (ox, oy), size: (tw, th) }, &tile_img, &guide)
            .unwrap();
        let at = |c: &Coverage, x: u32, y: u32| {
            let (rx, ry, rw, rh) = c.rect;
            if x < rx || y < ry || x >= rx + rw || y >= ry + rh { 0.0 } else { c.values[((y - ry) * rw + (x - rx)) as usize] }
        };
        for y in 0..th {
            for x in 0..tw {
                assert_eq!(at(&tile, x, y), at(&whole, ox + x, oy + y), "tile mismatch at {x},{y}");
            }
        }
    }
}
