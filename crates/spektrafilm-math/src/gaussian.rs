//! Gaussian blurs: a FIR below σ = 3 and the Young-van Vliet recursive filter
//! from there on, as upstream's `fast_gaussian_filter` dispatches them.
//!
//! Both are laid out for SIMD and for the cache. The FIR runs its row and
//! column filters in one pass over a band of rows, through a ring of
//! row-filtered lines, and several kernels can share that pass. The recursive
//! filter can't vectorise along its own axis, so it runs 8 rows in step, and
//! columns in blocks [`COLS`] wide.

// `simd_kernel!` picks each body by its `Madd`, which bodies that never fuse
// leave unused.
#![allow(clippy::extra_unused_type_parameters)]

use crate::image::ImageBuf;
use crate::precision::{ONE, Scalar, ZERO, from_f32, from_f64};
use crate::simd::Madd;
use crate::simd_kernel;
use rayon::prelude::*;

/// Rows of output one task of the FIR makes, at least.
const BAND: usize = 64;
/// Values the FIR accumulates in registers at once.
const CHUNK: usize = 32;
/// Rows the recursive filter runs side by side.
const ROWS: usize = 8;
/// Width of a column block of the recursive filter.
const COLS: usize = 64;
/// Columns of a block whose state stays in registers together.
const LANES: usize = 16;

/// Python `_dispatch_2d`: `sigma >= SMALL_SIGMA_MAX (=3.0)` is recursive,
/// strictly less is FIR. NaN is recursive.
fn is_small(sigma: Scalar) -> bool {
    sigma < from_f64(3.0)
}

/// Single-channel 2D Gaussian blur of a `w * h` plane: FIR for σ < 3, else
/// Young-van Vliet. σ ≤ 0 copies. Callers that need per-channel σ use it to
/// avoid the 3x-redundant work of blurring a 3-channel `ImageBuf`.
pub fn gaussian_blur_channel(data: &[Scalar], w: u32, h: u32, sigma: f32) -> Vec<Scalar> {
    let wu = w as usize;
    let hu = h as usize;
    assert_eq!(data.len(), wu * hu);
    if sigma <= 0.0 || data.is_empty() {
        return data.to_vec();
    }
    let sigma = from_f32(sigma);
    if is_small(sigma) {
        let mut out = vec![ZERO; data.len()];
        fir_bank(data, &mut out, wu, hu, 1, &[sigma], Mix::One);
        out
    } else {
        let mut out = data.to_vec();
        iir_blur(&mut out, wu, hu, sigma);
        out
    }
}

/// The steps of an exact blur: blurring this many times with the returned
/// sigma blurs once with `sigma`. One step up to σ = 16 (a radius of 48
/// pixels), which is as wide as the GPU's kernel goes
/// (`ref_blur_fir_wide.wgsl`).
pub fn exact_blur_steps(sigma: f64) -> (usize, f64) {
    const STEP_SIGMA_MAX: f64 = 16.0;
    let steps = (sigma / STEP_SIGMA_MAX).powi(2).ceil().max(1.0);
    (steps as usize, sigma / steps.sqrt())
}

/// [`gaussian_blur_channel`] with a true Gaussian kernel at every sigma, where
/// that one switches to a recursive filter from σ = 3 on. The recursive
/// filter runs a little wide. Upstream uses it, so whatever mirrors upstream
/// must too; the grain's clumps mirror darktable's recipe instead.
pub fn gaussian_blur_channel_exact(data: &[Scalar], w: u32, h: u32, sigma: f32) -> Vec<Scalar> {
    if sigma < 3.0 {
        return gaussian_blur_channel(data, w, h, sigma);
    }
    let (wu, hu) = (w as usize, h as usize);
    assert_eq!(data.len(), wu * hu);
    let (steps, step_sigma) = exact_blur_steps(sigma as f64);
    let step_sigma = from_f64(step_sigma);
    let mut chan = data.to_vec();
    let mut tmp = vec![ZERO; wu * hu];
    for _ in 0..steps {
        fir_bank(&chan, &mut tmp, wu, hu, 1, &[step_sigma], Mix::One);
        std::mem::swap(&mut chan, &mut tmp);
    }
    chan
}

/// Python `_EXPONENTIAL_GAUSSIAN_FITS[3]`: amplitude, σ / decay.
const EXPONENTIAL_FIT: [(f64, f64); 3] = [(0.1633, 0.5360), (0.6496, 1.5236), (0.1870, 2.7684)];

/// The fit's sigmas and amplitudes for a decay length.
fn exponential_terms(decay_constant: f32) -> ([f32; 3], [Scalar; 3]) {
    let decay = decay_constant as f64;
    (
        EXPONENTIAL_FIT.map(|(_, ratio)| (ratio * decay) as f32),
        EXPONENTIAL_FIT.map(|(amp, _)| from_f64(amp)),
    )
}

