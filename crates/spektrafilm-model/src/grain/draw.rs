//! One sub-layer's compound Poisson-binomial draw, in the order of numpy's
//! stream: every Poisson count of the plane, then every binomial count.
//!
//! Each pixel takes as many uniforms as the ones before it left over, so the
//! walk along the stream is serial. It only decides how many a pixel takes; a
//! block at a time, the set-up runs before it and the values after it, in
//! loops the compiler and the CPU can overlap:
//!
//! - PTRS' squeeze accepts a pair without computing its count.
//! - BTPE's triangle accepts a pair without computing its floor.
//! - An inversion takes exactly one uniform unless its sum passes the bound
//!   `np + 10·sqrt(npq + 1)`. The mass past it is below 2e-6, so that needs
//!   a uniform within 2e-6 of 1: up to [`SURE`] the whole search runs later,
//!   several pixels side by side.

use rayon::prelude::*;
use spektrafilm_math::numpy_rng::{Btpe, DoubleStream, Ptrs, RandomDouble, rk_binomial_inversion, rk_poisson};
use spektrafilm_math::precision::{Scalar, from_f64, to_f64};
use spektrafilm_math::simd::Madd;

use super::{hash_uniform, poisson_icdf};

/// Pixels set up, walked and finished together.
const BLOCK: usize = 4096;
/// Above this uniform an inversion may draw again, so it is searched in
/// stream order.
const SURE: f64 = 0.99999;
/// Inversions searched side by side.
const LANES: usize = 8;

/// What one stream draws with.
#[derive(Clone, Copy)]
pub(super) struct Stream {
    pub density_max: f64,
    /// Grains per pixel; infinite when the channel's RMS granularity is 0.
    pub particles: f64,
    pub uniformity: f64,
    pub seed: u32,
    /// Share of pixels drawing from the uniform the channels share.
    pub coupling: f64,
    pub mask_key: u32,
    pub shared_key: u32,
}

impl Stream {
    /// Development probability and saturation at density `d`.
    #[inline(always)]
    fn probability(&self, d: Scalar) -> (f64, f64) {
        let p = (to_f64(d) / self.density_max).clamp(1e-6, 1.0 - 1e-6);
        (p, 1.0 - p * self.uniformity * (1.0 - 1e-6))
    }

    /// Whether pixel `index` takes the shared draw.
    #[inline(always)]
    fn coupled(&self, index: usize) -> bool {
        self.coupling > 0.0 && hash_uniform(index as u32, self.mask_key) < self.coupling
    }
}

/// A count held in the output plane between the two passes, so a stream needs
/// no plane of its own for them: the bits of an `f32`, the value of an `f64`.
trait Slot: Copy {
    fn hold(count: u64) -> Self;
    fn count(self) -> u32;
}

// Counts stay far below u32::MAX (λ is at most a few thousand) on any frame
// of more than a few pixels.
impl Slot for f32 {
    #[inline(always)]
    fn hold(count: u64) -> Self {
        f32::from_bits(count.min(u32::MAX as u64) as u32)
    }
    #[inline(always)]
    fn count(self) -> u32 {
        self.to_bits()
    }
}

impl Slot for f64 {
    #[inline(always)]
    fn hold(count: u64) -> Self {
        count.min(u32::MAX as u64) as f64
    }
    #[inline(always)]
    fn count(self) -> u32 {
        self as u32
    }
}

/// Draws the grain of one stream into `out`: `Poisson(N / sat)` sensitised
/// grains per pixel, each developed with probability `D / Dmax`, scaled back
/// by the grain's optical density and the saturation factor. `density` is the
/// sub-layer's absolute (floor-inclusive) density at a pixel.
///
/// One stream runs on one thread: handing parts of it to the pool made it
/// slower whenever the cores were busy, as the other streams keep them.
pub(super) fn draw(s: &Stream, density: impl Fn(usize) -> Scalar + Sync, out: &mut [Scalar]) {
    if !(s.particles.is_finite() && s.particles > 0.0) {
        // RMS granularity 0: infinitely many grains develop the mean exactly.
        out.par_iter_mut().enumerate().for_each(|(i, d)| *d = from_f64(s.probability(density(i)).0 * s.density_max));
        return;
    }
    let mut rng = DoubleStream::new(s.seed);
    let mut block = Poisson::new();
    for (b, counts) in out.chunks_mut(BLOCK).enumerate() {
        block.set_up(s, &density, b * BLOCK, counts.len());
        block.walk(&mut rng, counts);
        block.finish(counts);
    }
    drop(block);
    let mut block = Binomial::new();
    for (b, plane) in out.chunks_mut(BLOCK).enumerate() {
        block.set_up(s, &density, b * BLOCK, plane);
        block.walk(&mut rng, plane.len());
        block.finish(s, b * BLOCK, plane);
    }
}

