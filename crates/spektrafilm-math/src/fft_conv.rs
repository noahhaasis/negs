//! FFT-based 2D convolution with numpy-`reflect` boundaries.
//!
//! Reproduces the boundary math the Python diffusion filter relies on:
//!
//! ```text
//! padded = np.pad(channel, r, mode='reflect')          # r = (k - 1) / 2
//! full   = fftconvolve(padded, psf, mode='same')        # central (h+2r)
//! out    = full[r : r+h]                                 # crop the pad back off
//! ```
//!
//! The result is the exact discrete convolution scipy computes (the only
//! divergence from scipy is FFT round-off, ~1e-12 relative in f64).
//!
//! The PSF must be even in both axes, as the diffusion filter's is. Centred on
//! the origin, its transform is then real and even, and a circular convolution
//! of `h+2r` by `w+2r` already keeps the wrapped part out of the window. The
//! image is real, so only half its spectrum is kept. [`LANES`] transforms run
//! side by side, which lets the butterflies use SIMD and the column pass read
//! the spectrum without transposing it.
//!
//! The caller is expected to clamp the kernel radius so `r < min(h, w)`
//! (the diffusion filter caps it at `min(dim)/2 - 1`); single-bounce
//! reflect padding then always has enough samples to mirror.

// `simd_kernel!` picks each body by its `Madd`, which bodies that never fuse
// leave unused.
#![allow(clippy::extra_unused_type_parameters)]

use crate::simd::Madd;
use crate::simd_kernel;
use rayon::prelude::*;

/// Transforms one batch runs side by side.
const LANES: usize = 8;
/// Element `k` of [`LANES`] sequences.
type Lane = [f64; LANES];
/// Real rows one task transforms: two per complex lane.
const BATCH: usize = 2 * LANES;

/// The transform sizes of one convolution.
#[derive(Clone, Copy)]
struct Grid {
    h: usize,
    w: usize,
    r: usize,
    fh: usize,
    /// Even, so the half spectrum has a Nyquist column.
    fw: usize,
    /// Columns of the half spectrum.
    nc: usize,
}

impl Grid {
    /// `None` if the sizes overflow.
    fn new(h: usize, w: usize, r: usize) -> Option<Self> {
        let pad = r.checked_mul(2)?;
        let fh = next_fast_len(h.checked_add(pad)?);
        let mut fw = next_fast_len(w.checked_add(pad)?);
        while !fw.is_multiple_of(2) {
            fw = next_fast_len(fw + 1);
        }
        Some(Grid { h, w, r, fh, fw, nc: fw / 2 + 1 })
    }
}

/// Bytes in the largest buffer of a convolution, the padded image's half
/// spectrum, without allocating the image or kernel. The spectrum's columns
/// and the PSF's are allocated beside it, together about as large again.
pub fn reflect_fft_buffer_bytes(h: usize, w: usize, radius: usize) -> u64 {
    let Some(g) = Grid::new(h, w, radius) else { return u64::MAX };
    ((h + 2 * radius) as u64)
        .saturating_mul(g.nc as u64)
        .saturating_mul(2 * std::mem::size_of::<f64>() as u64)
}

/// Convolve one `h×w` f64 image channel (row-major) with an odd `k×k` PSF
/// (row-major) that is even in both axes, using numpy-`reflect` boundary
/// handling. Returns `h×w`.
pub fn convolve2d_reflect(channel: &[f64], h: usize, w: usize, psf: &[f64], k: usize) -> Vec<f64> {
    assert_eq!(psf.len(), k * k, "psf size mismatch");
    assert!(k % 2 == 1, "kernel side must be odd");
    let r = (k - 1) / 2;
    let mut quadrant = Vec::with_capacity((r + 1) * (r + 1));
    for y in 0..=r {
        for x in 0..=r {
            let v = psf[(r + y) * k + r + x];
            for mirrored in [psf[(r - y) * k + r + x], psf[(r + y) * k + r - x]] {
                assert_eq!(v.to_bits(), mirrored.to_bits(), "psf is not even at ({x}, {y})");
            }
            quadrant.push(v);
        }
    }
    convolve2d_reflect_quadrant(channel, h, w, &quadrant, r)
}

