//! Agreement between a render and the camera's own JPEG.
//!
//! Calibration needs a number that means something
//! before it needs captures. This module is that number: given our render of a frame and
//! the camera's JPEG of the same exposure, it reports how far apart they are in ways that
//! separate *brightness* (a tone-curve error, which we can see and reason about) from
//! *structure and colour* (a calibration error, which needs the sweep).
//!
//! Why more than a mean difference: two images can share a mean and look nothing alike —
//! one can be visibly contrastier, another shifted in hue. `mae` catches average offset,
//! `psnr` catches gross error, `ssim_luma` catches structural disagreement (detail,
//! local contrast, edges), and `chroma_delta` catches a hue shift that luma metrics are
//! blind to.
//!
//! The camera JPEG is the reference, not the truth: it is the camera's own rendering,
//! with its own sharpening, noise reduction and tone curve. Agreement with it is the
//! product's goal; agreement with the *scene* is what reference captures measure.

/// How a render compares with a reference image of the same size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Agreement {
    /// Mean absolute difference of luma, in 0..255 units.
    pub mae: f32,
    /// Peak signal-to-noise ratio in dB (255 peak). `f32::INFINITY` for identical images.
    pub psnr: f32,
    /// Mean structural similarity over luminance, 0..=1. 1.0 is identical structure.
    pub ssim_luma: f32,
    /// Mean signed luma difference (render − reference), in 0..255 units. Negative means
    /// our render is darker, which is the direction this pipeline has historically failed.
    pub mean_delta: f32,
    /// Mean absolute difference of the two chroma differences (Cb, Cr), 0..255 units.
    pub chroma_delta: f32,
    pub width: usize,
    pub height: usize,
}

impl Agreement {
    /// A one-line verdict for a log or a table.
    pub fn summary(&self) -> String {
        format!(
            "{}x{} mae {:.2} psnr {:.2} dB ssim {:.3} luma {:+.2} chroma {:.2}",
            self.width,
            self.height,
            self.mae,
            self.psnr,
            self.ssim_luma,
            self.mean_delta,
            self.chroma_delta
        )
    }
}

/// Errors that make a comparison meaningless rather than merely bad.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgreementError {
    /// The two images are different sizes; resize before comparing.
    SizeMismatch {
        a: (usize, usize),
        b: (usize, usize),
    },
    /// A buffer is the wrong length for its declared dimensions.
    Length {
        expected: usize,
        got: usize,
    },
    Empty,
}

impl std::fmt::Display for AgreementError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgreementError::SizeMismatch { a, b } => {
                write!(f, "sizes differ: {}x{} vs {}x{}", a.0, a.1, b.0, b.1)
            }
            AgreementError::Length { expected, got } => {
                write!(f, "expected {expected} values, got {got}")
            }
            AgreementError::Empty => write!(f, "empty image"),
        }
    }
}

impl std::error::Error for AgreementError {}

fn luma(r: u8, g: u8, b: u8) -> f32 {
    0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
}

/// Compare two 8-bit sRGB images of identical geometry.
pub fn compare(
    rendered: &[u8],
    reference: &[u8],
    width: usize,
    height: usize,
) -> Result<Agreement, AgreementError> {
    if width == 0 || height == 0 {
        return Err(AgreementError::Empty);
    }
    let px = width * height;
    if rendered.len() != px * 3 {
        return Err(AgreementError::Length {
            expected: px * 3,
            got: rendered.len(),
        });
    }
    if reference.len() != px * 3 {
        return Err(AgreementError::Length {
            expected: px * 3,
            got: reference.len(),
        });
    }

    let mut mae = 0.0f64;
    let mut signed = 0.0f64;
    let mut chroma = 0.0f64;
    let mut sq = 0.0f64;
    let mut la = Vec::with_capacity(px);
    let mut lb = Vec::with_capacity(px);
    for i in 0..px {
        let o = i * 3;
        let (ar, ag, ab) = (rendered[o], rendered[o + 1], rendered[o + 2]);
        let (br, bg, bb) = (reference[o], reference[o + 1], reference[o + 2]);
        let (ya, yb) = (luma(ar, ag, ab), luma(br, bg, bb));
        let d = ya - yb;
        mae += d.abs() as f64;
        signed += d as f64;
        sq += (d * d) as f64;
        // Cb/Cr in the JPEG sense, so a pure luminance difference does not count twice.
        let cb_a = -0.168_736 * ar as f32 - 0.331_264 * ag as f32 + 0.5 * ab as f32;
        let cb_b = -0.168_736 * br as f32 - 0.331_264 * bg as f32 + 0.5 * bb as f32;
        let cr_a = 0.5 * ar as f32 - 0.418_688 * ag as f32 - 0.081_312 * ab as f32;
        let cr_b = 0.5 * br as f32 - 0.418_688 * bg as f32 - 0.081_312 * bb as f32;
        chroma += ((cb_a - cb_b).abs() + (cr_a - cr_b).abs()) as f64 / 2.0;
        la.push(ya);
        lb.push(yb);
    }
    let n = px as f64;
    let mse = sq / n;
    let psnr = if mse <= f64::EPSILON {
        f32::INFINITY
    } else {
        (10.0 * (255.0f64 * 255.0 / mse).log10()) as f32
    };

    Ok(Agreement {
        mae: (mae / n) as f32,
        psnr,
        ssim_luma: ssim(&la, &lb, width, height),
        mean_delta: (signed / n) as f32,
        chroma_delta: (chroma / n) as f32,
        width,
        height,
    })
}

