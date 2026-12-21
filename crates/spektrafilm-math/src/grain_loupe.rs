//! Rendered-grain loupe: nearest-neighbor magnification of actual rendered
//! pixels, an isolated 5×5 high-pass residual view, and live grain statistics.
//!
//! Zero external dependencies; shared by Desktop GPUI (`negs-app` / `app`) and
//! Android (`spektrafilm-native` RPC `grain_loupe`).

/// Border margin in source pixels used for edge-free 5×5 local-mean subtraction.
pub const LOUPE_MARGIN: u32 = 2;

/// Nearest-neighbor magnification factor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoupeZoom {
    X2,
    X4,
    X8,
}

impl LoupeZoom {
    pub const ALL: [Self; 3] = [Self::X2, Self::X4, Self::X8];

    pub fn factor(self) -> u32 {
        match self {
            Self::X2 => 2,
            Self::X4 => 4,
            Self::X8 => 8,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::X2 => "2×",
            Self::X4 => "4×",
            Self::X8 => "8×",
        }
    }

    pub fn from_factor(factor: u32) -> Self {
        match factor {
            2 => Self::X2,
            8 => Self::X8,
            _ => Self::X4,
        }
    }
}

/// Loupe display mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LoupeMode {
    /// Exact unblurred rendered pixels magnified with nearest-neighbor sampling.
    Rendered,
    /// High-pass 5×5 local-mean residual centered on mid-grey (`0.5 + res * 4.5`)
    /// so grain texture stands out cleanly on flat or textured regions.
    Residual,
}

impl LoupeMode {
    pub const ALL: [Self; 2] = [Self::Rendered, Self::Residual];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rendered => "Rendered",
            Self::Residual => "Residual",
        }
    }

    pub fn as_key(self) -> &'static str {
        match self {
            Self::Rendered => "rendered",
            Self::Residual => "residual",
        }
    }

    pub fn from_key(key: &str) -> Self {
        if key.eq_ignore_ascii_case("residual") {
            Self::Residual
        } else {
            Self::Rendered
        }
    }
}

