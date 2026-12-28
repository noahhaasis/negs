//! Procedural 120 / filed-negative-carrier film border.
//!
//! Renders an organic black frame with an irregular inner edge and softly
//! rounded corners directly at the output resolution (no bitmap texture, no
//! nine-patch stretching). Every dimension is expressed in fractions of the
//! frame's short side so previews and 60 MP exports match pixel-for-pixel and
//! wide/square/portrait aspect ratios keep uniform physical edge detail.

use std::path::Path;

use rayon::prelude::*;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{Scalar, from_f32, to_f32};

use crate::border::Rgb;
use crate::encoding::Encoding;

/// Deterministic 32-bit seed (FNV-1a) from an arbitrary byte slice (e.g. a
/// photo's UTF-8 filename). Kept 32-bit so Rust, JavaScript (`web/`,
/// `film-borders/`) and Kotlin (`android/`) produce the exact same seed for
/// the same filename and pass it losslessly through JSON.
pub fn seed_from_bytes(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Deterministic 32-bit seed from a string.
pub fn seed_from_str(s: &str) -> u32 {
    seed_from_bytes(s.as_bytes())
}

/// Deterministic 32-bit seed from a photograph's file path, hashing only its
/// file name so moving a folder or syncing edits keeps the same border.
pub fn seed_from_path(path: &Path) -> u32 {
    match path.file_name().and_then(|n| n.to_str()) {
        Some(name) => seed_from_str(name),
        None => seed_from_bytes(path.as_os_str().as_encoded_bytes()),
    }
}

#[inline]
fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e3779b97f4a7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

#[derive(Clone, Copy)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(splitmix64(seed ^ 0x517cc1b727220a95))
    }

    #[inline]
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        splitmix64(self.0)
    }

    /// Uniform in `[0, 1)`.
    #[inline]
    fn f32(&mut self) -> f32 {
        ((self.next_u64() >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
    }

    /// Uniform in `[lo, hi]`.
    #[inline]
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.f32()
    }
}