/// Whether every sigma takes the FIR, so they can all share its pass.
fn all_small(sigmas: &[f32]) -> bool {
    sigmas.iter().all(|&s| s > 0.0 && is_small(from_f32(s)))
}

/// Sum-of-3-Gaussians approximation of an isotropic 2D exponential PSF
/// `exp(-r / decay) / (2π · decay²)`. Matches Python's
/// `fast_exponential_filter` with `n_gaussians=3` bit-for-bit (same
/// amplitudes and σ/λ ratios; relies on `gaussian_blur_channel`'s
/// FIR/IIR dispatch matching Python's). Used for the scatter-tail
/// component of halation.
pub fn exponential_filter_channel(
    data: &[Scalar],
    w: u32,
    h: u32,
    decay_constant: f32,
) -> Vec<Scalar> {
    let (sigmas, amps) = exponential_terms(decay_constant);
    let mut result = vec![ZERO; data.len()];
    if all_small(&sigmas) {
        let sigmas = sigmas.map(from_f32);
        fir_bank(data, &mut result, w as usize, h as usize, 1, &sigmas, Mix::Sum(amps));
        return result;
    }
    for (sigma, amp) in sigmas.into_iter().zip(amps) {
        let component = gaussian_blur_channel(data, w, h, sigma);
        result
            .par_chunks_mut(16_384)
            .zip(component.par_chunks(16_384))
            .for_each(|(r, v)| add_scaled(r, v, amp));
    }
    result
}

/// Halation's in-emulsion scatter of one plane: a Gaussian core and an
/// exponential tail, mixed by `tail_weight` into
/// `(1 - amount) · data + amount · scattered`.
pub fn scatter_channel(
    data: &[Scalar],
    w: u32,
    h: u32,
    core_sigma: f32,
    tail_decay: f32,
    tail_weight: Scalar,
    amount: Scalar,
) -> Vec<Scalar> {
    let (tail, amps) = exponential_terms(tail_decay);
    let sigmas = [core_sigma, tail[0], tail[1], tail[2]];
    let mix = Mix::Scatter { amps, tail_weight, amount };
    if all_small(&sigmas) {
        let mut out = vec![ZERO; data.len()];
        let sigmas = sigmas.map(from_f32);
        fir_bank(data, &mut out, w as usize, h as usize, 1, &sigmas, mix);
        return out;
    }
    let core = gaussian_blur_channel(data, w, h, core_sigma);
    let tail = exponential_filter_channel(data, w, h, tail_decay);
    let mut out = data.to_vec();
    out.par_chunks_mut(16_384)
        .zip(core.par_chunks(16_384))
        .zip(tail.par_chunks(16_384))
        .for_each(|((d, core), tail)| {
            for ((d, &core), &tail) in d.iter_mut().zip(core).zip(tail) {
                let scattered = (ONE - tail_weight) * core + tail_weight * tail;
                *d = (ONE - amount) * *d + amount * scattered;
            }
        });
    out
}

/// `plane = (plane + amount · Σ weight · blur(plane, σ)) / denom` over the
/// `(σ, weight)` pairs of `blurs`, as halation adds its bounces. The sum is
/// kept in the column blocks of the recursive filter, so its columns add
/// straight into it.
pub fn add_blurs_channel(
    plane: &mut [Scalar],
    w: u32,
    h: u32,
    blurs: &[(f32, Scalar)],
    amount: Scalar,
    denom: Scalar,
) {
    let (w, h) = (w as usize, h as usize);
    assert_eq!(plane.len(), w * h);
    if plane.is_empty() {
        return;
    }
    let mut sum = vec![ZERO; w.div_ceil(COLS) * COLS * h];
    let mut rows = Vec::new();
    for &(sigma, weight) in blurs {
        if sigma > 0.0 && !is_small(from_f32(sigma)) {
            let c = Iir::new(from_f32(sigma) as f64);
            rows.clear();
            rows.extend_from_slice(plane);
            iir_rows(&mut rows, w, c);
            sum.par_chunks_mut(COLS * h).enumerate().for_each_init(
                || vec![ZERO; COLS * h],
                |block, (b, sum)| {
                    for (line, row) in block.chunks_exact_mut(COLS).zip(rows.chunks_exact(w)) {
                        padded(&row[b * COLS..w.min((b + 1) * COLS)], line);
                    }
                    iir_block(block, c);
                    add_scaled(sum, block, weight);
                },
            );
        } else {
            let blurred = gaussian_blur_channel(plane, w as u32, h as u32, sigma);
            sum.par_chunks_mut(COLS * h).enumerate().for_each(|(b, sum)| {
                for (sum, row) in sum.chunks_exact_mut(COLS).zip(blurred.chunks_exact(w)) {
                    add_scaled(sum, &row[b * COLS..w.min((b + 1) * COLS)], weight);
                }
            });
        }
    }
    plane.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (b, row) in row.chunks_mut(COLS).enumerate() {
            let sum = &sum[(b * h + y) * COLS..][..row.len()];
            for (v, &s) in row.iter_mut().zip(sum) {
                *v = (*v + amount * s) / denom;
            }
        }
    });
}