/// Raw rendered RGBA8 patch including [`LOUPE_MARGIN`] pixels on every side.
#[derive(Clone, Debug)]
pub struct LoupePatch {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Magnified loupe image buffers plus measured grain statistics of the interior.
#[derive(Clone, Debug)]
pub struct LoupeOutput {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub bgra: Vec<u8>,
    /// Luminance high-pass residual RMS as a percentage of full scale (`0..=100`).
    pub luma_rms_pct: f32,
    /// Chroma residual RMS (`sqrt(0.5 * (Var(R-G) + Var(B-G)))`) in percent.
    pub chroma_rms_pct: f32,
    /// Average horizontal + vertical lag-1 autocorrelation of the luma residual.
    pub lag1_acf: f32,
    /// Pearson correlation between red and green residuals (`~1` for luma/B&W grain).
    pub rg_corr: f32,
    /// Approximate film pitch per rendered pixel in micrometers.
    pub pixel_pitch_um: f32,
}

/// Square source patch side (including the 2-pixel margin on each side) needed
/// to fill an `out_size × out_size` loupe at `zoom`.
pub fn required_patch_side(out_size: u32, zoom: LoupeZoom) -> u32 {
    out_size.div_ceil(zoom.factor()).max(8) + 2 * LOUPE_MARGIN
}

#[inline]
fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Builds the magnified loupe image and computes real grain statistics from the
/// interior of `patch` (actual rendered pixels, zero synthetic grain).
pub fn render_loupe(
    patch: &LoupePatch,
    zoom: LoupeZoom,
    mode: LoupeMode,
    out_size: u32,
    pixel_pitch_um: f32,
) -> LoupeOutput {
    let out = out_size.clamp(32, 512);
    let m = LOUPE_MARGIN as usize;
    let pw = patch.width as usize;
    let ph = patch.height as usize;

    let valid = pw > 2 * m && ph > 2 * m && patch.rgba.len() >= pw * ph * 4;
    if !valid {
        let n = (out * out * 4) as usize;
        let mut rgba = vec![128u8; n];
        let mut bgra = vec![128u8; n];
        for i in (3..n).step_by(4) {
            rgba[i] = 255;
            bgra[i] = 255;
        }
        return LoupeOutput {
            width: out,
            height: out,
            rgba,
            bgra,
            luma_rms_pct: 0.0,
            chroma_rms_pct: 0.0,
            lag1_acf: 0.0,
            rg_corr: 0.0,
            pixel_pitch_um,
        };
    }

    let inner_w = pw - 2 * m;
    let inner_h = ph - 2 * m;
    let inner_n = inner_w * inner_h;

    let mut res_r = vec![0.0f32; inner_n];
    let mut res_g = vec![0.0f32; inner_n];
    let mut res_b = vec![0.0f32; inner_n];
    let mut res_y = vec![0.0f32; inner_n];

    let inv_255 = 1.0f32 / 255.0;
    let inv_25 = 1.0f32 / 25.0;

    let mut sum_y2 = 0.0f64;
    let mut sum_y = 0.0f64;
    let mut sum_rg2 = 0.0f64;
    let mut sum_bg2 = 0.0f64;
    let mut sum_r = 0.0f64;
    let mut sum_g = 0.0f64;
    let mut sum_r2 = 0.0f64;
    let mut sum_g2 = 0.0f64;
    let mut sum_rg_prod = 0.0f64;

    for iy in 0..inner_h {
        let py = iy + m;
        for ix in 0..inner_w {
            let px = ix + m;
            let mut mr = 0.0f32;
            let mut mg = 0.0f32;
            let mut mb = 0.0f32;
            for ky in (py - 2)..=(py + 2) {
                let row = ky * pw;
                for kx in (px - 2)..=(px + 2) {
                    let i = (row + kx) * 4;
                    mr += patch.rgba[i] as f32;
                    mg += patch.rgba[i + 1] as f32;
                    mb += patch.rgba[i + 2] as f32;
                }
            }
            mr *= inv_255 * inv_25;
            mg *= inv_255 * inv_25;
            mb *= inv_255 * inv_25;

            let ci = (py * pw + px) * 4;
            let cr = patch.rgba[ci] as f32 * inv_255 - mr;
            let cg = patch.rgba[ci + 1] as f32 * inv_255 - mg;
            let cb = patch.rgba[ci + 2] as f32 * inv_255 - mb;
            let cy = 0.2126 * cr + 0.7152 * cg + 0.0722 * cb;

            let idx = iy * inner_w + ix;
            res_r[idx] = cr;
            res_g[idx] = cg;
            res_b[idx] = cb;
            res_y[idx] = cy;

            let df_r = cr as f64;
            let df_g = cg as f64;
            let df_b = cb as f64;
            let df_y = cy as f64;
            sum_y += df_y;
            sum_y2 += df_y * df_y;
            let drg = df_r - df_g;
            let dbg = df_b - df_g;
            sum_rg2 += drg * drg;
            sum_bg2 += dbg * dbg;
            sum_r += df_r;
            sum_g += df_g;
            sum_r2 += df_r * df_r;
            sum_g2 += df_g * df_g;
            sum_rg_prod += df_r * df_g;
        }
    }

    let inv_n = 1.0 / inner_n as f64;
    let luma_rms_pct = (sum_y2 * inv_n).max(0.0).sqrt() as f32 * 100.0;
    let chroma_rms_pct = (0.5 * (sum_rg2 + sum_bg2) * inv_n).max(0.0).sqrt() as f32 * 100.0;

    let mean_y = sum_y * inv_n;
    let var_y = (sum_y2 * inv_n - mean_y * mean_y).max(0.0);
    let lag1_acf = if var_y > 1e-10 {
        let mut cov = 0.0f64;
        let mut cnt = 0usize;
        if inner_w > 1 {
            for iy in 0..inner_h {
                let row = iy * inner_w;
                for ix in 0..(inner_w - 1) {
                    cov += (res_y[row + ix] as f64 - mean_y) * (res_y[row + ix + 1] as f64 - mean_y);
                    cnt += 1;
                }
            }
        }
        if inner_h > 1 {
            for iy in 0..(inner_h - 1) {
                let row = iy * inner_w;
                for ix in 0..inner_w {
                    cov += (res_y[row + ix] as f64 - mean_y) * (res_y[row + inner_w + ix] as f64 - mean_y);
                    cnt += 1;
                }
            }
        }
        if cnt > 0 {
            ((cov / cnt as f64) / var_y).clamp(-1.0, 1.0) as f32
        } else {
            0.0
        }
    } else {
        0.0
    };

    let mean_r = sum_r * inv_n;
    let mean_g = sum_g * inv_n;
    let var_r = (sum_r2 * inv_n - mean_r * mean_r).max(0.0);
    let var_g = (sum_g2 * inv_n - mean_g * mean_g).max(0.0);
    let denom = (var_r * var_g).sqrt();
    let rg_corr = if denom > 1e-10 {
        ((sum_rg_prod * inv_n - mean_r * mean_g) / denom).clamp(-1.0, 1.0) as f32
    } else {
        0.0
    };

    let n_out = (out * out * 4) as usize;
    let mut rgba = vec![255u8; n_out];
    let mut bgra = vec![255u8; n_out];
    let out_u = out as usize;
    let _ = zoom;

    for oy in 0..out_u {
        let iy = (oy * inner_h) / out_u;
        let py = iy + m;
        for ox in 0..out_u {
            let ix = (ox * inner_w) / out_u;
            let (ru, gu, bu) = match mode {
                LoupeMode::Rendered => {
                    let si = (py * pw + (ix + m)) * 4;
                    (patch.rgba[si], patch.rgba[si + 1], patch.rgba[si + 2])
                }
                LoupeMode::Residual => {
                    let idx = iy * inner_w + ix;
                    let gain = 4.5f32;
                    (
                        to_u8(0.5 + res_r[idx] * gain),
                        to_u8(0.5 + res_g[idx] * gain),
                        to_u8(0.5 + res_b[idx] * gain),
                    )
                }
            };
            let di = (oy * out_u + ox) * 4;
            rgba[di] = ru;
            rgba[di + 1] = gu;
            rgba[di + 2] = bu;
            rgba[di + 3] = 255;
            bgra[di] = bu;
            bgra[di + 1] = gu;
            bgra[di + 2] = ru;
            bgra[di + 3] = 255;
        }
    }

    LoupeOutput {
        width: out,
        height: out,
        rgba,
        bgra,
        luma_rms_pct,
        chroma_rms_pct,
        lag1_acf,
        rg_corr,
        pixel_pitch_um,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg(state: &mut u32) -> f32 {
        *state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        ((*state >> 8) as f32) / 16_777_216.0
    }

    fn make_patch(side: u32, mut f: impl FnMut(u32, u32) -> [u8; 3]) -> LoupePatch {
        let mut rgba = vec![255u8; (side * side * 4) as usize];
        for y in 0..side {
            for x in 0..side {
                let [r, g, b] = f(x, y);
                let i = ((y * side + x) * 4) as usize;
                rgba[i] = r;
                rgba[i + 1] = g;
                rgba[i + 2] = b;
                rgba[i + 3] = 255;
            }
        }
        LoupePatch { width: side, height: side, rgba }
    }

    #[test]
    fn flat_patch_has_zero_rms_and_midgrey_residual() {
        let side = required_patch_side(64, LoupeZoom::X4);
        let patch = make_patch(side, |_, _| [110, 140, 90]);
        let res = render_loupe(&patch, LoupeZoom::X4, LoupeMode::Residual, 64, 6.0);
        assert!(res.luma_rms_pct < 1e-3);
        assert!(res.chroma_rms_pct < 1e-3);
        assert_eq!(res.lag1_acf, 0.0);
        assert_eq!(res.rg_corr, 0.0);
        assert!((res.rgba[0] as i32 - 128).abs() <= 1);
    }

    #[test]
    fn monochrome_luma_noise_has_high_rg_corr_and_zero_chroma_rms() {
        let side = required_patch_side(128, LoupeZoom::X2);
        let mut rng = 42u32;
        let patch = make_patch(side, |_, _| {
            let v = (128.0 + (lcg(&mut rng) - 0.5) * 60.0).clamp(0.0, 255.0) as u8;
            [v, v, v]
        });
        let out = render_loupe(&patch, LoupeZoom::X2, LoupeMode::Residual, 128, 6.0);
        assert!(out.luma_rms_pct > 4.0);
        assert!(out.chroma_rms_pct < 0.01);
        assert!(out.rg_corr > 0.99);
        assert!(out.lag1_acf.abs() < 0.2);
    }

    #[test]
    fn independent_rgb_noise_has_near_zero_rg_corr() {
        let side = required_patch_side(160, LoupeZoom::X2);
        let mut rng = 7u32;
        let patch = make_patch(side, |_, _| {
            [
                (128.0 + (lcg(&mut rng) - 0.5) * 60.0) as u8,
                (128.0 + (lcg(&mut rng) - 0.5) * 60.0) as u8,
                (128.0 + (lcg(&mut rng) - 0.5) * 60.0) as u8,
            ]
        });
        let out = render_loupe(&patch, LoupeZoom::X2, LoupeMode::Rendered, 160, 6.0);
        assert!(out.rg_corr.abs() < 0.15, "got rg_corr={}", out.rg_corr);
        assert!(out.chroma_rms_pct > 2.0);
    }

    #[test]
    fn correlated_pattern_has_positive_lag1_acf() {
        let side = required_patch_side(128, LoupeZoom::X2);
        let patch = make_patch(side, |x, y| {
            let v = if ((x / 4) + (y / 4)) % 2 == 0 { 160 } else { 96 };
            [v, v, v]
        });
        let out = render_loupe(&patch, LoupeZoom::X2, LoupeMode::Residual, 128, 6.0);
        assert!(out.lag1_acf > 0.35, "got lag1_acf={}", out.lag1_acf);
    }

    #[test]
    fn rendered_mode_uses_exact_nearest_neighbor_pixels() {
        let side = required_patch_side(64, LoupeZoom::X4);
        let patch = make_patch(side, |x, y| [((x * 13) % 256) as u8, ((y * 17) % 256) as u8, 42]);
        let out = render_loupe(&patch, LoupeZoom::X4, LoupeMode::Rendered, 64, 4.5);
        // Interior pixel (0, 0) maps to source pixel (LOUPE_MARGIN, LOUPE_MARGIN).
        let si = ((LOUPE_MARGIN * side + LOUPE_MARGIN) * 4) as usize;
        assert_eq!(&out.rgba[0..4], &patch.rgba[si..si + 4]);
        assert_eq!(out.bgra[0], out.rgba[2]);
        assert_eq!(out.bgra[1], out.rgba[1]);
        assert_eq!(out.bgra[2], out.rgba[0]);
    }
}