/// [`convolve2d_reflect`] of the PSF's `(r+1)×(r+1)` quadrant from its centre
/// (row-major, offsets `0..=r`), which is all of an even one.
pub fn convolve2d_reflect_quadrant(channel: &[f64], h: usize, w: usize, quadrant: &[f64], r: usize) -> Vec<f64> {
    assert_eq!(channel.len(), h * w, "channel size mismatch");
    assert_eq!(quadrant.len(), (r + 1) * (r + 1), "psf size mismatch");
    assert!(
        r < h && r < w,
        "radius {r} too large for {h}x{w} (reflect needs r < dim)"
    );
    // A NaN or infinity spreads through both transforms to every output.
    if !channel.par_iter().with_min_len(16_384).all(|v| v.is_finite()) {
        return vec![f64::NAN; h * w];
    }
    let g = Grid::new(h, w, r).expect("image too large to transform");
    let rows = Fft::new(g.fw);
    let columns = Fft::new(g.fh);
    let psf = psf_spectrum(g, &rows, &columns, quadrant);

    let mut spectrum = vec![0.0; (h + 2 * r) * g.nc * 2];
    image_rows(g, &rows, channel, &mut spectrum);
    let mut blocks = vec![0.0; g.nc.div_ceil(LANES) * h * LANES * 2];
    blocks
        .par_chunks_mut(h * LANES * 2)
        .enumerate()
        .for_each_init(
            || Work::new(g.fh),
            |work, (b, block)| convolve_columns(g, &columns, work, &spectrum, &psf, b, block),
        );
    drop(spectrum);
    let mut out = vec![0.0; h * w];
    output_rows(g, &rows, &blocks, &mut out);
    out
}

/// The PSF's spectrum for row frequencies `0..=fh/2`, stored by columns (`nc`
/// runs of `fh/2 + 1`). It is real and even.
fn psf_spectrum(g: Grid, frow: &Fft, fcol: &Fft, quadrant: &[f64]) -> Vec<f64> {
    let side = g.r + 1;
    let half = g.fh / 2 + 1;
    // Along the rows: each row is even, so its transform is real. Two rows
    // per lane, one in the real part and one in the imaginary part.
    let mut rows = vec![0.0; side * g.nc];
    rows.par_chunks_mut(BATCH * g.nc).enumerate().for_each_init(
        || Work::new(g.fw),
        |work, (n, out)| {
            work.clear();
            for (j, row) in quadrant.chunks_exact(side).skip(n * BATCH).take(out.len() / g.nc).enumerate() {
                work.set_even(j, row);
            }
            work.forward(frow);
            for (j, out) in out.chunks_exact_mut(g.nc).enumerate() {
                work.get(j, out);
            }
        },
    );
    // Down the columns, the same way.
    let mut out = vec![0.0; g.nc * half];
    out.par_chunks_mut(BATCH * half).enumerate().for_each_init(
        || (Work::new(g.fh), vec![0.0; side]),
        |(work, column), (n, out)| {
            work.clear();
            for j in 0..out.len() / half {
                for (dy, v) in column.iter_mut().enumerate() {
                    *v = rows[dy * g.nc + n * BATCH + j];
                }
                work.set_even(j, column);
            }
            work.forward(fcol);
            for (j, out) in out.chunks_exact_mut(half).enumerate() {
                work.get(j, out);
            }
        },
    );
    out
}

/// numpy-`reflect` source index of padded index `p` of `n + 2r` (`r < n`):
/// the borders mirror across the edge samples without repeating them.
#[inline]
fn reflect_src(p: usize, r: usize, n: usize) -> usize {
    if p < r {
        r - p
    } else if p - r >= n {
        2 * (n - 1) - (p - r)
    } else {
        p - r
    }
}