#[inline]
fn hash1(i: i32, seed: u64) -> f32 {
    let h = splitmix64((i as i64 as u64).wrapping_mul(0x9e3779b97f4a7c15) ^ seed);
    ((h >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
}

#[inline]
fn hash2(ix: i32, iy: i32, seed: u64) -> f32 {
    let k = (ix as i64 as u64).wrapping_mul(0x9e3779b97f4a7c15)
        ^ (iy as i64 as u64).wrapping_mul(0xbf58476d1ce4e5b9)
        ^ seed;
    let h = splitmix64(k);
    ((h >> 40) as f32) * (1.0 / ((1u32 << 24) as f32))
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// 1D value noise in `[-1, 1]` with smooth (slightly crisper than quintic)
/// interpolation so hand-filed edges feel faceted rather than sinusoidal.
#[inline]
fn noise1(x: f32, seed: u64) -> f32 {
    let i = x.floor() as i32;
    let f = smoothstep(x - i as f32);
    let a = hash1(i, seed);
    let b = hash1(i + 1, seed);
    (a + (b - a) * f) * 2.0 - 1.0
}

/// 2D smooth value noise in `[-1, 1]`.
#[inline]
fn noise2(x: f32, y: f32, seed: u64) -> f32 {
    let ix = x.floor() as i32;
    let iy = y.floor() as i32;
    let fx = smoothstep(x - ix as f32);
    let fy = smoothstep(y - iy as f32);
    let a = hash2(ix, iy, seed);
    let b = hash2(ix + 1, iy, seed);
    let c = hash2(ix, iy + 1, seed);
    let d = hash2(ix + 1, iy + 1, seed);
    let top = a + (b - a) * fx;
    let bot = c + (d - c) * fx;
    (top + (bot - top) * fy) * 2.0 - 1.0
}

/// Multi-lobed localized filing mark, metal burr, or shallow carrier notch.
#[derive(Clone, Copy)]
struct Feature {
    /// Up to 3 overlapping lobes so protrusions have organic flat/stepped
    /// silhouettes instead of isolated geometric bumps.
    lobes: [(f32, f32, f32, f32); 3], // (pos, wl, wr, height)
    lobe_count: usize,
    /// Center and half-span of optional optical fuzz (out-of-focus burr/fiber).
    fuzz_pos: f32,
    fuzz_half: f32,
    fuzz_amt: f32,
}

impl Feature {
    #[inline]
    fn eval(&self, s: f32) -> (f32, f32) {
        let mut h = 0.0f32;
        for &(pos, wl, wr, height) in &self.lobes[..self.lobe_count] {
            let dx = s - pos;
            let w = if dx < 0.0 { wl } else { wr };
            let adx = dx.abs();
            if adx < w {
                let u = 1.0 - adx / w;
                // Flat-topped / steeper-shouldered profile: looks like a filed
                // ledge or metal chip rather than a pointed triangle.
                let k = (u * (2.0 - u)).powf(1.35);
                h += height * k;
            }
        }
        let fuzz = if self.fuzz_amt > 0.0 {
            let df = (s - self.fuzz_pos).abs();
            if df < self.fuzz_half {
                let u = 1.0 - df / self.fuzz_half;
                self.fuzz_amt * u * u
            } else {
                0.0
            }
        } else {
            0.0
        };
        (h, fuzz)
    }
}

/// Per-edge sample: `(inward_depth, extra_softness)` in units of `short`.
#[derive(Clone, Copy)]
struct EdgeSample {
    depth: f32,
    fuzz: f32,
}

/// Parameters for one of the 4 slightly irregular rounded corners.
#[derive(Clone, Copy)]
struct Corner {
    /// Tighter darkroom-carrier corner radius in units of `short`.
    radius: f32,
    /// Superellipse exponent (~2.0 circular, 2.2–2.8 slightly tighter/filed).
    exp: f32,
    /// Multi-scale angular roughness along `[0, pi/2]`.
    noise_seed: u64,
    noise_off: f32,
    rough_amp: f32,
    /// Slight localized corner softness variation.
    fuzz: f32,
}

impl Corner {
    fn random(rng: &mut Rng) -> Self {
        Self {
            radius: rng.range(0.010, 0.0175),
            exp: rng.range(2.05, 2.75),
            noise_seed: rng.next_u64(),
            noise_off: rng.range(0.0, 100.0),
            rough_amp: rng.range(0.0007, 0.0016),
            fuzz: rng.range(0.0, 0.0003),
        }
    }

    /// Corner signed distance for inward distances `(a, b)` from the two
    /// meeting edges. Returns `(signed_distance_into_photo, extra_fuzz)`.
    #[inline]
    fn eval(&self, a: f32, b: f32) -> (f32, f32) {
        let dx = self.radius - a;
        let dy = self.radius - b;
        let p = self.exp;
        let d = (dx.powf(p) + dy.powf(p)).powf(1.0 / p);
        let theta = dy.atan2(dx);
        // Vanishes cleanly at theta = 0 and theta = pi/2 so the corner meets
        // the straight edges with C1 continuity.
        let blend = (2.0 * theta).sin().max(0.0);
        // Multi-scale angular irregularity so corners feel hand-filed rather
        // than CAD arcs.
        let t = theta * (2.0 / std::f32::consts::PI); // [0, 1]
        let n = 0.55 * noise1(t * 3.5 + self.noise_off, self.noise_seed)
            + 0.30 * noise1(t * 9.0 + self.noise_off + 17.1, self.noise_seed ^ 0x3c6ef372)
            + 0.15 * noise1(t * 21.0 + self.noise_off + 41.7, self.noise_seed ^ 0xbb67ae85);
        let jitter = blend * self.rough_amp * n;
        (self.radius - d + jitter, self.fuzz * blend)
    }
}

/// Precomputed procedural filed-carrier frame for a `(width, height)` canvas.
pub struct Film120Frame {
    width: u32,
    height: u32,
    short: f32,
    /// Maximum distance (in pixels) from any edge where alpha can be non-zero.
    band_px: u32,
    top: Vec<EdgeSample>,
    bot: Vec<EdgeSample>,
    left: Vec<EdgeSample>,
    right: Vec<EdgeSample>,
    /// Corners: top-left, top-right, bottom-left, bottom-right.
    corners: [Corner; 4],
    grain_seed: u64,
    wisp_seed: u64,
}

impl Film120Frame {
    /// Build a deterministic frame for a `width` × `height` canvas (including
    /// the small `film_geometry` inset) from `seed`.
    pub fn new(width: u32, height: u32, seed: u32) -> Self {
        let short = width.min(height).max(1) as f32;
        let mut rng = Rng::new(seed as u64);

        // Natural asymmetry across the 4 edges: real filed carriers usually
        // have 1–2 noticeably rougher edges and 2 cleaner (yet still finely
        // textured) edges.
        let mut tiers = [
            rng.range(1.05, 1.38),
            rng.range(0.70, 0.98),
            rng.range(0.45, 0.68),
            rng.range(0.32, 0.50),
        ];
        for i in (1..4).rev() {
            let j = (rng.next_u64() as usize) % (i + 1);
            tiers.swap(i, j);
        }

        // Frame-wide weight bias around ~1.28% of short side (matches film.png's 1.20–1.38%).
        let frame_bias = rng.range(-0.0008, 0.0010);

        let top = build_edge(width, short, tiers[0], frame_bias, &mut rng);
        let bot = build_edge(width, short, tiers[1], frame_bias, &mut rng);
        let left = build_edge(height, short, tiers[2], frame_bias, &mut rng);
        let right = build_edge(height, short, tiers[3], frame_bias, &mut rng);

        let corners = [
            Corner::random(&mut rng),
            Corner::random(&mut rng),
            Corner::random(&mut rng),
            Corner::random(&mut rng),
        ];

        let max_depth = 0.026f32;
        let max_corner = 0.020f32;
        let max_soft = 0.006f32;
        let band_px = ((max_depth + max_corner + max_soft) * short).ceil() as u32 + 4;

        let grain_seed = rng.next_u64();
        let wisp_seed = rng.next_u64();

        Self {
            width,
            height,
            short,
            band_px,
            top,
            bot,
            left,
            right,
            corners,
            grain_seed,
            wisp_seed,
        }
    }

    /// Opacity of the black frame at pixel `(x, y)`, in `[0, 1]`.
    #[inline]
    pub fn alpha(&self, x: u32, y: u32) -> f32 {
        let band = self.band_px;
        if x >= band
            && x + band < self.width
            && y >= band
            && y + band < self.height
        {
            return 0.0;
        }

        let inv_short = 1.0 / self.short;
        let px = x as f32 + 0.5;
        let py = y as f32 + 0.5;

        let dt = py * inv_short;
        let db = (self.height as f32 - py) * inv_short;
        let dl = px * inv_short;
        let dr = (self.width as f32 - px) * inv_short;

        let et = self.top[x as usize];
        let eb = self.bot[x as usize];
        let el = self.left[y as usize];
        let er = self.right[y as usize];

        let st = dt - et.depth;
        let sb = db - eb.depth;
        let sl = dl - el.depth;
        let sr = dr - er.depth;

        let (sv, fv, top_half) = if st <= sb { (st, et.fuzz, true) } else { (sb, eb.fuzz, false) };
        let (sh, fh, left_half) = if sl <= sr { (sl, el.fuzz, true) } else { (sr, er.fuzz, false) };

        let corner_idx = match (top_half, left_half) {
            (true, true) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 3,
        };
        let corner = &self.corners[corner_idx];

        let (s, extra_fuzz) = if sv < corner.radius && sh < corner.radius {
            let (cs, cf) = corner.eval(sv, sh);
            (cs, cf + 0.5 * (fv + fh))
        } else if sv <= sh {
            (sv, fv)
        } else {
            (sh, fh)
        };

        let s_px = s * self.short;
        let base_soft = (self.short * 0.00068).max(0.75);
        let soft = base_soft + self.short * extra_fuzz;

        if s_px >= soft * 2.2 {
            return 0.0;
        }
        if s_px <= -soft * 1.5 {
            return 1.0;
        }

        // High-frequency 2D micro-grain along the transition band breaks up
        // smooth vector ramps at 100% / 200% zoom.
        let u = px * inv_short;
        let v = py * inv_short;
        let grain = 0.65 * noise2(u * 260.0, v * 260.0, self.grain_seed)
            + 0.35 * noise2(u * 620.0, v * 620.0, self.grain_seed ^ 0x6a09e667);

        let mut s_perturbed = s_px + grain * (0.28 * base_soft);

        // Where a rough burr has optical overhang (`extra_fuzz > 0`), modulate
        // the soft shadow with 2D cloudy micro-structure (like out-of-focus
        // carrier lint/burr overhang in a darkroom enlarger).
        if extra_fuzz > 0.0001 {
            let wisp = 0.60 * noise2(u * 140.0, v * 140.0, self.wisp_seed)
                + 0.40 * noise2(u * 340.0, v * 340.0, self.wisp_seed ^ 0xa54ff53a);
            s_perturbed += wisp * (self.short * extra_fuzz * 0.85);
        }

        let t = (soft - s_perturbed) / (2.0 * soft);
        smoothstep(t)
    }

    /// Composite the black frame onto an `f32`/`Scalar` [`ImageBuf`].
    pub fn composite(&self, out: &mut ImageBuf, encoding: Encoding) {
        let w = out.width as usize;
        let black = Rgb::BLACK.values(encoding);
        out.data
            .par_chunks_exact_mut(w * 3)
            .enumerate()
            .for_each(|(y, row)| {
                let y = y as u32;
                let in_middle = y >= self.band_px && y + self.band_px < self.height;
                if in_middle {
                    let b = (self.band_px as usize).min(w);
                    for x in 0..b {
                        blend_scalar(&mut row[x * 3..x * 3 + 3], black, self.alpha(x as u32, y));
                    }
                    for x in w.saturating_sub(b)..w {
                        blend_scalar(&mut row[x * 3..x * 3 + 3], black, self.alpha(x as u32, y));
                    }
                } else {
                    for (x, px) in row.chunks_exact_mut(3).enumerate() {
                        blend_scalar(px, black, self.alpha(x as u32, y));
                    }
                }
            });
    }

    /// Composite the black frame onto an 8-bit sRGB RGB buffer.
    pub fn composite_rgb8(&self, out: &mut [u8]) {
        let w = self.width as usize;
        out.par_chunks_exact_mut(w * 3)
            .enumerate()
            .for_each(|(y, row)| {
                let y = y as u32;
                let in_middle = y >= self.band_px && y + self.band_px < self.height;
                if in_middle {
                    let b = (self.band_px as usize).min(w);
                    for x in 0..b {
                        blend_rgb8(&mut row[x * 3..x * 3 + 3], self.alpha(x as u32, y));
                    }
                    for x in w.saturating_sub(b)..w {
                        blend_rgb8(&mut row[x * 3..x * 3 + 3], self.alpha(x as u32, y));
                    }
                } else {
                    for (x, px) in row.chunks_exact_mut(3).enumerate() {
                        blend_rgb8(px, self.alpha(x as u32, y));
                    }
                }
            });
    }

    /// Render a standalone RGBA mask of `width` × `height` for preview textures
    /// (WebGPU / Android).
    pub fn preview(width: u32, height: u32, seed: u32) -> image::RgbaImage {
        Self::new(width, height, seed).to_rgba()
    }

    /// Render the frame as an RGBA mask (black with alpha) — useful for GPU
    /// preview textures (WebGPU / Android).
    pub fn to_rgba(&self) -> image::RgbaImage {
        let w = self.width as usize;
        let mut buf = vec![0u8; w * self.height as usize * 4];
        buf.par_chunks_exact_mut(w * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let y = y as u32;
                let in_middle = y >= self.band_px && y + self.band_px < self.height;
                if in_middle {
                    let b = (self.band_px as usize).min(w);
                    for x in 0..b {
                        row[x * 4 + 3] = (self.alpha(x as u32, y) * 255.0).round() as u8;
                    }
                    for x in w.saturating_sub(b)..w {
                        row[x * 4 + 3] = (self.alpha(x as u32, y) * 255.0).round() as u8;
                    }
                } else {
                    for (x, px) in row.chunks_exact_mut(4).enumerate() {
                        px[3] = (self.alpha(x as u32, y) * 255.0).round() as u8;
                    }
                }
            });
        image::RgbaImage::from_raw(self.width, self.height, buf).expect("buffer matches dimensions")
    }
}

#[inline]
fn blend_scalar(px: &mut [Scalar], black: [Scalar; 3], alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    if alpha >= 1.0 {
        px.copy_from_slice(&black);
        return;
    }
    let inv = 1.0 - alpha;
    for (v, &b) in px.iter_mut().zip(&black) {
        *v = from_f32(to_f32(b) * alpha + to_f32(*v) * inv);
    }
}

#[inline]
fn blend_rgb8(px: &mut [u8], alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    if alpha >= 1.0 {
        px[0] = 0;
        px[1] = 0;
        px[2] = 0;
        return;
    }
    let keep = 1.0 - alpha;
    for v in px.iter_mut() {
        *v = (*v as f32 * keep).round_ties_even() as u8;
    }
}

/// Precompute the 1D inward-depth and extra-softness profile along one edge of
/// `len` pixels, normalized to `short`.
fn build_edge(
    len: u32,
    short: f32,
    tier: f32,
    frame_bias: f32,
    rng: &mut Rng,
) -> Vec<EdgeSample> {
    let span = len as f32 / short;
    let base = (0.0124 + frame_bias + rng.range(-0.0009, 0.0009)).clamp(0.0105, 0.0145);
    let tilt = rng.range(-0.0008, 0.0008);

    let s_bow = rng.next_u64();
    let s_warp1 = rng.next_u64();
    let s_warp2 = rng.next_u64();
    let s_m1 = rng.next_u64();
    let s_m2 = rng.next_u64();
    let s_m3 = rng.next_u64();
    let s_f1 = rng.next_u64();
    let s_f2 = rng.next_u64();
    let s_f3 = rng.next_u64();
    let s_micro = rng.next_u64();
    let s_env = rng.next_u64();
    let off_bow = rng.range(0.0, 100.0);
    let off_med = rng.range(0.0, 100.0);
    let off_fine = rng.range(0.0, 100.0);
    let off_env = rng.range(0.0, 100.0);

    // Sparse multi-lobed filing marks, burrs, and occasional shallow file dips.
    let mut features = Vec::new();
    let cell = 0.125f32;
    let margin = 0.035f32;
    if span > 2.0 * margin {
        let count = ((span - 2.0 * margin) / cell).ceil() as usize;
        let prob = (0.16 + 0.34 * tier).min(0.68);
        for i in 0..count {
            if rng.f32() >= prob {
                continue;
            }
            let c0 = margin + i as f32 * cell;
            let c1 = (c0 + cell).min(span - margin);
            let pos = rng.range(c0, c1);
            let kind = rng.f32();
            if kind < 0.72 {
                // Multi-lobed organic filing burr / carrier lip shelf.
                let w_main_l = rng.range(0.0055, 0.022);
                let w_main_r = rng.range(0.0055, 0.022);
                let h_main = rng.range(0.0014, 0.0048) * (0.45 + 0.55 * tier);
                let mut lobes = [(0.0, 0.0, 0.0, 0.0); 3];
                lobes[0] = (pos, w_main_l, w_main_r, h_main);
                let mut lobe_count = 1;
                // Add 1–2 overlapping shoulders so the silhouette is irregular,
                // never a solitary clean bump.
                let extra = if rng.f32() < 0.45 { 2 } else { 1 };
                for k in 0..extra {
                    let sign = if k == 0 {
                        if rng.f32() < 0.5 { -1.0 } else { 1.0 }
                    } else {
                        -lobes[1].0.signum()
                    };
                    let offset = sign * rng.range(0.35, 1.05) * w_main_l.max(w_main_r);
                    let wl = rng.range(0.0035, 0.014);
                    let wr = rng.range(0.0035, 0.014);
                    let h = h_main * rng.range(0.30, 0.75);
                    lobes[lobe_count] = (pos + offset, wl, wr, h);
                    lobe_count += 1;
                }
                // ~40% of rougher burrs get a subtle soft-focus optical halo/overhang.
                let (fuzz_pos, fuzz_half, fuzz_amt) = if rng.f32() < 0.40 * tier.min(1.1) {
                    (
                        pos + rng.range(-0.008, 0.008),
                        (w_main_l + w_main_r) * rng.range(0.75, 1.35),
                        rng.range(0.0005, 0.0018),
                    )
                } else {
                    (0.0, 0.0, 0.0)
                };
                features.push(Feature {
                    lobes,
                    lobe_count,
                    fuzz_pos,
                    fuzz_half,
                    fuzz_amt,
                });
            } else if kind < 0.88 {
                // Tight crisp double-chip / emulsion burr (kept low & blunt-topped
                // so narrow nibs never read as pointy triangles).
                let w1 = rng.range(0.0035, 0.0075);
                let w2 = rng.range(0.0028, 0.0065);
                let h1 = rng.range(0.0013, 0.0032) * (0.50 + 0.50 * tier);
                let sign = if rng.f32() < 0.5 { -1.0 } else { 1.0 };
                let lobes = [
                    (pos, w1, w2, h1),
                    (pos + sign * w1 * 0.85, w2, w1 * 0.85, h1 * rng.range(0.45, 0.78)),
                    (0.0, 0.0, 0.0, 0.0),
                ];
                features.push(Feature {
                    lobes,
                    lobe_count: 2,
                    fuzz_pos: 0.0,
                    fuzz_half: 0.0,
                    fuzz_amt: 0.0,
                });
            } else {
                // Shallow outward filing bite.
                let wl = rng.range(0.008, 0.026);
                let wr = rng.range(0.008, 0.026);
                let h = -rng.range(0.0007, 0.0018) * (0.45 + 0.55 * tier);
                let lobes = [
                    (pos, wl, wr, h),
                    (0.0, 0.0, 0.0, 0.0),
                    (0.0, 0.0, 0.0, 0.0),
                ];
                features.push(Feature {
                    lobes,
                    lobe_count: 1,
                    fuzz_pos: 0.0,
                    fuzz_half: 0.0,
                    fuzz_amt: 0.0,
                });
            }
        }
    }

    let inv_short = 1.0 / short;
    (0..len)
        .map(|i| {
            let s = (i as f32 + 0.5) * inv_short;
            let u_norm = (s / span) - 0.5;

            // Slowly varying local roughness envelope so parts of an edge can
            // be busier and other stretches calmer (just like hand-filing).
            let env = 0.55 + 0.45 * (noise1(s * 3.2 + off_env, s_env) * 0.5 + 0.5);

            // 1. Subtle macro carrier bow + gentle tilt.
            let bow = 0.00055 * tier * noise1(s * 2.1 + off_bow, s_bow)
                + 0.00032 * tier * noise1(s * 4.3 + off_bow + 17.3, s_bow ^ 0x55aa);

            // 2. Domain-warped medium filing shelves/ledges (wavelengths ~15–150px at 1550px).
            // Stronger mid-high octave weights + inward skew keep it organic & non-wavy.
            let sw = s
                + 0.016 * noise1(s * 11.0 + off_med, s_warp1)
                + 0.005 * noise1(s * 29.0 + off_med + 9.4, s_warp2);
            let m = 0.44 * noise1(sw * 9.5 + off_med, s_m1)
                + 0.34 * noise1(sw * 22.0 + off_med + 31.1, s_m2)
                + 0.22 * noise1(sw * 48.0 + off_med + 63.7, s_m3);
            let m_skew = if m > 0.0 {
                m.powf(1.08)
            } else {
                m * 0.52
            };
            let med = 0.00205 * tier * env * m_skew;

            // 3. Continuous crisp metal-file micro-roughness (even on cleaner edges,
            // matching the fine 1–2px tooth visible on film.png's bottom edge).
            let fine_amp = 0.00088 * (0.48 + 0.52 * tier) * (0.7 + 0.3 * env);
            let f1 = noise1(sw * 85.0 + off_fine, s_f1);
            let f2 = noise1(s * 185.0 + off_fine + 11.7, s_f2);
            let f3 = noise1(s * 380.0 + off_fine + 29.3, s_f3);
            // Slightly ridged fine texture (emphasizes small metallic teeth/chips).
            let fine = fine_amp * (0.48 * f1 + 0.32 * f2 + 0.20 * f3);

            // Ultra-fine sub-millimeter metal texture for 24–60 MP close-ups.
            let micro = 0.00022 * (0.5 + 0.5 * tier) * noise1(s * 760.0 + off_fine + 53.1, s_micro);

            // 4. Multi-lobed localized burrs, chips, and dips.
            let mut feat_h = 0.0f32;
            let mut fuzz = 0.0f32;
            for f in &features {
                let (fh, ff) = f.eval(s);
                feat_h += fh;
                fuzz = fuzz.max(ff);
            }

            let depth = (base + tilt * u_norm + bow + med + fine + micro + feat_h).clamp(0.0085, 0.0245);
            EdgeSample { depth, fuzz }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_is_deterministic_and_varied() {
        assert_eq!(seed_from_str("DSC_0001.NEF"), seed_from_str("DSC_0001.NEF"));
        assert_ne!(seed_from_str("DSC_0001.NEF"), seed_from_str("DSC_0002.NEF"));
        assert_eq!(seed_from_path(Path::new("/a/b/DSC_0001.NEF")), seed_from_path(Path::new("/x/DSC_0001.NEF")));
        // Known FNV-1a 32-bit test vector (must match JS & Kotlin helpers).
        assert_eq!(seed_from_str("DSC_0001.NEF"), 0x952a_eb9a);
        assert_eq!(seed_from_str("café.jpg"), 0xdfbf_e910);
    }

    #[test]
    fn frame_interior_is_clear_and_rim_is_opaque() {
        let frame = Film120Frame::new(1200, 800, seed_from_str("test.dng"));
        assert_eq!(frame.alpha(600, 400), 0.0);
        assert_eq!(frame.alpha(0, 0), 1.0);
        assert_eq!(frame.alpha(1199, 799), 1.0);
        assert_eq!(frame.alpha(600, 1), 1.0);
        assert_eq!(frame.alpha(1, 400), 1.0);
    }

    #[test]
    fn depth_stays_within_safe_bounds_across_many_seeds() {
        for seed in 0..64u32 {
            let f = Film120Frame::new(900, 600, seed);
            for edge in [&f.top, &f.bot, &f.left, &f.right] {
                for s in edge {
                    assert!(s.depth >= 0.0085 && s.depth <= 0.0245, "seed {seed}: {}", s.depth);
                }
            }
        }
    }
}
