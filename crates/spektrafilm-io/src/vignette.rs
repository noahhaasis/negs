//! Post-crop finishing vignette, applied to the cropped photograph before any
//! border.
//!
//! Because it is centred on and shaped to the cropped frame (in normalized
//! coordinates), it commutes with horizontal flips and quarter-turn rotations
//! and produces identical results whether applied on the live display canvas,
//! in thumbnails, or during full-resolution export.
//!
//! All darkening and lightening runs in linear light so hues stay true across
//! every output colour space: negative amounts attenuate linear light with
//! `(1 - t)^2.4` (perceptually smooth down to black at -100) and positive
//! amounts blend toward white with `t^2.4`.

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f32, to_f32};

use crate::encoding::Encoding;

const LUT_SIZE: usize = 4096;
const GAIN_LUT_SIZE: usize = 1024;

fn default_50() -> f32 {
    50.0
}

/// Finishing post-crop vignette settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VignetteParams {
    /// Strength from -100 (darken edges) to +100 (lighten edges); 0 is off.
    #[serde(default)]
    pub amount: f32,
    /// How far inward the vignette reaches, 0 (tight) to 100 (corners only).
    #[serde(default = "default_50")]
    pub midpoint: f32,
    /// Shape from -100 (rectangular) through 0 (ellipse) to +100 (circular).
    #[serde(default)]
    pub roundness: f32,
    /// Softness of the falloff transition, 0 (hard) to 100 (very gradual).
    #[serde(default = "default_50")]
    pub feather: f32,
}

impl Default for VignetteParams {
    fn default() -> Self {
        Self {
            amount: 0.0,
            midpoint: 50.0,
            roundness: 0.0,
            feather: 50.0,
        }
    }
}

impl VignetteParams {
    /// True when the vignette leaves the photograph unchanged.
    pub fn is_identity(&self) -> bool {
        self.amount.abs() < 1e-6
    }

    /// Validates parameter ranges and finiteness (for presets and requests).
    pub fn validate(&self) -> Result<(), String> {
        let check = |name: &str, v: f32, low: f32, high: f32| {
            if !v.is_finite() || v < low || v > high {
                Err(format!("vignette.{name} must be between {low} and {high}"))
            } else {
                Ok(())
            }
        };
        check("amount", self.amount, -100.0, 100.0)?;
        check("midpoint", self.midpoint, 0.0, 100.0)?;
        check("roundness", self.roundness, -100.0, 100.0)?;
        check("feather", self.feather, 0.0, 100.0)?;
        Ok(())
    }

    /// Returns a copy clamped to valid parameter ranges (replacing non-finite
    /// values with their defaults) so hand-edited or future sidecars never
    /// prevent a photograph from opening.
    pub fn clamped(self) -> Self {
        let fix = |v: f32, default: f32, low: f32, high: f32| {
            if v.is_finite() { v.clamp(low, high) } else { default }
        };
        Self {
            amount: fix(self.amount, 0.0, -100.0, 100.0),
            midpoint: fix(self.midpoint, 50.0, 0.0, 100.0),
            roundness: fix(self.roundness, 0.0, -100.0, 100.0),
            feather: fix(self.feather, 50.0, 0.0, 100.0),
        }
    }

    /// Bitwise representation for cache keys.
    pub fn to_bits(&self) -> [u32; 4] {
        [
            self.amount.to_bits(),
            self.midpoint.to_bits(),
            self.roundness.to_bits(),
            self.feather.to_bits(),
        ]
    }
}