/// Blur an RGB image, every channel with `sigma`.
pub fn gaussian_blur(img: &ImageBuf, sigma: f32) -> ImageBuf {
    if sigma <= 0.0 || img.data.is_empty() {
        return img.clone();
    }
    let mut out = ImageBuf::new(img.width, img.height);
    blur_rgb(img, from_f32(sigma), &mut out);
    out
}

/// [`gaussian_blur`] of an owned image. The recursive filter reuses its
/// allocation for the result.
pub fn gaussian_blur_owned(mut img: ImageBuf, sigma: f32) -> ImageBuf {
    if sigma <= 0.0 || img.data.is_empty() {
        return img;
    }
    let sigma = from_f32(sigma);
    if is_small(sigma) {
        let mut out = ImageBuf::new(img.width, img.height);
        blur_rgb(&img, sigma, &mut out);
        out
    } else {
        let mut planes = img.to_planes();
        iir_planes(&mut planes, img.width, img.height, sigma);
        img.set_planes(&planes);
        img
    }
}

fn blur_rgb(img: &ImageBuf, sigma: Scalar, out: &mut ImageBuf) {
    if is_small(sigma) {
        // The FIR takes the interleaved channels as they lie.
        let (w, h) = (img.width as usize, img.height as usize);
        fir_bank(&img.data, &mut out.data, w, h, 3, &[sigma], Mix::One);
    } else {
        let mut planes = img.to_planes();
        iir_planes(&mut planes, img.width, img.height, sigma);
        out.set_planes(&planes);
    }
}

fn iir_planes(planes: &mut [Vec<Scalar>; 3], w: u32, h: u32, sigma: Scalar) {
    planes
        .par_iter_mut()
        .for_each(|plane| iir_blur(plane, w as usize, h as usize, sigma));
}

/// `d += s · k`.
fn add_scaled(d: &mut [Scalar], s: &[Scalar], k: Scalar) {
    for (d, &s) in d.iter_mut().zip(s) {
        *d += s * k;
    }
}

// ── FIR ──

/// One truncated kernel.
struct Kernel {
    taps: Vec<Scalar>,
    /// Where each tap reads along a row.
    steps: Vec<usize>,
}

impl Kernel {
    fn new(sigma: Scalar, channels: usize) -> Self {
        // Python `_gaussian_kernel_1d`: `radius = int(truncate * sigma + 0.5)`
        // with `truncate=3.0`, not `ceil`, which biases the radius up by 1
        // when `truncate·sigma` lands at a half-integer.
        let radius = (from_f64(3.0) * sigma + from_f64(0.5)) as usize;
        let taps = make_gaussian_kernel(sigma, radius);
        let steps = (0..taps.len()).map(|i| i * channels).collect();
        Kernel { taps, steps }
    }
}

/// What the FIR makes of a row's blurred versions.
#[derive(Clone, Copy)]
enum Mix {
    /// The one blur.
    One,
    /// The three blurs, weighted.
    Sum([Scalar; 3]),
    /// [`scatter_channel`]: the core blur, then the tail's three.
    Scatter { amps: [Scalar; 3], tail_weight: Scalar, amount: Scalar },
}

/// FIR blurs of the same rows, one per sigma, in one pass over them, combined
/// by `mix` into `dst`. `src` is `h` rows of `w` pixels of `channels`
/// interleaved values. Borders reflect with the edge sample repeated, as in
/// Python's `_fir_2d_fused`.
fn fir_bank(src: &[Scalar], dst: &mut [Scalar], w: usize, h: usize, channels: usize, sigmas: &[Scalar], mix: Mix) {
    let line = w * channels;
    assert!(src.len() == line * h && dst.len() == src.len());
    if src.is_empty() {
        return;
    }
    let bank: Vec<Kernel> = sigmas.iter().map(|&s| Kernel::new(s, channels)).collect();
    // A band filters the `radius` rows around it again, so it is several times
    // that high; a single thread takes the whole image at once.
    let reach = bank.iter().map(|k| k.taps.len() / 2).max().unwrap_or(0);
    let band = if rayon::current_num_threads() == 1 { h } else { BAND.max(8 * reach) };
    dst.par_chunks_mut(line * band)
        .enumerate()
        .for_each(|(n, out)| fir_band(src, out, line, channels, n * band, &bank, mix));
}