/// Mean SSIM over 8×8 luma windows with a one-pixel stride near the border.
///
/// The standard constants for 8-bit data (C1 = 6.5025, C2 = 58.5225) and the usual
/// window means/variances. Population (not sample) statistics, because that is what the
/// original formulation uses and the difference at 64 samples is second-order.
fn ssim(a: &[f32], b: &[f32], width: usize, height: usize) -> f32 {
    const W: usize = 8;
    if width < W || height < W {
        // Too small for a window: fall back to a single window over the whole image so
        // the metric degrades in a defined way instead of reporting a meaningless 0.
        return ssim_window(a, b, 0, 0, width.min(width), height.min(height), width);
    }
    let mut total = 0.0f64;
    let mut count = 0u32;
    let mut y = 0;
    while y + W <= height {
        let mut x = 0;
        while x + W <= width {
            total += ssim_window(a, b, x, y, W, W, width) as f64;
            count += 1;
            x += W;
        }
        y += W;
    }
    if count == 0 {
        return 1.0;
    }
    (total / count as f64) as f32
}

fn ssim_window(
    a: &[f32],
    b: &[f32],
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
    stride: usize,
) -> f32 {
    const C1: f32 = 6.5025;
    const C2: f32 = 58.5225;
    let n = (w * h) as f32;
    if n == 0.0 {
        return 1.0;
    }
    let mut sa = 0.0f32;
    let mut sb = 0.0f32;
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            sa += a[y * stride + x];
            sb += b[y * stride + x];
        }
    }
    let (ma, mb) = (sa / n, sb / n);
    let mut var_a = 0.0f32;
    let mut var_b = 0.0f32;
    let mut cov = 0.0f32;
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            let da = a[y * stride + x] - ma;
            let db = b[y * stride + x] - mb;
            var_a += da * da;
            var_b += db * db;
            cov += da * db;
        }
    }
    let (var_a, var_b, cov) = (var_a / n, var_b / n, cov / n);
    let num = (2.0 * ma * mb + C1) * (2.0 * cov + C2);
    let den = (ma * ma + mb * mb + C1) * (var_a + var_b + C2);
    if den.abs() < 1e-12 {
        1.0
    } else {
        num / den
    }
}

/// Downscale an interleaved RGB8 buffer with a box filter, for comparing a render to a
/// reference at a common size without resampling artefacts dominating the metric.
pub fn box_resize(src: &[u8], w: usize, h: usize, tw: usize, th: usize) -> Vec<u8> {
    if w == tw && h == th {
        return src.to_vec();
    }
    let mut out = vec![0u8; tw * th * 3];
    for ty in 0..th {
        let y0 = ty * h / th;
        let y1 = ((ty + 1) * h / th).max(y0 + 1).min(h);
        for tx in 0..tw {
            let x0 = tx * w / tw;
            let x1 = ((tx + 1) * w / tw).max(x0 + 1).min(w);
            let mut acc = [0u32; 3];
            let mut n = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let o = (y * w + x) * 3;
                    acc[0] += src[o] as u32;
                    acc[1] += src[o + 1] as u32;
                    acc[2] += src[o + 2] as u32;
                    n += 1;
                }
            }
            let o = (ty * tw + tx) * 3;
            for c in 0..3 {
                out[o + c] = ((acc[c] as f32) / n as f32).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_images_score_perfectly() {
        let img = vec![120u8; 8 * 8 * 3];
        let a = compare(&img, &img, 8, 8).unwrap();
        assert_eq!(a.mae, 0.0);
        assert_eq!(a.mean_delta, 0.0);
        assert!(a.chroma_delta < 1e-4, "chroma_delta={}", a.chroma_delta);
        assert!((a.ssim_luma - 1.0).abs() < 1e-4);
        assert!(a.psnr.is_infinite());
    }

    #[test]
    fn signed_delta_detects_darker_render() {
        let reference = vec![140u8; 8 * 8 * 3];
        let darker = vec![110u8; 8 * 8 * 3];
        let a = compare(&darker, &reference, 8, 8).unwrap();
        assert!((a.mean_delta - (-30.0)).abs() < 0.01);
        assert!((a.mae - 30.0).abs() < 0.01);
        assert!(a.chroma_delta < 1e-4, "chroma_delta={}", a.chroma_delta);
    }

    #[test]
    fn box_resize_preserves_uniform_colour() {
        let img = vec![42u8, 128, 200].repeat(16 * 16);
        let small = box_resize(&img, 16, 16, 4, 4);
        assert_eq!(small.len(), 4 * 4 * 3);
        assert_eq!(&small[0..3], &[42, 128, 200]);
    }
}