/// Row transforms of the padded channel: `h + 2r` rows of `nc` complex values.
fn image_rows(g: Grid, fft: &Fft, channel: &[f64], out: &mut [f64]) {
    let stride = 2 * g.nc;
    out.par_chunks_mut(BATCH * stride).enumerate().for_each_init(
        || Work::new(g.fw),
        |work, (n, out)| {
            work.clear();
            let rows = out.len() / stride;
            for j in 0..rows {
                let y = reflect_src(n * BATCH + j, g.r, g.h);
                let line = &channel[y * g.w..][..g.w];
                let part = if j.is_multiple_of(2) { &mut work.re } else { &mut work.im };
                for (x, part) in part[..g.w + 2 * g.r].iter_mut().enumerate() {
                    part[j / 2] = line[reflect_src(x, g.r, g.w)];
                }
            }
            work.forward(fft);
            // Lane `l` holds rows `2l` and `2l + 1`: split their half spectra
            // apart again.
            for (l, pair) in out.chunks_mut(2 * stride).enumerate() {
                let (first, second) = pair.split_at_mut(stride);
                for (k, v) in first.chunks_exact_mut(2).enumerate() {
                    let m = if k == 0 { 0 } else { g.fw - k };
                    v[0] = 0.5 * (work.re[k][l] + work.re[m][l]);
                    v[1] = 0.5 * (work.im[k][l] - work.im[m][l]);
                }
                for (k, v) in second.chunks_exact_mut(2).enumerate() {
                    let m = if k == 0 { 0 } else { g.fw - k };
                    v[0] = 0.5 * (work.im[k][l] + work.im[m][l]);
                    v[1] = 0.5 * (work.re[m][l] - work.re[k][l]);
                }
            }
        },
    );
}

/// Columns `b·LANES ..` of the image spectrum: transform, multiply by the
/// PSF's, transform back, keep the image's own rows.
fn convolve_columns(g: Grid, fft: &Fft, work: &mut Work, spectrum: &[f64], psf: &[f64], b: usize, out: &mut [f64]) {
    let half = g.fh / 2 + 1;
    let first = b * LANES;
    let cols = LANES.min(g.nc - first);
    work.clear();
    for (y, row) in spectrum.chunks_exact(2 * g.nc).enumerate() {
        for (l, v) in row[2 * first..][..2 * cols].chunks_exact(2).enumerate() {
            work.re[y][l] = v[0];
            work.im[y][l] = v[1];
        }
    }
    work.forward(fft);
    for k in 0..g.fh {
        let e = if k < half { k } else { g.fh - k };
        for l in 0..cols {
            let p = psf[(first + l) * half + e];
            work.re[k][l] *= p;
            work.im[k][l] *= p;
        }
    }
    work.inverse(fft);
    for (y, out) in out.chunks_exact_mut(2 * LANES).enumerate() {
        for (l, out) in out.chunks_exact_mut(2).enumerate() {
            out[0] = work.re[y + g.r][l];
            out[1] = work.im[y + g.r][l];
        }
    }
}

/// The inverse row transforms of the column blocks: two output rows per lane.
fn output_rows(g: Grid, fft: &Fft, blocks: &[f64], out: &mut [f64]) {
    let norm = 1.0 / (g.fh * g.fw) as f64;
    let block = g.h * LANES * 2;
    out.par_chunks_mut(BATCH * g.w).enumerate().for_each_init(
        || Work::new(g.fw),
        |work, (n, out)| {
            work.clear();
            for j in 0..out.len() / g.w {
                let y = n * BATCH + j;
                let l = j / 2;
                for k in 0..g.nc {
                    let at = (k / LANES) * block + 2 * (y * LANES + k % LANES);
                    let (vr, vi) = (blocks[at], blocks[at + 1]);
                    let m = if k == 0 { 0 } else { g.fw - k };
                    let mirror = k != 0 && m != k;
                    // Z = A + i·B of the two rows' Hermitian spectra.
                    if j.is_multiple_of(2) {
                        work.re[k][l] += vr;
                        work.im[k][l] += vi;
                        if mirror {
                            work.re[m][l] += vr;
                            work.im[m][l] += -vi;
                        }
                    } else {
                        work.re[k][l] += -vi;
                        work.im[k][l] += vr;
                        if mirror {
                            work.re[m][l] += vi;
                            work.im[m][l] += vr;
                        }
                    }
                }
            }
            work.inverse(fft);
            for (j, out) in out.chunks_exact_mut(g.w).enumerate() {
                let part = if j.is_multiple_of(2) { &work.re } else { &work.im };
                for (out, v) in out.iter_mut().zip(&part[g.r..]) {
                    *out = v[j / 2] * norm;
                }
            }
        },
    );
}

/// Smallest integer `>= target` whose only prime factors are 2, 3 and 5, the
/// radices of [`Fft`]. Such sizes are dense, so the search terminates quickly.
fn next_fast_len(target: usize) -> usize {
    let mut n = target.max(1);
    loop {
        let mut m = n;
        for p in [2, 3, 5] {
            while m.is_multiple_of(p) {
                m /= p;
            }
        }
        if m == 1 {
            return n;
        }
        n += 1;
    }
}