simd_kernel!(fn fir_band(src: &[Scalar], out: &mut [Scalar], line: usize, channels: usize, y0: usize, bank: &[Kernel], mix: Mix) = fir_band_body);

/// The rows `y0..` of the output that `out` holds.
#[inline(always)]
fn fir_band_body<M: Madd>(src: &[Scalar], out: &mut [Scalar], line: usize, channels: usize, y0: usize, bank: &[Kernel], mix: Mix) {
    let h = src.len() / line;
    let input = |v: isize| &src[reflect_index(v, h) * line..][..line];
    // Each kernel has a ring of row-filtered lines, one per tap: image row
    // `v - radius` sits in slot `v % len`.
    let slots: usize = bank.iter().map(|k| k.taps.len()).sum();
    let mut ring = vec![ZERO; slots * line];
    let mut at = 0;
    for k in bank {
        let len = k.taps.len();
        for v in y0..y0 + len - 1 {
            let slot = &mut ring[(at + v % len) * line..][..line];
            fir_row(input(v as isize - (len / 2) as isize), slot, k, channels);
        }
        at += len;
    }
    let single = matches!(mix, Mix::One);
    let mut blurred = vec![ZERO; if single { 0 } else { bank.len() * line }];
    let mut offsets = Vec::new();
    for (j, out) in out.chunks_exact_mut(line).enumerate() {
        let y = y0 + j;
        let mut at = 0;
        for (i, k) in bank.iter().enumerate() {
            let len = k.taps.len();
            let newest = &mut ring[(at + (y + len - 1) % len) * line..][..line];
            fir_row(input((y + len / 2) as isize), newest, k, channels);
            offsets.clear();
            offsets.extend((0..len).map(|t| (at + (y + t) % len) * line));
            let to = if single { &mut *out } else { &mut blurred[i * line..][..line] };
            weighted_sum(&ring, &offsets, &k.taps, to);
            at += len;
        }
        match mix {
            Mix::One => {}
            Mix::Sum(amps) => {
                let (p0, rest) = blurred.split_at(line);
                let (p1, p2) = rest.split_at(line);
                let (p0, p1, p2) = (&p0[..out.len()], &p1[..out.len()], &p2[..out.len()]);
                for (x, out) in out.iter_mut().enumerate() {
                    *out = ZERO + amps[0] * p0[x] + amps[1] * p1[x] + amps[2] * p2[x];
                }
            }
            Mix::Scatter { amps, tail_weight, amount } => {
                let (core, rest) = blurred.split_at(line);
                let (p0, rest) = rest.split_at(line);
                let (p1, p2) = rest.split_at(line);
                let (core, p0, p1, p2) = (&core[..out.len()], &p0[..out.len()], &p1[..out.len()], &p2[..out.len()]);
                let row = &src[y * line..][..out.len()];
                for (x, out) in out.iter_mut().enumerate() {
                    let tail = ZERO + amps[0] * p0[x] + amps[1] * p1[x] + amps[2] * p2[x];
                    let scattered = (ONE - tail_weight) * core[x] + tail_weight * tail;
                    *out = (ONE - amount) * row[x] + amount * scattered;
                }
            }
        }
    }
}

/// One row of interleaved channels through the kernel.
#[inline(always)]
fn fir_row(src: &[Scalar], dst: &mut [Scalar], k: &Kernel, channels: usize) {
    let n = src.len();
    let w = n / channels;
    let radius = k.taps.len() / 2;
    let reach = radius * channels;
    let lo = reach.min(n);
    let hi = if n > 2 * reach { n - reach } else { lo };
    // Only the outer `radius` pixels on each side read past the border.
    for x in (0..lo).chain(hi..n) {
        let (px, c) = (x / channels, x % channels);
        let mut sum = ZERO;
        for (i, &kv) in k.taps.iter().enumerate() {
            sum += src[reflect_index(px as isize + i as isize - radius as isize, w) * channels + c] * kv;
        }
        dst[x] = sum;
    }
    if hi > lo {
        weighted_sum(src, &k.steps, &k.taps, &mut dst[lo..hi]);
    }
}