/// A block of the Poisson pass.
struct Poisson {
    lam: Vec<f64>,
    b: Vec<f64>,
    two_a: Vec<f64>,
    vr: Vec<f64>,
    /// The `u` of a squeeze-accepted pair, its count still to compute; NaN
    /// where the count is written.
    u: Vec<f64>,
}

impl Poisson {
    fn new() -> Self {
        let v = || vec![0.0; BLOCK];
        Self { lam: v(), b: v(), two_a: v(), vr: v(), u: v() }
    }

    fn ptrs(&self, i: usize) -> Ptrs {
        Ptrs { lam: self.lam[i], b: self.b[i], two_a: self.two_a[i], vr: self.vr[i] }
    }

    fn set_up(&mut self, s: &Stream, density: &impl Fn(usize) -> Scalar, from: usize, n: usize) {
        for (i, lam) in self.lam[..n].iter_mut().enumerate() {
            *lam = s.particles / s.probability(density(from + i)).1;
        }
        ptrs_constants(&self.lam[..n], &mut self.b[..n], &mut self.two_a[..n], &mut self.vr[..n]);
    }

    fn walk(&mut self, rng: &mut DoubleStream, counts: &mut [Scalar]) {
        for (i, count) in counts.iter_mut().enumerate() {
            self.u[i] = f64::NAN;
            if self.lam[i] >= 10.0 {
                let t = self.ptrs(i);
                loop {
                    let u = rng.double() - 0.5;
                    let v = rng.double();
                    if t.squeeze(u, v) {
                        self.u[i] = u;
                        break;
                    }
                    let k = t.count(u);
                    if t.accepts(u, v, k) {
                        *count = Slot::hold(k as u64);
                        break;
                    }
                }
            } else {
                // Small rates, and NaN as numpy takes it.
                *count = Slot::hold(rk_poisson(rng, self.lam[i]));
            }
        }
    }

    fn finish(&self, counts: &mut [Scalar]) {
        for (i, count) in counts.iter_mut().enumerate() {
            if !self.u[i].is_nan() {
                *count = Slot::hold(self.ptrs(i).count(self.u[i]) as u64);
            }
        }
    }
}

#[inline(always)]
#[allow(clippy::extra_unused_type_parameters)]
fn ptrs_constants_body<M: Madd>(lam: &[f64], b: &mut [f64], two_a: &mut [f64], vr: &mut [f64]) {
    for (((&lam, b), two_a), vr) in lam.iter().zip(b).zip(two_a).zip(vr) {
        let t = Ptrs::new(lam);
        (*b, *two_a, *vr) = (t.b, t.two_a, t.vr);
    }
}
spektrafilm_math::simd_kernel!(
    fn ptrs_constants(lam: &[f64], b: &mut [f64], two_a: &mut [f64], vr: &mut [f64]) = ptrs_constants_body
);

/// What a pixel's binomial draw is after the walk.
#[derive(Clone, Copy, PartialEq)]
enum Left {
    /// The count is in `k`.
    Nothing,
    /// An inversion of the uniform `x`.
    Search,
    /// The floor of `x`, a point of BTPE's triangle.
    Floor,
}

/// A block of the binomial pass.
struct Binomial {
    /// Development probability, saturation and the smaller of `p`, `1 - p`.
    p: Vec<f64>,
    sat: Vec<f64>,
    pp: Vec<f64>,
    n: Vec<u32>,
    /// BTPE's triangle, where `pp · n > 30`.
    p1: Vec<f64>,
    xm: Vec<f64>,
    p4: Vec<f64>,
    coupled: Vec<bool>,
    left: Vec<Left>,
    x: Vec<f64>,
    k: Vec<u64>,
    search: Searches,
}

impl Binomial {
    fn new() -> Self {
        let v = || vec![0.0; BLOCK];
        Self {
            p: v(), sat: v(), pp: v(), n: vec![0; BLOCK], p1: v(), xm: v(), p4: v(),
            coupled: vec![false; BLOCK], left: vec![Left::Nothing; BLOCK], x: v(), k: vec![0; BLOCK],
            search: Searches::new(),
        }
    }