/// A mixed-radix (4, 2, 3, 5) Stockham FFT on [`LANES`] split complex
/// sequences at once.
struct Fft {
    n: usize,
    radix: Vec<usize>,
    /// Per stage, for every `q`, the `radix - 1` twiddles `(cos, sin)`.
    twiddles: Vec<(f64, f64)>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let mut radix = Vec::new();
        let mut m = n;
        for p in [4, 2, 3, 5] {
            while m.is_multiple_of(p) {
                radix.push(p);
                m /= p;
            }
        }
        assert_eq!(m, 1, "length {n} has a factor above 5");
        let mut twiddles = Vec::new();
        let mut s = 1;
        for &p in &radix {
            for q in 0..n / (s * p) {
                for t in 1..p {
                    let angle = -2.0 * std::f64::consts::PI * ((q * t * s) % n) as f64 / n as f64;
                    twiddles.push((angle.cos(), angle.sin()));
                }
            }
            s *= p;
        }
        Fft { n, radix, twiddles }
    }
}

/// One task's buffers: the sequences in `(re, im)` and the FFT's scratch.
struct Work {
    re: Vec<Lane>,
    im: Vec<Lane>,
    scratch_re: Vec<Lane>,
    scratch_im: Vec<Lane>,
}

impl Work {
    fn new(n: usize) -> Self {
        let zero = || vec![[0.0; LANES]; n];
        Work { re: zero(), im: zero(), scratch_re: zero(), scratch_im: zero() }
    }

    fn clear(&mut self) {
        self.re.fill([0.0; LANES]);
        self.im.fill([0.0; LANES]);
    }

    /// Put real sequence `j` of a batch, mirrored about the origin.
    fn set_even(&mut self, j: usize, half: &[f64]) {
        let n = self.re.len();
        let part = if j.is_multiple_of(2) { &mut self.re } else { &mut self.im };
        for (d, &v) in half.iter().enumerate() {
            part[d][j / 2] = v;
            part[(n - d) % n][j / 2] = v;
        }
    }

    /// Take the first `out.len()` values of real sequence `j`.
    fn get(&self, j: usize, out: &mut [f64]) {
        let part = if j.is_multiple_of(2) { &self.re } else { &self.im };
        for (out, v) in out.iter_mut().zip(part) {
            *out = v[j / 2];
        }
    }

    /// Transform `re + i·im` in place.
    fn forward(&mut self, fft: &Fft) {
        if run(fft, &mut self.re, &mut self.im, &mut self.scratch_re, &mut self.scratch_im) {
            std::mem::swap(&mut self.re, &mut self.scratch_re);
            std::mem::swap(&mut self.im, &mut self.scratch_im);
        }
    }

    /// The unnormalised inverse, in place: the forward transform with the
    /// real and imaginary parts exchanged.
    fn inverse(&mut self, fft: &Fft) {
        if run(fft, &mut self.im, &mut self.re, &mut self.scratch_im, &mut self.scratch_re) {
            std::mem::swap(&mut self.re, &mut self.scratch_re);
            std::mem::swap(&mut self.im, &mut self.scratch_im);
        }
    }
}

simd_kernel!(
    /// The stages of the transform of `(ar, ai)`, which alternate with the
    /// scratch `(br, bi)`. Whether the result ended up in the scratch.
    fn run(fft: &Fft, ar: &mut [Lane], ai: &mut [Lane], br: &mut [Lane], bi: &mut [Lane]) -> bool = run_body
);

#[inline(always)]
fn run_body<M: Madd>(fft: &Fft, ar: &mut [Lane], ai: &mut [Lane], br: &mut [Lane], bi: &mut [Lane]) -> bool {
    let n = fft.n;
    assert!(ar.len() == n && ai.len() == n && br.len() == n && bi.len() == n);
    let (mut s, mut at, mut in_b) = (1, 0, false);
    for &p in &fft.radix {
        let m = n / (s * p);
        let tw = &fft.twiddles[at..at + m * (p - 1)];
        let (xr, xi, yr, yi) = if in_b {
            (&*br, &*bi, &mut *ar, &mut *ai)
        } else {
            (&*ar, &*ai, &mut *br, &mut *bi)
        };
        match p {
            2 => stage2(xr, xi, yr, yi, s, m, tw),
            3 => stage3(xr, xi, yr, yi, s, m, tw),
            4 => stage4(xr, xi, yr, yi, s, m, tw),
            _ => stage5(xr, xi, yr, yi, s, m, tw),
        }
        in_b = !in_b;
        at += m * (p - 1);
        s *= p;
    }
    in_b
}