/// `dst[x] = 0 + Σ src[offsets[i] + x] · taps[i]`, in tap order.
#[inline(always)]
fn weighted_sum(src: &[Scalar], offsets: &[usize], taps: &[Scalar], dst: &mut [Scalar]) {
    let mut chunks = dst.chunks_exact_mut(CHUNK);
    let mut x = 0;
    for dst in &mut chunks {
        let mut acc = [ZERO; CHUNK];
        for (&at, &k) in offsets.iter().zip(taps) {
            let s: &[Scalar; CHUNK] = src[at + x..][..CHUNK].try_into().unwrap();
            for i in 0..CHUNK {
                acc[i] += s[i] * k;
            }
        }
        dst.copy_from_slice(&acc);
        x += CHUNK;
    }
    for dst in chunks.into_remainder() {
        let mut sum = ZERO;
        for (&at, &k) in offsets.iter().zip(taps) {
            sum += src[at + x] * k;
        }
        *dst = sum;
        x += 1;
    }
}

/// Python `_reflect` in `fast_gaussian_filter.py`, i.e. scipy.ndimage
/// `mode='reflect'` (numpy `symmetric`): `d c b a | a b c d | d c b a`, the
/// edge sample repeated. The pattern has period `2n`, so a kernel wider than
/// the image keeps folding back and forth across it.
#[inline]
fn reflect_index(i: isize, n: usize) -> usize {
    let n = n as isize;
    let i = i.rem_euclid(2 * n);
    (if i < n { i } else { 2 * n - 1 - i }) as usize
}

// ── Recursive filter ──

/// Young-van Vliet coefficients.
///
/// Reference: I.T. Young, L.J. van Vliet, "Recursive implementation of the
/// Gaussian filter", Signal Processing 44 (1995) 139-151.
///
/// Coefficients AND recurrence state stay in f64 even for f32 pixels. The
/// poles approach 1 at large sigma: cancellation in 1-b1-b2-b3 and accumulated
/// f32 roundoff bias even a constant image (notably the wide DIR tail).
/// Different native/WASM libm rounding then amplified into visible
/// differences. Pixel buffers remain in Scalar precision.
#[derive(Clone, Copy)]
struct Iir {
    a: f64,
    b1: f64,
    b2: f64,
    b3: f64,
}

impl Iir {
    fn new(sigma: f64) -> Self {
        let q = if sigma >= 2.5 {
            0.98711 * sigma - 0.96330
        } else {
            3.97156 - 4.14554 * (1.0 - 0.26891 * sigma).sqrt()
        };
        let q2 = q * q;
        let q3 = q2 * q;
        let b0 = 1.57825 + 2.44413 * q + 1.4281 * q2 + 0.422205 * q3;
        let b1 = (2.44413 * q + 2.85619 * q2 + 1.26661 * q3) / b0;
        let b2 = -(1.4281 * q2 + 1.26661 * q3) / b0;
        let b3 = (0.422205 * q3) / b0;
        Iir { a: 1.0 - b1 - b2 - b3, b1, b2, b3 }
    }

    #[inline(always)]
    fn step(self, x: f64, w1: f64, w2: f64, w3: f64) -> f64 {
        self.a * x + self.b1 * w1 + self.b2 * w2 + self.b3 * w3
    }
}

/// The recursive blur of a plane in place: rows, then columns.
///
/// Python parity (`_iir_horizontal` in `fast_gaussian_filter.py`): a forward
/// and a backward pass, each over every index, its three past values starting
/// at the pass's first sample (sample-replication border), not at zero.
fn iir_blur(plane: &mut [Scalar], w: usize, h: usize, sigma: Scalar) {
    let c = Iir::new(sigma as f64);
    iir_rows(plane, w, c);
    iir_columns(plane, w, h, c);
}

fn iir_rows(plane: &mut [Scalar], w: usize, c: Iir) {
    plane.par_chunks_mut(w * ROWS).for_each(|rows| iir_row_group(rows, w, c));
}

simd_kernel!(fn iir_row_group(rows: &mut [Scalar], w: usize, c: Iir) = iir_row_group_body);

#[inline(always)]
fn iir_row_group_body<M: Madd>(rows: &mut [Scalar], w: usize, c: Iir) {
    if rows.len() == w * ROWS {
        iir_lines::<ROWS>(rows, w, c);
    } else {
        for row in rows.chunks_exact_mut(w) {
            iir_lines::<1>(row, w, c);
        }
    }
}

/// `N` rows of `w` values side by side.
#[inline(always)]
fn iir_lines<const N: usize>(rows: &mut [Scalar], w: usize, c: Iir) {
    let mut chunks = rows.chunks_exact_mut(w);
    let rows: [&mut [Scalar]; N] = std::array::from_fn(|_| chunks.next().unwrap());
    for backward in [false, true] {
        let first = if backward { w - 1 } else { 0 };
        let mut w1 = [0.0f64; N];
        for r in 0..N {
            w1[r] = rows[r][first] as f64;
        }
        let (mut w2, mut w3) = (w1, w1);
        for i in 0..w {
            let j = if backward { w - 1 - i } else { i };
            let mut v = [0.0f64; N];
            for r in 0..N {
                v[r] = c.step(rows[r][j] as f64, w1[r], w2[r], w3[r]);
            }
            for r in 0..N {
                rows[r][j] = from_f64(v[r]);
            }
            (w3, w2, w1) = (w2, w1, v);
        }
    }
}