    fn set_up(&mut self, s: &Stream, density: &impl Fn(usize) -> Scalar, from: usize, counts: &[Scalar]) {
        for (i, &count) in counts.iter().enumerate() {
            let (p, sat) = s.probability(density(from + i));
            let n = count.count();
            let pp = if p <= 0.5 { p } else { 1.0 - p };
            (self.p[i], self.sat[i], self.pp[i], self.n[i]) = (p, sat, pp, n);
            self.coupled[i] = s.coupled(from + i);
            if pp * n as f64 <= 30.0 {
                self.left[i] = Left::Search;
            } else {
                let t = Btpe::new(n as u64, pp);
                self.left[i] = Left::Floor;
                (self.p1[i], self.xm[i], self.p4[i]) = (t.p1, t.xm, t.p4);
            }
        }
    }

    /// Coupled pixels draw too, so no other pixel moves as coupling leaves 0.
    fn walk(&mut self, rng: &mut DoubleStream, len: usize) {
        for i in 0..len {
            let (n, pp) = (self.n[i] as u64, self.pp[i]);
            if self.left[i] == Left::Search {
                let u = rng.double();
                if u <= SURE {
                    self.x[i] = u;
                } else {
                    self.k[i] = rk_binomial_inversion(rng, n, pp, u);
                    self.left[i] = Left::Nothing;
                }
            } else {
                let u0 = rng.double();
                let v = rng.double();
                let u = u0 * self.p4[i];
                if u <= self.p1[i] {
                    self.x[i] = self.xm[i] - self.p1[i] * v + u;
                } else {
                    self.k[i] = Btpe::new(n, pp).sample(rng, u0, v);
                    self.left[i] = Left::Nothing;
                }
            }
        }
    }

    fn finish(&mut self, s: &Stream, from: usize, out: &mut [Scalar]) {
        self.search.clear();
        for i in 0..out.len() {
            if self.left[i] == Left::Search && !self.coupled[i] {
                self.search.push(i, self.x[i], self.n[i] as f64, self.pp[i]);
            }
        }
        self.search.run();
        for (&i, &found) in self.search.pixel.iter().zip(&self.search.found) {
            self.k[i] = found as u64;
            self.left[i] = Left::Nothing;
        }

        let od = s.density_max / s.particles;
        for (i, d) in out.iter_mut().enumerate() {
            let (p, sat) = (self.p[i], self.sat[i]);
            let developed = if self.coupled[i] {
                let u = hash_uniform((from + i) as u32, s.shared_key);
                poisson_icdf(u, s.particles * p / sat)
            } else {
                let x = match self.left[i] {
                    Left::Floor => self.x[i].floor() as i64 as u64,
                    _ => self.k[i],
                };
                let n = self.n[i] as u64;
                (if p <= 0.5 { x } else { n.wrapping_sub(x) }) as f64
            };
            *d = from_f64(developed * od * sat);
        }
    }
}

/// The inversions of one block: per pixel, its uniform, `(1 - pp)^n` and the
/// terms of the step, as parallel arrays [`search`] takes [`LANES`] at a time.
struct Searches {
    pixel: Vec<usize>,
    u: Vec<f64>,
    px: Vec<f64>,
    p: Vec<f64>,
    q: Vec<f64>,
    n1: Vec<f64>,
    found: Vec<f64>,
}

impl Searches {
    fn new() -> Self {
        let v = || Vec::with_capacity(BLOCK + LANES);
        Self { pixel: Vec::with_capacity(BLOCK), u: v(), px: v(), p: v(), q: v(), n1: v(), found: v() }
    }

    fn clear(&mut self) {
        self.pixel.clear();
        for v in [&mut self.u, &mut self.px, &mut self.p, &mut self.q, &mut self.n1, &mut self.found] {
            v.clear();
        }
    }

    fn push(&mut self, pixel: usize, u: f64, n: f64, p: f64) {
        let q = 1.0 - p;
        self.pixel.push(pixel);
        self.u.push(u);
        self.px.push((n * q.ln()).exp());
        self.p.push(p);
        self.q.push(q);
        self.n1.push(n + 1.0);
    }

    fn run(&mut self) {
        // Lanes that fill up the last group are done from the start.
        let len = self.pixel.len().next_multiple_of(LANES);
        self.u.resize(len, 0.0);
        self.px.resize(len, 1.0);
        self.p.resize(len, 0.5);
        self.q.resize(len, 0.5);
        self.n1.resize(len, 2.0);
        self.found.resize(len, 0.0);
        search(&self.u, &self.px, &self.p, &self.q, &self.n1, &mut self.found);
    }
}