/// Precomputed vignette geometry for a specific cropped frame size.
#[derive(Clone, Debug)]
pub struct PreparedVignette {
    /// Signed normalized strength in [-1, 1]; non-zero.
    pub amount: f32,
    pub r_inner: f32,
    pub inv_span: f32,
    /// Positive roundness axis scales (`sx`, `sy`) and corner normalizer.
    pub sx: f32,
    pub sy: f32,
    pub inv_norm: f32,
    /// Superellipse exponent `p > 2` when roundness < 0, else 0.0.
    pub super_p: f32,
    pub super_inv_p: f32,
    pub inv_w: f32,
    pub inv_h: f32,
    /// Precomputed `(1 - |amount|*mask)^2.4` (for `amount < 0`) or
    /// `(|amount|*mask)^2.4` (for `amount > 0`), indexed by `mask ∈ [0, 1]`.
    curve_lut: [f32; GAIN_LUT_SIZE],
}

impl PreparedVignette {
    /// Returns `None` when the vignette is off or the frame is empty.
    pub fn new(params: &VignetteParams, width: u32, height: u32) -> Option<Self> {
        let params = params.clamped();
        if params.is_identity() || width == 0 || height == 0 {
            return None;
        }
        let amount = params.amount / 100.0;
        let m = params.midpoint / 100.0;
        let r = params.roundness / 100.0;
        let f = params.feather / 100.0;

        let r_mid = 0.25 + 0.71 * m;
        let r_inner = r_mid * (1.0 - f);
        // At least ~1 pixel of transition on small thumbnails so Feather = 0
        // avoids jagged edges, while staying crisp (1e-3) at full resolution.
        let min_span = (2.0 / width.max(height) as f32).max(1e-3);
        let r_outer = (r_mid + 0.75 * f).max(r_inner + min_span);
        let inv_span = 1.0 / (r_outer - r_inner);

        let (sx, sy, inv_norm, super_p, super_inv_p) = if r >= 0.0 {
            let long_side = width.max(height) as f32;
            let sx = 1.0 + (width as f32 / long_side - 1.0) * r;
            let sy = 1.0 + (height as f32 / long_side - 1.0) * r;
            let inv_norm = 1.0 / (sx * sx + sy * sy).sqrt();
            (sx, sy, inv_norm, 0.0, 0.0)
        } else {
            let t = -r;
            let p = 2.0 + 14.0 * t * t;
            let inv_p = 1.0 / p;
            let inv_norm = 2.0_f32.powf(-inv_p);
            (1.0, 1.0, inv_norm, p, inv_p)
        };

        let abs_a = amount.abs();
        let curve_lut = std::array::from_fn(|i| {
            let mask = i as f32 / (GAIN_LUT_SIZE - 1) as f32;
            let t = (abs_a * mask).clamp(0.0, 1.0);
            if amount < 0.0 {
                (1.0 - t).powf(2.4)
            } else {
                t.powf(2.4)
            }
        });

        Some(Self {
            amount,
            r_inner,
            inv_span,
            sx,
            sy,
            inv_norm,
            super_p,
            super_inv_p,
            inv_w: 1.0 / width as f32,
            inv_h: 1.0 / height as f32,
            curve_lut,
        })
    }