/// Columns don't depend on each other: blocks of [`COLS`] of them are copied
/// into contiguous lines, filtered and copied back.
fn iir_columns(plane: &mut [Scalar], w: usize, h: usize, c: Iir) {
    let mut blocks: Vec<Vec<&mut [Scalar]>> = (0..w.div_ceil(COLS)).map(|_| Vec::with_capacity(h)).collect();
    for row in plane.chunks_exact_mut(w) {
        for (block, segment) in blocks.iter_mut().zip(row.chunks_mut(COLS)) {
            block.push(segment);
        }
    }
    blocks.into_par_iter().for_each_init(
        || vec![ZERO; COLS * h],
        |block, mut segments| {
            for (line, segment) in block.chunks_exact_mut(COLS).zip(&segments) {
                padded(segment, line);
            }
            iir_block(block, c);
            for (line, segment) in block.chunks_exact(COLS).zip(&mut segments) {
                segment.copy_from_slice(&line[..segment.len()]);
            }
        },
    );
}

/// A row of a block: the image's columns, the last one repeated past them.
fn padded(src: &[Scalar], line: &mut [Scalar]) {
    line[..src.len()].copy_from_slice(src);
    line[src.len()..].fill(src[src.len() - 1]);
}

simd_kernel!(fn iir_block(block: &mut [Scalar], c: Iir) = iir_block_body);

/// Both passes down a block of lines [`COLS`] wide.
#[inline(always)]
fn iir_block_body<M: Madd>(block: &mut [Scalar], c: Iir) {
    let h = block.len() / COLS;
    for x in (0..COLS).step_by(LANES) {
        for backward in [false, true] {
            let first = if backward { h - 1 } else { 0 };
            let mut w1 = [0.0f64; LANES];
            for l in 0..LANES {
                w1[l] = block[first * COLS + x + l] as f64;
            }
            let (mut w2, mut w3) = (w1, w1);
            for i in 0..h {
                let y = if backward { h - 1 - i } else { i };
                let line: &mut [Scalar; LANES] = (&mut block[y * COLS + x..][..LANES]).try_into().unwrap();
                let mut v = [0.0f64; LANES];
                for l in 0..LANES {
                    v[l] = c.step(line[l] as f64, w1[l], w2[l], w3[l]);
                    line[l] = from_f64(v[l]);
                }
                (w3, w2, w1) = (w2, w1, v);
            }
        }
    }
}