/// Numpy's inversion without its bound: `x` steps while `u > px`. Each
/// uniform is at most [`SURE`], so the sum passes it before the bound.
#[inline(always)]
#[allow(clippy::extra_unused_type_parameters)]
fn search_body<M: Madd>(u: &[f64], px: &[f64], p: &[f64], q: &[f64], n1: &[f64], found: &mut [f64]) {
    let lanes = |v: &[f64], g: usize| -> [f64; LANES] { v[g..g + LANES].try_into().unwrap() };
    for g in (0..found.len()).step_by(LANES) {
        let (mut u, mut px) = (lanes(u, g), lanes(px, g));
        let (p, q, n1) = (lanes(p, g), lanes(q, g), lanes(n1, g));
        let mut x = [0.0; LANES];
        loop {
            let mut any = false;
            for l in 0..LANES {
                let more = u[l] > px[l];
                any |= more;
                let next = if more { x[l] + 1.0 } else { x[l] };
                u[l] = if more { u[l] - px[l] } else { u[l] };
                let step = ((n1[l] - next) * p[l] * px[l]) / (next * q[l]);
                px[l] = if more { step } else { px[l] };
                x[l] = next;
            }
            if !any {
                break;
            }
        }
        found[g..g + LANES].copy_from_slice(&x);
    }
}
spektrafilm_math::simd_kernel!(
    fn search(u: &[f64], px: &[f64], p: &[f64], q: &[f64], n1: &[f64], found: &mut [f64]) = search_body
);

#[cfg(test)]
mod tests {
    use super::*;
    use spektrafilm_math::numpy_rng::rk_binomial;

    /// The draw as numpy orders it, pixel by pixel.
    fn pixel_by_pixel(s: &Stream, density: &[Scalar]) -> Vec<Scalar> {
        let mut rng = rand_mt::Mt::new(s.seed);
        let od = s.density_max / s.particles;
        let counts: Vec<u32> = density
            .iter()
            .map(|&d| rk_poisson(&mut rng, s.particles / s.probability(d).1).min(u32::MAX as u64) as u32)
            .collect();
        density
            .iter()
            .zip(&counts)
            .enumerate()
            .map(|(i, (&d, &n))| {
                let (p, sat) = s.probability(d);
                let developed = rk_binomial(&mut rng, n as u64, p);
                if s.coupled(i) {
                    let u = hash_uniform(i as u32, s.shared_key);
                    from_f64(poisson_icdf(u, s.particles * p / sat) * od * sat)
                } else {
                    from_f64(developed as f64 * od * sat)
                }
            })
            .collect()
    }

    fn bits(v: &[Scalar]) -> Vec<u64> {
        v.iter().map(|&x| to_f64(x).to_bits()).collect()
    }

    /// Every way a count is drawn: multiplication of uniforms and PTRS,
    /// inversion and both BTPE regions, over more than one block.
    #[test]
    fn blocks_draw_what_numpy_draws_pixel_by_pixel() {
        for (w, particles, coupling) in [
            (1usize, 300.0, 0.0),
            (BLOCK + 3, 0.4, 0.0),
            (3 * BLOCK + 1234, 12.0, 0.0),
            (30_001, 90.0, 0.3),
            (30_001, 4000.0, 0.0),
            (5_000, 3e7, 0.0),
        ] {
            let s = Stream {
                density_max: 2.0, particles, uniformity: 0.97, seed: 11, coupling, mask_key: 500, shared_key: 300,
            };
            // Densities over the whole range, below it and above.
            let density: Vec<Scalar> =
                (0..w).map(|i| from_f64(((i * 7919) % 10_007) as f64 / 10_007.0 * 2.3 - 0.1)).collect();
            let want = bits(&pixel_by_pixel(&s, &density));
            let mut out = vec![from_f64(0.0); w];
            draw(&s, |i| density[i], &mut out);
            assert_eq!(bits(&out), want, "{w} pixels, {particles} grains");
        }
    }

    #[test]
    fn counts_survive_the_plane() {
        for n in [0u64, 1, 12_345, 1 << 24, (1 << 24) + 1, u32::MAX as u64, u64::MAX] {
            let want = n.min(u32::MAX as u64) as u32;
            assert_eq!(<f32 as Slot>::hold(n).count(), want);
            assert_eq!(<f64 as Slot>::hold(n).count(), want);
        }
    }

    #[test]
    fn both_kernels_agree() {
        let mut searches = Searches::new();
        for i in 0..100 {
            let p = 0.001 + 0.0029 * i as f64;
            searches.push(i, (i as f64 * 0.618).fract() * SURE, (i % 11) as f64 * 9.0, p.min(0.5));
        }
        searches.run();
        let found = searches.found.clone();
        search_body::<spektrafilm_math::simd::Unfused>(
            &searches.u, &searches.px, &searches.p, &searches.q, &searches.n1, &mut searches.found,
        );
        assert_eq!(found, searches.found);
    }
}