#[inline(always)]
fn add(a: &Lane, b: &Lane) -> Lane {
    let mut out = *a;
    for l in 0..LANES {
        out[l] += b[l];
    }
    out
}

#[inline(always)]
fn sub(a: &Lane, b: &Lane) -> Lane {
    let mut out = *a;
    for l in 0..LANES {
        out[l] -= b[l];
    }
    out
}

#[inline(always)]
fn scale(a: &Lane, k: f64) -> Lane {
    let mut out = *a;
    for v in &mut out {
        *v *= k;
    }
    out
}

/// `(re + i·im)(wr + i·wi)` into `(yr, yi)`.
#[inline(always)]
fn rotate(re: &Lane, im: &Lane, (wr, wi): (f64, f64), yr: &mut Lane, yi: &mut Lane) {
    for l in 0..LANES {
        yr[l] = re[l] * wr - im[l] * wi;
        yi[l] = re[l] * wi + im[l] * wr;
    }
}

// Each stage runs `m` groups of `s` butterflies: inputs `m·s` apart, outputs
// `s` apart, output `t` turned by the group's twiddle `t - 1`.

#[inline(always)]
fn stage2(xr: &[Lane], xi: &[Lane], yr: &mut [Lane], yi: &mut [Lane], s: usize, m: usize, tw: &[(f64, f64)]) {
    for (q, w) in tw.chunks_exact(1).enumerate() {
        for i in 0..s {
            let (a, b) = (q * s + i, q * s + i + m * s);
            let y = 2 * q * s + i;
            yr[y] = add(&xr[a], &xr[b]);
            yi[y] = add(&xi[a], &xi[b]);
            rotate(&sub(&xr[a], &xr[b]), &sub(&xi[a], &xi[b]), w[0], &mut yr[y + s], &mut yi[y + s]);
        }
    }
}

#[inline(always)]
fn stage3(xr: &[Lane], xi: &[Lane], yr: &mut [Lane], yi: &mut [Lane], s: usize, m: usize, tw: &[(f64, f64)]) {
    const HALF_ROOT3: f64 = 0.866_025_403_784_438_6;
    let step = m * s;
    for (q, w) in tw.chunks_exact(2).enumerate() {
        for i in 0..s {
            let a = q * s + i;
            let y = 3 * q * s + i;
            let (ar0, ai0) = (&xr[a], &xi[a]);
            let tr = add(&xr[a + step], &xr[a + 2 * step]);
            let ti = add(&xi[a + step], &xi[a + 2 * step]);
            let mr = sub(ar0, &scale(&tr, 0.5));
            let mi = sub(ai0, &scale(&ti, 0.5));
            let nr = scale(&sub(&xr[a + step], &xr[a + 2 * step]), HALF_ROOT3);
            let ni = scale(&sub(&xi[a + step], &xi[a + 2 * step]), HALF_ROOT3);
            yr[y] = add(ar0, &tr);
            yi[y] = add(ai0, &ti);
            // m - i·n and m + i·n
            rotate(&add(&mr, &ni), &sub(&mi, &nr), w[0], &mut yr[y + s], &mut yi[y + s]);
            rotate(&sub(&mr, &ni), &add(&mi, &nr), w[1], &mut yr[y + 2 * s], &mut yi[y + 2 * s]);
        }
    }
}