/// Create normalized Gaussian kernel of given radius.
fn make_gaussian_kernel(sigma: Scalar, radius: usize) -> Vec<Scalar> {
    let size = 2 * radius + 1;
    let mut kernel = Vec::with_capacity(size);
    let s2 = from_f64(2.0) * sigma * sigma;

    for i in 0..size {
        let x = from_f64(i as f64) - from_f64(radius as f64);
        kernel.push((-x * x / s2).exp());
    }

    let sum: Scalar = kernel.iter().sum();
    for v in &mut kernel {
        *v /= sum;
    }
    kernel
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::Unfused;

    #[test]
    fn test_gaussian_kernel_normalized() {
        let k = make_gaussian_kernel(from_f64(1.0), 3);
        let sum: Scalar = k.iter().sum();
        assert!((sum - from_f64(1.0)).abs() < from_f64(1e-6));
    }

    /// numpy `np.pad(np.arange(4), 9, mode='symmetric')`, which Python's
    /// `_reflect` reproduces (scipy `mode='reflect'`).
    #[test]
    fn reflect_index_matches_numpy_symmetric() {
        let expected = [
            0, 0, 1, 2, 3, 3, 2, 1, 0, 0, 1, 2, 3, 3, 2, 1, 0, 0, 1, 2, 3, 3,
        ];
        let got: Vec<usize> = (-9..13).map(|i| reflect_index(i, 4)).collect();
        assert_eq!(got, expected);
        assert!((-5..6).all(|i| reflect_index(i, 1) == 0));
    }

    /// The textbook order of the arithmetic: one line at a time.
    fn blur_line(src: &[Scalar], sigma: Scalar) -> Vec<Scalar> {
        let n = src.len();
        if is_small(sigma) {
            let radius = (from_f64(3.0) * sigma + from_f64(0.5)) as usize;
            let kernel = make_gaussian_kernel(sigma, radius);
            return (0..n)
                .map(|x| {
                    let mut sum = ZERO;
                    for (i, &k) in kernel.iter().enumerate() {
                        sum += src[reflect_index(x as isize + i as isize - radius as isize, n)] * k;
                    }
                    sum
                })
                .collect();
        }
        let c = Iir::new(sigma as f64);
        let mut out = src.to_vec();
        for backward in [false, true] {
            let mut order: Vec<usize> = (0..n).collect();
            if backward {
                order.reverse();
            }
            let mut w = [out[order[0]] as f64; 3];
            for j in order {
                let v = c.step(out[j] as f64, w[0], w[1], w[2]);
                out[j] = from_f64(v);
                w = [v, w[0], w[1]];
            }
        }
        out
    }

    fn blur_plane(src: &[Scalar], w: usize, h: usize, sigma: f32) -> Vec<Scalar> {
        if sigma <= 0.0 {
            return src.to_vec();
        }
        let sigma = from_f32(sigma);
        let rows: Vec<Scalar> = src.chunks_exact(w).flat_map(|r| blur_line(r, sigma)).collect();
        let mut out = vec![ZERO; w * h];
        for x in 0..w {
            let column: Vec<Scalar> = (0..h).map(|y| rows[y * w + x]).collect();
            for (y, v) in blur_line(&column, sigma).into_iter().enumerate() {
                out[y * w + x] = v;
            }
        }
        out
    }

    /// Noise with a few bright, negative, infinite and NaN values.
    fn plane(n: usize, dirty: bool) -> Vec<Scalar> {
        let mut data: Vec<Scalar> = (0..n).map(|i| from_f64(((i * 7919 + i / 13 * 31) % 997) as f64 / 700.0)).collect();
        if dirty {
            for (i, v) in [(1, -0.5), (3, 40.0), (8, -0.0), (n / 2, f64::INFINITY), (n / 3, f64::NAN)] {
                data[i % n] = from_f64(v);
            }
        }
        data
    }

    fn assert_bits(got: &[Scalar], want: &[Scalar], what: &str) {
        assert_eq!(got.len(), want.len(), "{what}");
        for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
            assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()), "{what} at {i}: {a} vs {b}");
        }
    }

    const SIZES: [(usize, usize); 7] = [(1, 1), (1, 70), (70, 1), (5, 3), (17, 400), (131, 9), (200, 137)];

    #[test]
    fn blurs_match_the_arithmetic_line_by_line() {
        for (w, h) in SIZES {
            for dirty in [false, true] {
                let src = plane(w * h, dirty);
                for sigma in [0.0, 1e-6, 0.3, 1.5, 2.9, 3.0, 7.25, 60.0, 400.0] {
                    let what = format!("{w}x{h} σ {sigma} dirty {dirty}");
                    let want = blur_plane(&src, w, h, sigma);
                    assert_bits(&gaussian_blur_channel(&src, w as u32, h as u32, sigma), &want, &what);
                    let rgb = ImageBuf::from_data(w as u32, h as u32, src.iter().flat_map(|&v| [v, v, v]).collect());
                    for out in [gaussian_blur(&rgb, sigma), gaussian_blur_owned(rgb.clone(), sigma)] {
                        for c in 0..3 {
                            assert_bits(&out.extract_channel(c), &want, &what);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn wide_fir_steps_match() {
        for (w, h) in [(5, 3), (17, 400), (200, 137)] {
            let src = plane(w * h, false);
            for sigma in [5.0f32, 40.0] {
                let (steps, step) = exact_blur_steps(sigma as f64);
                let radius = (3.0 * step + 0.5) as usize;
                let kernel = make_gaussian_kernel(from_f64(step), radius);
                let line = |src: Vec<Scalar>| -> Vec<Scalar> {
                    let n = src.len();
                    (0..n)
                        .map(|x| {
                            let mut sum = ZERO;
                            for (i, &k) in kernel.iter().enumerate() {
                                sum += src[reflect_index(x as isize + i as isize - radius as isize, n)] * k;
                            }
                            sum
                        })
                        .collect()
                };
                let mut want = src.clone();
                for _ in 0..steps {
                    let rows: Vec<Scalar> = want.chunks_exact(w).flat_map(|r| line(r.to_vec())).collect();
                    for x in 0..w {
                        for (y, v) in line((0..h).map(|y| rows[y * w + x]).collect()).into_iter().enumerate() {
                            want[y * w + x] = v;
                        }
                    }
                }
                let got = gaussian_blur_channel_exact(&src, w as u32, h as u32, sigma);
                assert_bits(&got, &want, &format!("{w}x{h} σ {sigma}"));
            }
        }
    }

    #[test]
    fn fused_sums_match_separate_blurs() {
        for (w, h) in SIZES {
            for dirty in [false, true] {
                let src = plane(w * h, dirty);
                let (wu, hu) = (w as u32, h as u32);
                // Below, across and above the FIR's range.
                for decay in [0.0f32, 0.2, 1.0, 1.5, 30.0] {
                    let (sigmas, amps) = exponential_terms(decay);
                    let parts = sigmas.map(|s| blur_plane(&src, w, h, s));
                    let tail: Vec<Scalar> = (0..w * h)
                        .map(|i| ZERO + amps[0] * parts[0][i] + amps[1] * parts[1][i] + amps[2] * parts[2][i])
                        .collect();
                    let what = format!("{w}x{h} decay {decay} dirty {dirty}");
                    assert_bits(&exponential_filter_channel(&src, wu, hu, decay), &tail, &what);

                    let core = blur_plane(&src, w, h, 0.7);
                    let (wt, amount) = (from_f64(0.78), from_f64(0.9));
                    let want: Vec<Scalar> = (0..w * h)
                        .map(|i| (ONE - amount) * src[i] + amount * ((ONE - wt) * core[i] + wt * tail[i]))
                        .collect();
                    assert_bits(&scatter_channel(&src, wu, hu, 0.7, decay, wt, amount), &want, &what);
                }
            }
        }
    }

    #[test]
    fn added_blurs_match_separate_blurs() {
        for (w, h) in SIZES {
            for dirty in [false, true] {
                let src = plane(w * h, dirty);
                let blurs = [(1.4f32, from_f64(0.57)), (11.0, from_f64(0.29)), (19.0, from_f64(0.14))];
                let mut sum = vec![ZERO; w * h];
                for (sigma, weight) in blurs {
                    add_scaled(&mut sum, &blur_plane(&src, w, h, sigma), weight);
                }
                let (amount, denom) = (from_f64(0.015), from_f64(1.015));
                let want: Vec<Scalar> = src.iter().zip(&sum).map(|(&v, &s)| (v + amount * s) / denom).collect();
                let mut got = src.clone();
                add_blurs_channel(&mut got, w as u32, h as u32, &blurs, amount, denom);
                assert_bits(&got, &want, &format!("{w}x{h} dirty {dirty}"));
            }
        }
    }

    /// The kernels without fused multiply-add, which x86-64 before AVX2 and
    /// WebAssembly run, give the same bits: none of them fuses.
    #[test]
    fn unfused_kernels_match() {
        let (w, h) = (97, 41);
        let src = plane(w * h, true);
        let c = Iir::new(7.0);
        let mut got = src.clone();
        for rows in got.chunks_mut(w * ROWS) {
            iir_row_group_body::<Unfused>(rows, w, c);
        }
        let mut want = src.clone();
        iir_rows(&mut want, w, c);
        assert_bits(&got, &want, "rows");

        let mut got = src[..COLS * 9].to_vec();
        let mut want = got.clone();
        iir_block_body::<Unfused>(&mut got, c);
        iir_block(&mut want, c);
        assert_bits(&got, &want, "columns");

        let bank = [Kernel::new(from_f64(2.0), 1)];
        let mut got = vec![ZERO; w * h];
        fir_band_body::<Unfused>(&src, &mut got, w, 1, 0, &bank, Mix::One);
        assert_bits(&got, &blur_plane(&src, w, h, 2.0), "FIR");
    }
    #[test]
    fn wide_iir_preserves_dc_gain() {
        for sigma in [3.0, 10.0, 30.0, 60.0] {
            let input = vec![from_f64(0.42); 97 * 61];
            let out = gaussian_blur_channel(&input, 97, 61, sigma);
            let worst = out.iter().map(|&x| (x as f64 - input[0] as f64).abs()).fold(0.0, f64::max);
            assert!(worst < 1e-7, "sigma {sigma}: DC error {worst}");
        }
    }

    #[test]
    fn test_gaussian_blur_identity_zero_sigma() {
        let img = ImageBuf::from_data(4, 4, vec![from_f64(0.5); 4 * 4 * 3]);
        let out = gaussian_blur(&img, 0.0);
        assert_eq!(img.data, out.data);
    }

    #[test]
    fn test_gaussian_blur_uniform_image() {
        // Blurring a uniform image should return the same image
        let img = ImageBuf::from_data(8, 8, vec![from_f64(0.42); 8 * 8 * 3]);
        let out = gaussian_blur(&img, 2.0);
        for (a, b) in img.data.iter().zip(out.data.iter()) {
            assert!((a - b).abs() < from_f64(1e-4), "expected {a}, got {b}");
        }
    }
}