    #[inline]
    fn mask_from_dist(&self, d: f32) -> f32 {
        let t = ((d - self.r_inner) * self.inv_span).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// Precomputes 1D per-column and per-row radial terms (`(nx*sx)^2` or
    /// `|nx|^p`), reducing `2*W*H` `powf` calls to `W + H`.
    fn axis_tables(&self, width: usize, height: usize) -> (Vec<f32>, Vec<f32>) {
        let xs = (0..width)
            .map(|x| {
                let nx = (x as f32 + 0.5) * self.inv_w * 2.0 - 1.0;
                if self.super_p > 0.0 {
                    nx.abs().powf(self.super_p)
                } else {
                    let dx = nx * self.sx;
                    dx * dx
                }
            })
            .collect();
        let ys = (0..height)
            .map(|y| {
                let ny = (y as f32 + 0.5) * self.inv_h * 2.0 - 1.0;
                if self.super_p > 0.0 {
                    ny.abs().powf(self.super_p)
                } else {
                    let dy = ny * self.sy;
                    dy * dy
                }
            })
            .collect();
        (xs, ys)
    }

    #[inline]
    fn mask_from_axis(&self, x_term: f32, y_term: f32) -> f32 {
        let sum = x_term + y_term;
        let d = if sum <= 0.0 {
            0.0
        } else if self.super_p > 0.0 {
            sum.powf(self.super_inv_p) * self.inv_norm
        } else {
            sum.sqrt() * self.inv_norm
        };
        self.mask_from_dist(d)
    }

    /// Falloff mask in `[0, 1]` at normalized coordinates `(u, v) ∈ [0, 1]²`.
    /// 0 at the centre, approaching 1 at the corners.
    #[inline]
    pub fn mask_at_uv(&self, u: f32, v: f32) -> f32 {
        let nx = u * 2.0 - 1.0;
        let ny = v * 2.0 - 1.0;
        let d = if self.super_p > 0.0 {
            let ax = nx.abs();
            let ay = ny.abs();
            if ax == 0.0 && ay == 0.0 {
                0.0
            } else {
                (ax.powf(self.super_p) + ay.powf(self.super_p)).powf(self.super_inv_p)
                    * self.inv_norm
            }
        } else {
            let dx = nx * self.sx;
            let dy = ny * self.sy;
            (dx * dx + dy * dy).sqrt() * self.inv_norm
        };
        self.mask_from_dist(d)
    }

    #[inline]
    fn apply_linear_exact(&self, rgb: [f32; 3], mask: f32) -> [f32; 3] {
        if mask <= 0.0 {
            return rgb;
        }
        let t = (self.amount.abs() * mask).clamp(0.0, 1.0);
        if self.amount < 0.0 {
            let k = (1.0 - t).powf(2.4);
            [rgb[0] * k, rgb[1] * k, rgb[2] * k]
        } else {
            let k = t.powf(2.4);
            [
                rgb[0] + (1.0 - rgb[0]) * k,
                rgb[1] + (1.0 - rgb[1]) * k,
                rgb[2] + (1.0 - rgb[2]) * k,
            ]
        }
    }

    #[inline]
    fn apply_linear_with_mask(&self, rgb: [f32; 3], mask: f32) -> [f32; 3] {
        if mask <= 0.0 {
            return rgb;
        }
        let k = lut_lookup(&self.curve_lut, mask);
        if self.amount < 0.0 {
            [rgb[0] * k, rgb[1] * k, rgb[2] * k]
        } else {
            [
                rgb[0] + (1.0 - rgb[0]) * k,
                rgb[1] + (1.0 - rgb[1]) * k,
                rgb[2] + (1.0 - rgb[2]) * k,
            ]
        }
    }

    /// Applies the vignette to linear-light RGB at normalized `(u, v) ∈ [0, 1]²`.
    #[inline]
    pub fn apply_linear_rgb(&self, rgb: [f32; 3], u: f32, v: f32) -> [f32; 3] {
        self.apply_linear_with_mask(rgb, self.mask_at_uv(u, v))
    }

    /// Applies the vignette to linear-light RGB at pixel `(x, y)`.
    #[inline]
    pub fn apply_linear_rgb_at(&self, rgb: [f32; 3], x: u32, y: u32) -> [f32; 3] {
        self.apply_linear_rgb(
            rgb,
            (x as f32 + 0.5) * self.inv_w,
            (y as f32 + 0.5) * self.inv_h,
        )
    }
}

#[inline]
fn lut_lookup(table: &[f32], x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0) * (table.len() - 1) as f32;
    let i = (t as usize).min(table.len() - 2);
    let f = t - i as f32;
    table[i] + (table[i + 1] - table[i]) * f
}