#[inline(always)]
fn stage4(xr: &[Lane], xi: &[Lane], yr: &mut [Lane], yi: &mut [Lane], s: usize, m: usize, tw: &[(f64, f64)]) {
    let step = m * s;
    for (q, w) in tw.chunks_exact(3).enumerate() {
        for i in 0..s {
            let a = q * s + i;
            let y = 4 * q * s + i;
            let t0r = add(&xr[a], &xr[a + 2 * step]);
            let t0i = add(&xi[a], &xi[a + 2 * step]);
            let t1r = sub(&xr[a], &xr[a + 2 * step]);
            let t1i = sub(&xi[a], &xi[a + 2 * step]);
            let t2r = add(&xr[a + step], &xr[a + 3 * step]);
            let t2i = add(&xi[a + step], &xi[a + 3 * step]);
            // (a1 - a3) · (-i)
            let t3r = sub(&xi[a + step], &xi[a + 3 * step]);
            let t3i = sub(&xr[a + 3 * step], &xr[a + step]);
            yr[y] = add(&t0r, &t2r);
            yi[y] = add(&t0i, &t2i);
            rotate(&add(&t1r, &t3r), &add(&t1i, &t3i), w[0], &mut yr[y + s], &mut yi[y + s]);
            rotate(&sub(&t0r, &t2r), &sub(&t0i, &t2i), w[1], &mut yr[y + 2 * s], &mut yi[y + 2 * s]);
            rotate(&sub(&t1r, &t3r), &sub(&t1i, &t3i), w[2], &mut yr[y + 3 * s], &mut yi[y + 3 * s]);
        }
    }
}