/// Applies a post-crop vignette in place to a float `ImageBuf` in `encoding`
/// using exact transfer functions and exact falloff math.
pub fn apply_image(image: &mut ImageBuf, params: &VignetteParams, encoding: Encoding) {
    let Some(vig) = PreparedVignette::new(params, image.width, image.height) else {
        return;
    };
    let (w, h) = (image.width as usize, image.height as usize);
    let (xs, ys) = vig.axis_tables(w, h);
    let encoded = encoding.encoded;
    image
        .data
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, row)| {
            let y_term = ys[y];
            for (x, &x_term) in xs.iter().enumerate() {
                let mask = vig.mask_from_axis(x_term, y_term);
                if mask <= 0.0 {
                    continue;
                }
                let base = x * 3;
                let rgb = [
                    to_f32(row[base]).clamp(0.0, 1.0),
                    to_f32(row[base + 1]).clamp(0.0, 1.0),
                    to_f32(row[base + 2]).clamp(0.0, 1.0),
                ];
                let out = if encoded {
                    let lin = rgb.map(|c| encoding.decode(from_f32(c)) as f32);
                    let adj = vig.apply_linear_exact(lin, mask);
                    adj.map(|c| to_f32(encoding.encode(c.clamp(0.0, 1.0) as f64)))
                } else {
                    vig.apply_linear_exact(rgb, mask).map(|c| c.clamp(0.0, 1.0))
                };
                row[base] = from_f32(out[0]);
                row[base + 1] = from_f32(out[1]);
                row[base + 2] = from_f32(out[2]);
            }
        });
}

/// Applies a post-crop vignette in place to an uncropped float tile whose top-left
/// sits at `(tile_x0, tile_y0)` in the full working frame, relative to the
/// axis-aligned crop rectangle `(crop_x, crop_y, crop_w, crop_h)`.
///
/// Pixels outside the crop rectangle are left untouched; pixels inside match
/// `apply_image` on the cropped frame bit-for-bit, enabling exact float
/// vignetting before 8-bit or 16-bit quantization in tiled exports.
#[allow(clippy::too_many_arguments)]
pub fn apply_tile_f32(
    image: &mut ImageBuf,
    tile_x0: u32,
    tile_y0: u32,
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
    params: &VignetteParams,
    encoding: Encoding,
) {
    let Some(vig) = PreparedVignette::new(params, crop_w, crop_h) else {
        return;
    };
    let (tw, th) = (image.width, image.height);
    let x_start = tile_x0.max(crop_x);
    let y_start = tile_y0.max(crop_y);
    let x_end = (tile_x0 + tw).min(crop_x + crop_w);
    let y_end = (tile_y0 + th).min(crop_y + crop_h);
    if x_start >= x_end || y_start >= y_end {
        return;
    }
    let lx0 = (x_start - tile_x0) as usize;
    let lx1 = (x_end - tile_x0) as usize;
    let ly0 = (y_start - tile_y0) as usize;
    let ly1 = (y_end - tile_y0) as usize;

    let xs: Vec<f32> = (x_start..x_end)
        .map(|gx| {
            let cx = gx - crop_x;
            let nx = (cx as f32 + 0.5) * vig.inv_w * 2.0 - 1.0;
            if vig.super_p > 0.0 {
                nx.abs().powf(vig.super_p)
            } else {
                let dx = nx * vig.sx;
                dx * dx
            }
        })
        .collect();
    let ys: Vec<f32> = (y_start..y_end)
        .map(|gy| {
            let cy = gy - crop_y;
            let ny = (cy as f32 + 0.5) * vig.inv_h * 2.0 - 1.0;
            if vig.super_p > 0.0 {
                ny.abs().powf(vig.super_p)
            } else {
                let dy = ny * vig.sy;
                dy * dy
            }
        })
        .collect();

    let encoded = encoding.encoded;
    let row_stride = tw as usize * 3;
    image.data[ly0 * row_stride..ly1 * row_stride]
        .par_chunks_exact_mut(row_stride)
        .enumerate()
        .for_each(|(yi, row)| {
            let y_term = ys[yi];
            for (xi, &x_term) in xs.iter().enumerate() {
                let mask = vig.mask_from_axis(x_term, y_term);
                if mask <= 0.0 {
                    continue;
                }
                let base = (lx0 + xi) * 3;
                let rgb = [
                    to_f32(row[base]).clamp(0.0, 1.0),
                    to_f32(row[base + 1]).clamp(0.0, 1.0),
                    to_f32(row[base + 2]).clamp(0.0, 1.0),
                ];
                let out = if encoded {
                    let lin = rgb.map(|c| encoding.decode(from_f32(c)) as f32);
                    let adj = vig.apply_linear_exact(lin, mask);
                    adj.map(|c| to_f32(encoding.encode(c.clamp(0.0, 1.0) as f64)))
                } else {
                    vig.apply_linear_exact(rgb, mask).map(|c| c.clamp(0.0, 1.0))
                };
                row[base] = from_f32(out[0]);
                row[base + 1] = from_f32(out[1]);
                row[base + 2] = from_f32(out[2]);
            }
        });
    debug_assert!(lx1 <= tw as usize);
}

/// Applies a post-crop vignette in place to a packed 8-bit RGB buffer in `encoding`.
pub fn apply_rgb8(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    params: &VignetteParams,
    encoding: Encoding,
) {
    let Some(vig) = PreparedVignette::new(params, width, height) else {
        return;
    };
    let (w, h) = (width as usize, height as usize);
    if rgb.len() < w * h * 3 {
        return;
    }
    let (xs, ys) = vig.axis_tables(w, h);
    let decode_u8: [f32; 256] = std::array::from_fn(|i| {
        let v = i as f32 / 255.0;
        if encoding.encoded {
            encoding.decode(from_f32(v)) as f32
        } else {
            v
        }
    });
    let encoded = encoding.encoded;

    rgb[..w * h * 3]
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, row)| {
            let y_term = ys[y];
            for (x, &x_term) in xs.iter().enumerate() {
                let mask = vig.mask_from_axis(x_term, y_term);
                if mask <= 0.0 {
                    continue;
                }
                let base = x * 3;
                let lin = [
                    decode_u8[row[base] as usize],
                    decode_u8[row[base + 1] as usize],
                    decode_u8[row[base + 2] as usize],
                ];
                let adj = vig.apply_linear_exact(lin, mask);
                for c in 0..3 {
                    let cl = adj[c].clamp(0.0, 1.0);
                    let enc = if encoded {
                        to_f32(encoding.encode(cl as f64))
                    } else {
                        cl
                    };
                    row[base + c] = (enc.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        });
}

/// Applies a post-crop vignette in place to a packed 16-bit RGB buffer in `encoding`.
pub fn apply_rgb16(
    rgb: &mut [u16],
    width: u32,
    height: u32,
    params: &VignetteParams,
    encoding: Encoding,
) {
    let Some(vig) = PreparedVignette::new(params, width, height) else {
        return;
    };
    let (w, h) = (width as usize, height as usize);
    if rgb.len() < w * h * 3 {
        return;
    }
    let (xs, ys) = vig.axis_tables(w, h);
    let encoded = encoding.encoded;
    const INV_65535: f32 = 1.0 / 65535.0;

    rgb[..w * h * 3]
        .par_chunks_exact_mut(w * 3)
        .enumerate()
        .for_each(|(y, row)| {
            let y_term = ys[y];
            for (x, &x_term) in xs.iter().enumerate() {
                let mask = vig.mask_from_axis(x_term, y_term);
                if mask <= 0.0 {
                    continue;
                }
                let base = x * 3;
                let raw = [
                    row[base] as f32 * INV_65535,
                    row[base + 1] as f32 * INV_65535,
                    row[base + 2] as f32 * INV_65535,
                ];
                let out = if encoded {
                    let lin = raw.map(|c| encoding.decode(from_f32(c)) as f32);
                    let adj = vig.apply_linear_exact(lin, mask);
                    adj.map(|c| to_f32(encoding.encode(c.clamp(0.0, 1.0) as f64)))
                } else {
                    vig.apply_linear_exact(raw, mask)
                };
                for c in 0..3 {
                    row[base + c] = (out[c].clamp(0.0, 1.0) * 65535.0).round() as u16;
                }
            }
        });
}

/// Applies a post-crop vignette in place to a packed 8-bit sRGB RGBA buffer (e.g. thumbnails).
pub fn apply_rgba8_srgb(rgba: &mut [u8], width: u32, height: u32, params: &VignetteParams) {
    let Some(vig) = PreparedVignette::new(params, width, height) else {
        return;
    };
    let (w, h) = (width as usize, height as usize);
    if rgba.len() < w * h * 4 {
        return;
    }
    let (xs, ys) = vig.axis_tables(w, h);
    let encoding = Encoding::from(true);
    let decode_u8: [f32; 256] =
        std::array::from_fn(|i| encoding.decode(from_f32(i as f32 / 255.0)) as f32);
    let encode_lut: Vec<f32> = (0..LUT_SIZE)
        .map(|i| {
            let s = i as f64 / (LUT_SIZE - 1) as f64;
            to_f32(encoding.encode(s * s))
        })
        .collect();

    rgba[..w * h * 4]
        .par_chunks_exact_mut(w * 4)
        .enumerate()
        .for_each(|(y, row)| {
            let y_term = ys[y];
            for (x, &x_term) in xs.iter().enumerate() {
                let mask = vig.mask_from_axis(x_term, y_term);
                if mask <= 0.0 {
                    continue;
                }
                let base = x * 4;
                let lin = [
                    decode_u8[row[base] as usize],
                    decode_u8[row[base + 1] as usize],
                    decode_u8[row[base + 2] as usize],
                ];
                let adj = vig.apply_linear_with_mask(lin, mask);
                for c in 0..3 {
                    let enc = lut_lookup(&encode_lut, adj[c].clamp(0.0, 1.0).sqrt());
                    row[base + c] = (enc.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat_image(w: u32, h: u32, rgb: [f32; 3]) -> ImageBuf {
        let mut data = Vec::with_capacity(w as usize * h as usize * 3);
        for _ in 0..w * h {
            data.extend(rgb.map(from_f32));
        }
        ImageBuf::from_data(w, h, data)
    }

    #[test]
    fn neutral_vignette_keeps_the_photograph() {
        let orig = flat_image(30, 20, [0.4, 0.6, 0.8]);
        let mut img = orig.clone();
        apply_image(&mut img, &VignetteParams::default(), Encoding::from(true));
        assert_eq!(img.data, orig.data);
    }

    #[test]
    fn negative_darkens_corners_and_keeps_centre_and_hue() {
        let mut img = flat_image(101, 101, [0.8, 0.4, 0.2]);
        let params = VignetteParams { amount: -60.0, ..Default::default() };
        apply_image(&mut img, &params, Encoding::from(false));
        let centre = img.get(50, 50).map(to_f32);
        let corner = img.get(0, 0).map(to_f32);
        assert!((centre[0] - 0.8).abs() < 1e-6);
        assert!(corner[0] < centre[0] * 0.5, "{corner:?} vs {centre:?}");
        // Linear scaling preserves channel ratios (hue).
        assert!((corner[0] / corner[1] - 2.0).abs() < 1e-4, "{corner:?}");
        assert!((corner[1] / corner[2] - 2.0).abs() < 1e-4, "{corner:?}");
    }

    #[test]
    fn positive_lightens_corners_within_gamut() {
        let mut img = flat_image(101, 101, [0.2, 0.3, 0.5]);
        let params = VignetteParams { amount: 80.0, ..Default::default() };
        apply_image(&mut img, &params, Encoding::from(true));
        let centre = img.get(50, 50).map(to_f32);
        let corner = img.get(0, 0).map(to_f32);
        assert!((centre[0] - 0.2).abs() < 1e-3);
        assert!(corner[0] > 0.7 && corner.iter().all(|&c| (0.0..=1.0).contains(&c)), "{corner:?}");
    }

    #[test]
    fn commutes_with_quarter_turns_and_flips() {
        for roundness in [-100.0, -40.0, 0.0, 50.0, 100.0] {
            let params = VignetteParams {
                amount: -50.0,
                midpoint: 45.0,
                roundness,
                feather: 60.0,
            };
            let base = flat_image(60, 40, [0.5, 0.5, 0.5]);
            for (flip, turns) in [(false, 1), (false, 2), (false, 3), (true, 0), (true, 1)] {
                let mut a = base.clone();
                apply_image(&mut a, &params, Encoding::from(false));
                let a = a.flipped_rotated_cw(flip, turns);

                let mut b = base.clone().flipped_rotated_cw(flip, turns);
                apply_image(&mut b, &params, Encoding::from(false));

                assert_eq!((a.width, a.height), (b.width, b.height));
                for (pa, pb) in a.data.iter().zip(&b.data) {
                    assert!(
                        (to_f32(*pa) - to_f32(*pb)).abs() < 1e-5,
                        "roundness={roundness} flip={flip} turns={turns}: {} vs {}",
                        to_f32(*pa),
                        to_f32(*pb)
                    );
                }
            }
        }
    }

    #[test]
    fn rgb8_rgb16_rgba8_match_float_image() {
        let params = VignetteParams { amount: -45.0, midpoint: 40.0, roundness: -30.0, feather: 55.0 };
        let enc = Encoding::from(true);
        let (w, h) = (40, 30);
        let mut float_img = flat_image(w, h, [0.6, 0.4, 0.2]);
        apply_image(&mut float_img, &params, enc);

        let mut rgb8: Vec<u8> = (0..w * h)
            .flat_map(|_| [153u8, 102, 51])
            .collect();
        apply_rgb8(&mut rgb8, w, h, &params, enc);

        let mut rgb16: Vec<u16> = (0..w * h)
            .flat_map(|_| [39321u16, 26214, 13107])
            .collect();
        apply_rgb16(&mut rgb16, w, h, &params, enc);

        let mut rgba8: Vec<u8> = (0..w * h)
            .flat_map(|_| [153u8, 102, 51, 255])
            .collect();
        apply_rgba8_srgb(&mut rgba8, w, h, &params);

        for i in 0..(w * h) as usize {
            for c in 0..3 {
                let f = to_f32(float_img.data[i * 3 + c]);
                let b8 = rgb8[i * 3 + c] as f32 / 255.0;
                let b16 = rgb16[i * 3 + c] as f32 / 65535.0;
                let ba8 = rgba8[i * 4 + c] as f32 / 255.0;
                assert!((f - b8).abs() <= 1.0 / 255.0 + 1e-3, "rgb8 mismatch at {i}: {f} vs {b8}");
                assert!((f - b16).abs() <= 2e-4, "rgb16 mismatch at {i}: {f} vs {b16}");
                assert_eq!(rgb8[i * 3 + c], rgba8[i * 4 + c], "rgba8 mismatch at {i}");
                assert!((f - ba8).abs() <= 1.0 / 255.0 + 1e-3);
            }
        }
    }

    #[test]
    fn validates_bounds_and_finiteness() {
        assert!(VignetteParams::default().validate().is_ok());
        assert!(VignetteParams { amount: -100.0, midpoint: 0.0, roundness: -100.0, feather: 0.0 }.validate().is_ok());
        assert!(VignetteParams { amount: 100.0, midpoint: 100.0, roundness: 100.0, feather: 100.0 }.validate().is_ok());
        assert!(VignetteParams { amount: 101.0, ..Default::default() }.validate().is_err());
        assert!(VignetteParams { midpoint: -1.0, ..Default::default() }.validate().is_err());
        assert!(VignetteParams { roundness: f32::NAN, ..Default::default() }.validate().is_err());
        assert!(VignetteParams { feather: f32::INFINITY, ..Default::default() }.validate().is_err());
    }
}