#[inline(always)]
fn stage5(xr: &[Lane], xi: &[Lane], yr: &mut [Lane], yi: &mut [Lane], s: usize, m: usize, tw: &[(f64, f64)]) {
    const C1: f64 = 0.309_016_994_374_947_45;
    const C2: f64 = -0.809_016_994_374_947_5;
    const S1: f64 = 0.951_056_516_295_153_5;
    const S2: f64 = 0.587_785_252_292_473_1;
    let step = m * s;
    for (q, w) in tw.chunks_exact(4).enumerate() {
        for i in 0..s {
            let a = q * s + i;
            let y = 5 * q * s + i;
            let (ar0, ai0) = (&xr[a], &xi[a]);
            let t1r = add(&xr[a + step], &xr[a + 4 * step]);
            let t1i = add(&xi[a + step], &xi[a + 4 * step]);
            let t2r = add(&xr[a + 2 * step], &xr[a + 3 * step]);
            let t2i = add(&xi[a + 2 * step], &xi[a + 3 * step]);
            let t3r = sub(&xr[a + step], &xr[a + 4 * step]);
            let t3i = sub(&xi[a + step], &xi[a + 4 * step]);
            let t4r = sub(&xr[a + 2 * step], &xr[a + 3 * step]);
            let t4i = sub(&xi[a + 2 * step], &xi[a + 3 * step]);
            yr[y] = add(ar0, &add(&t1r, &t2r));
            yi[y] = add(ai0, &add(&t1i, &t2i));
            let m1r = add(ar0, &add(&scale(&t1r, C1), &scale(&t2r, C2)));
            let m1i = add(ai0, &add(&scale(&t1i, C1), &scale(&t2i, C2)));
            let m2r = add(ar0, &add(&scale(&t1r, C2), &scale(&t2r, C1)));
            let m2i = add(ai0, &add(&scale(&t1i, C2), &scale(&t2i, C1)));
            let n1r = add(&scale(&t3r, S1), &scale(&t4r, S2));
            let n1i = add(&scale(&t3i, S1), &scale(&t4i, S2));
            let n2r = sub(&scale(&t3r, S2), &scale(&t4r, S1));
            let n2i = sub(&scale(&t3i, S2), &scale(&t4i, S1));
            rotate(&add(&m1r, &n1i), &sub(&m1i, &n1r), w[0], &mut yr[y + s], &mut yi[y + s]);
            rotate(&add(&m2r, &n2i), &sub(&m2i, &n2r), w[1], &mut yr[y + 2 * s], &mut yi[y + 2 * s]);
            rotate(&sub(&m2r, &n2i), &add(&m2i, &n2r), w[2], &mut yr[y + 3 * s], &mut yi[y + 3 * s]);
            rotate(&sub(&m1r, &n1i), &add(&m1i, &n1r), w[3], &mut yr[y + 4 * s], &mut yi[y + 4 * s]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::Unfused;

    #[test]
    fn fuji_diffusion_buffer_exceeds_wasm_allocation_limit() {
        // The physical iPad reproduction: 26 MP, a PSF capped at half the
        // short side. The spectrum alone is more than the browser may ask
        // for, before the other buffers or the photograph are allocated.
        assert_eq!(reflect_fft_buffer_bytes(4160, 6240, 2079), 718_808_288);
        assert!(reflect_fft_buffer_bytes(1008, 1512, 503) < 512 * 1024 * 1024);
        assert_eq!(reflect_fft_buffer_bytes(usize::MAX, 6240, 2), u64::MAX);
    }

    /// Every radix, against the direct sum.
    #[test]
    fn fft_matches_the_dft() {
        for n in [1, 2, 3, 4, 5, 8, 12, 15, 16, 30, 45, 64, 100, 120] {
            let fft = Fft::new(n);
            let input = |k: usize, l: usize| (((k * 31 + l * 17) % 23) as f64 - 11.0, ((k * 13 + l * 7) % 19) as f64 - 9.0);
            for unfused in [false, true] {
                let mut work = Work::new(n);
                for k in 0..n {
                    for l in 0..LANES {
                        (work.re[k][l], work.im[k][l]) = input(k, l);
                    }
                }
                if !unfused {
                    work.forward(&fft);
                } else if run_body::<Unfused>(&fft, &mut work.re, &mut work.im, &mut work.scratch_re, &mut work.scratch_im) {
                    std::mem::swap(&mut work.re, &mut work.scratch_re);
                    std::mem::swap(&mut work.im, &mut work.scratch_im);
                }
                for k in 0..n {
                    for l in 0..LANES {
                        let (mut re, mut im) = (0.0, 0.0);
                        for j in 0..n {
                            let (a, b) = input(j, l);
                            let angle = -2.0 * std::f64::consts::PI * ((j * k) % n) as f64 / n as f64;
                            re += a * angle.cos() - b * angle.sin();
                            im += a * angle.sin() + b * angle.cos();
                        }
                        assert!((work.re[k][l] - re).abs() < 1e-9 && (work.im[k][l] - im).abs() < 1e-9, "n {n}, bin {k}");
                    }
                }
            }
        }
    }

    /// Direct (brute-force) reflect convolution: the exact discrete sum the
    /// FFT path computes — `out[i,j] = Σ psf[ki,kj]·channel[reflect(2r+i-ki),
    /// reflect(2r+j-kj)]`.
    fn brute(channel: &[f64], h: usize, w: usize, psf: &[f64], k: usize) -> Vec<f64> {
        let r = (k - 1) / 2;
        let mut out = vec![0.0; h * w];
        for i in 0..h {
            for j in 0..w {
                let mut acc = 0.0;
                for ki in 0..k {
                    let sr = reflect_src(2 * r + i - ki, r, h);
                    for kj in 0..k {
                        let sc = reflect_src(2 * r + j - kj, r, w);
                        acc += psf[ki * k + kj] * channel[sr * w + sc];
                    }
                }
                out[i * w + j] = acc;
            }
        }
        out
    }

    #[test]
    fn fft_matches_direct_reflect_conv() {
        for (h, w, r) in [(2usize, 2usize, 0usize), (7, 9, 2), (17, 40, 16), (33, 21, 10), (50, 3, 2)] {
            let k = 2 * r + 1;
            let channel: Vec<f64> = (0..h * w).map(|i| ((i * 37 % 13) as f64) - 6.0).collect();
            // Even in both axes, not circular.
            let psf: Vec<f64> = (0..k * k)
                .map(|i| {
                    let (x, y) = ((i % k).abs_diff(r), (i / k).abs_diff(r));
                    ((x * 7 + y * 3) % 11 + 1) as f64 * 0.013
                })
                .collect();
            let got = convolve2d_reflect(&channel, h, w, &psf, k);
            let want = brute(&channel, h, w, &psf, k);
            let max_abs = got
                .iter()
                .zip(&want)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f64, f64::max);
            assert!(max_abs < 1e-10, "{h}x{w} r {r}: {max_abs:e}");
        }
    }

    #[test]
    #[should_panic(expected = "psf is not even")]
    fn uneven_kernels_are_refused() {
        let psf: Vec<f64> = (0..9).map(|i| i as f64).collect();
        convolve2d_reflect(&[0.0; 16], 4, 4, &psf, 3);
    }

    #[test]
    fn non_finite_input_gives_nan_everywhere() {
        let mut channel = vec![1.0; 30];
        channel[7] = f64::INFINITY;
        let got = convolve2d_reflect(&channel, 5, 6, &[1.0], 1);
        assert!(got.iter().all(|v| v.is_nan()));
    }
}
