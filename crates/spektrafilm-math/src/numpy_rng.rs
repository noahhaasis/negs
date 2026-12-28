//! Bit-exact ports of numpy's legacy `RandomState` distribution
//! algorithms. Used by the CPU "export-mode" grain path to produce the
//! same per-pixel noise as the Python reference (`scipy.stats.poisson.rvs`
//! / `scipy.stats.binom.rvs` end up calling numpy's `random_poisson` /
//! `random_binomial`).
//!
//! The MT19937 implementation is `rand_mt::Mt`, which produces identical
//! 32-bit output to numpy from the same scalar seed (verified against
//! `numpy.random.RandomState(0)` — the first five draws are
//! 2357136044, 2546248239, 3071714933, 3626093760, 2588848963 on both
//! implementations).
//!
//! Source for the distribution algorithms: NumPy's legacy
//! `numpy/random/src/mt19937/randomkit.c` (now `_mt19937.pyx`):
//!   * `rk_double`            — 53-bit double from two MT19937 outputs
//!   * `rk_poisson_mult`      — multiplication of uniforms (λ < 10)
//!   * `rk_poisson_ptrs`      — Hörmann's transformed rejection (λ ≥ 10)
//!   * `rk_binomial_inversion`— inverse CDF (n·p ≤ 30)
//!   * `rk_binomial_btpe`     — Kachitvichyanukul-Schmeiser BTPE (n·p > 30)

use rand_mt::Mt;

use crate::simd::Madd;

/// A source of numpy's `rk_double`s.
pub trait RandomDouble {
    fn double(&mut self) -> f64;
}

impl RandomDouble for Mt {
    #[inline]
    fn double(&mut self) -> f64 {
        rk_double(self)
    }
}

/// `(hi >> 5) * 2^26 + (lo >> 6)` over 2^53.
#[inline(always)]
fn double_from(hi: u32, lo: u32) -> f64 {
    ((hi >> 5) as f64 * 67108864.0 + (lo >> 6) as f64) / 9007199254740992.0
}

/// Numpy's `rk_double`: build a 53-bit double from two MT19937 outputs.
#[inline]
pub fn rk_double(rng: &mut Mt) -> f64 {
    let hi = rng.next_u32();
    double_from(hi, rng.next_u32())
}

const WORDS: usize = 624;

/// The `rk_double`s of `Mt::new(seed)`, made a state at a time (624 words,
/// 312 doubles) so that generating and tempering them vectorises.
pub struct DoubleStream {
    key: [u32; WORDS],
    doubles: [f64; WORDS / 2],
    next: usize,
}

impl DoubleStream {
    pub fn new(seed: u32) -> Self {
        let mut key = [0; WORDS];
        key[0] = seed;
        for i in 1..WORDS {
            let prev = key[i - 1];
            key[i] = 1812433253u32.wrapping_mul(prev ^ (prev >> 30)).wrapping_add(i as u32);
        }
        Self { key, doubles: [0.0; WORDS / 2], next: WORDS / 2 }
    }
}

impl RandomDouble for DoubleStream {
    #[inline(always)]
    fn double(&mut self) -> f64 {
        if self.next == self.doubles.len() {
            refill(&mut self.key, &mut self.doubles);
            self.next = 0;
        }
        let v = self.doubles[self.next];
        self.next += 1;
        v
    }
}

/// MT19937's next state and its doubles.
#[inline(always)]
#[allow(clippy::extra_unused_type_parameters)]
fn refill_body<M: Madd>(key: &mut [u32; WORDS], doubles: &mut [f64; WORDS / 2]) {
    const SHIFT: usize = 397;
    let twisted = |a: u32, b: u32, far: u32| {
        let y = (a & 0x8000_0000) | (b & 0x7fff_ffff);
        far ^ (y >> 1) ^ ((y & 1).wrapping_neg() & 0x9908_b0df)
    };
    for k in 0..WORDS - SHIFT {
        key[k] = twisted(key[k], key[k + 1], key[k + SHIFT]);
    }
    for k in WORDS - SHIFT..WORDS - 1 {
        key[k] = twisted(key[k], key[k + 1], key[k + SHIFT - WORDS]);
    }
    key[WORDS - 1] = twisted(key[WORDS - 1], key[0], key[SHIFT - 1]);
    let tempered = |mut y: u32| {
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    };
    for (d, w) in doubles.iter_mut().zip(key.chunks_exact(2)) {
        *d = double_from(tempered(w[0]), tempered(w[1]));
    }
}

crate::simd_kernel!(fn refill(key: &mut [u32; WORDS], doubles: &mut [f64; WORDS / 2]) = refill_body);

/// Stateful sampler for numpy's `rk_gauss` — wraps an `Mt` with the
/// one-sample cache that the polar Box-Muller transform requires.
/// Two normal variates are generated per rejection-sampling pass; one
/// is returned now, the other is cached for the next call. Matches
/// `numpy.random.RandomState.standard_normal` bit-exactly when seeded
/// identically.
pub struct GaussRng {
    pub rng: Mt,
    has_gauss: bool,
    gauss: f64,
}

impl GaussRng {
    pub fn new(seed: u32) -> Self {
        Self {
            rng: Mt::new(seed),
            has_gauss: false,
            gauss: 0.0,
        }
    }

    pub fn from_mt(rng: Mt) -> Self {
        Self {
            rng,
            has_gauss: false,
            gauss: 0.0,
        }
    }

    /// Numpy's `rk_gauss`: polar Box-Muller with rejection sampling.
    /// Returns a single N(0,1) sample; caches the other for the next call.
    pub fn gauss(&mut self) -> f64 {
        if self.has_gauss {
            let v = self.gauss;
            self.has_gauss = false;
            self.gauss = 0.0;
            return v;
        }
        loop {
            let x1 = 2.0 * rk_double(&mut self.rng) - 1.0;
            let x2 = 2.0 * rk_double(&mut self.rng) - 1.0;
            let r2 = x1 * x1 + x2 * x2;
            if r2 < 1.0 && r2 != 0.0 {
                let f = (-2.0 * r2.ln() / r2).sqrt();
                self.gauss = f * x1;
                self.has_gauss = true;
                return f * x2;
            }
        }
    }
}

/// Numpy's Poisson sampler. Dispatches between two algorithms depending
/// on the rate. Matches `numpy.random.RandomState.poisson` bit-exactly.
#[inline]
pub fn rk_poisson<R: RandomDouble>(rng: &mut R, lam: f64) -> u64 {
    if lam >= 10.0 {
        rk_poisson_ptrs(rng, lam)
    } else if lam == 0.0 {
        0
    } else {
        rk_poisson_mult(rng, lam)
    }
}

/// Multiplication-of-uniforms variant for small λ.
fn rk_poisson_mult<R: RandomDouble>(rng: &mut R, lam: f64) -> u64 {
    let enlam = (-lam).exp();
    let mut x: u64 = 0;
    let mut prod = 1.0_f64;
    loop {
        let u = rng.double();
        prod *= u;
        if prod > enlam {
            x += 1;
        } else {
            return x;
        }
    }
}

/// Hörmann's 1993 PTRS constants for a rate of 10 or more, as numpy has them.
/// The sampler takes pairs `(u, v)`, `u` in `[-0.5, 0.5)`, until one passes
/// the squeeze or the full test.
#[derive(Debug, Clone, Copy)]
pub struct Ptrs {
    pub lam: f64,
    pub b: f64,
    pub two_a: f64,
    pub vr: f64,
}

impl Ptrs {
    #[inline(always)]
    pub fn new(lam: f64) -> Self {
        let slam = lam.sqrt();
        let b = 0.931 + 2.53 * slam;
        let a = -0.059 + 0.02483 * b;
        Self { lam, b, two_a: 2.0 * a, vr: 0.9277 - 3.6224 / (b - 2.0) }
    }

    /// Whether `(u, v)` accepts without looking at its count.
    #[inline(always)]
    pub fn squeeze(&self, u: f64, v: f64) -> bool {
        0.5 - u.abs() >= 0.07 && v <= self.vr
    }

    /// The candidate count of `u`.
    #[inline(always)]
    pub fn count(&self, u: f64) -> i64 {
        // numpy casts via `(long)floor(...)`.
        let us = 0.5 - u.abs();
        ((self.two_a / us + self.b) * u + self.lam + 0.43).floor() as i64
    }

    /// The full test of a pair that missed the squeeze, `k` its count.
    pub fn accepts(&self, u: f64, v: f64, k: i64) -> bool {
        let us = 0.5 - u.abs();
        if k < 0 || (us < 0.013 && v > us) {
            return false;
        }
        let a = -0.059 + 0.02483 * self.b;
        let invalpha = 1.1239 + 1.1328 / (self.b - 3.4);
        let lhs = v.ln() + invalpha.ln() - (a / (us * us) + self.b).ln();
        // numpy uses `loggam(k+1) = ln Γ(k+1) = ln(k!)`.
        let rhs = -self.lam + (k as f64) * self.lam.ln() - lgamma((k as f64) + 1.0);
        lhs <= rhs
    }
}

fn rk_poisson_ptrs<R: RandomDouble>(rng: &mut R, lam: f64) -> u64 {
    let t = Ptrs::new(lam);
    loop {
        let u = rng.double() - 0.5;
        let v = rng.double();
        let k = t.count(u);
        if t.squeeze(u, v) || t.accepts(u, v, k) {
            return k as u64;
        }
    }
}

/// Numpy's binomial sampler. Dispatches by both `p` and `n*p`. Returns
/// the same draw as `numpy.random.RandomState.binomial`.
#[inline]
pub fn rk_binomial<R: RandomDouble>(rng: &mut R, n: u64, p: f64) -> u64 {
    let pp = if p <= 0.5 { p } else { 1.0 - p };
    let x = if pp * n as f64 <= 30.0 {
        let u = rng.double();
        rk_binomial_inversion(rng, n, pp, u)
    } else {
        let u = rng.double();
        let v = rng.double();
        Btpe::new(n, pp).sample(rng, u, v)
    };
    if p <= 0.5 { x } else { n - x }
}

/// Inverse-CDF sampler for small variance, `p <= 0.5`, from its first uniform
/// `u`. A search that passes the bound draws again.
pub fn rk_binomial_inversion<R: RandomDouble>(rng: &mut R, n: u64, p: f64, mut u: f64) -> u64 {
    let q = 1.0 - p;
    let qn = ((n as f64) * q.ln()).exp();
    let np = (n as f64) * p;
    let bound = (n as f64).min(np + 10.0 * (np * q + 1.0).sqrt()) as u64;
    let mut x: u64 = 0;
    let mut px = qn;
    while u > px {
        x += 1;
        if x > bound {
            x = 0;
            px = qn;
            u = rng.double();
        } else {
            u -= px;
            px = (((n - x + 1) as f64) * p * px) / ((x as f64) * q);
        }
    }
    x
}

/// Numpy's BTPE (Binomial Transformed P-rejection Even,
/// Kachitvichyanukul-Schmeiser 1988) for n·p > 30: what it derives from
/// `(n, p)`, `p <= 0.5`.
#[derive(Debug, Clone, Copy)]
pub struct Btpe {
    n: u64,
    r: f64,
    q: f64,
    m: i64,
    pub p1: f64,
    pub xm: f64,
    xl: f64,
    xr: f64,
    c: f64,
    laml: f64,
    lamr: f64,
    p2: f64,
    p3: f64,
    pub p4: f64,
}

impl Btpe {
    #[inline]
    #[allow(clippy::many_single_char_names)]
    pub fn new(n: u64, p: f64) -> Self {
        let r = p.min(1.0 - p);
        let q = 1.0 - r;
        let nf = n as f64;
        let fm = nf * r + r;
        let m = fm.floor() as i64;
        let p1 = (2.195 * (nf * r * q).sqrt() - 4.6 * q).floor() + 0.5;
        let xm = m as f64 + 0.5;
        let xl = xm - p1;
        let xr = xm + p1;
        let c = 0.134 + 20.5 / (15.3 + m as f64);
        let a1 = (fm - xl) / (fm - xl * r);
        let laml = a1 * (1.0 + a1 / 2.0);
        let a2 = (xr - fm) / (xr * q);
        let lamr = a2 * (1.0 + a2 / 2.0);
        let p2 = p1 * (1.0 + 2.0 * c);
        let p3 = p2 + c / laml;
        let p4 = p3 + c / lamr;
        Self { n, r, q, m, p1, xm, xl, xr, c, laml, lamr, p2, p3, p4 }
    }

    /// The draw, from its first pair of uniforms `(u0, v0)` on. A pair with
    /// `u0 · p4 <= p1` (the triangle) gives `floor(xm - p1·v0 + u0·p4)`.
    #[allow(clippy::many_single_char_names)]
    pub fn sample<R: RandomDouble>(&self, rng: &mut R, u0: f64, v0: f64) -> u64 {
        let Self { n, r, q, m, p1, xm, xl, xr, c, laml, lamr, p2, p3, p4 } = *self;
        let nf = n as f64;
        let nrq = nf * r * q;
        let mut pair = Some((u0, v0));

        let y: i64;
        'outer: loop {
            let (u, mut v) = pair.take().unwrap_or_else(|| (rng.double(), rng.double()));
            let u = u * p4;

            // Step 10 / 20 / 30 / 40: candidate y, possibly updating v.
            let cand;
            if u <= p1 {
                // Skip 20-50 — straight to Step 60.
                y = (xm - p1 * v + u).floor() as i64;
                break 'outer;
            } else if u <= p2 {
                let x = xl + (u - p1) / c;
                v = v * c + 1.0 - ((m as f64) - x + 0.5).abs() / p1;
                if v > 1.0 {
                    continue 'outer;
                }
                cand = x.floor() as i64;
            } else if u <= p3 {
                cand = (xl + v.ln() / laml).floor() as i64;
                if cand < 0 {
                    continue 'outer;
                }
                v *= (u - p2) * laml;
            } else {
                cand = (xr - v.ln() / lamr).floor() as i64;
                if cand > n as i64 {
                    continue 'outer;
                }
                v *= (u - p3) * lamr;
            }

            // Step 50: squeeze test, then full acceptance check.
            let k = (cand - m).unsigned_abs() as i64;
            if k <= 20 || k as f64 >= nrq / 2.0 - 1.0 {
                // Full test path (Step 51).
                let s = r / q;
                let a_step51 = s * (nf + 1.0);
                let mut f = 1.0_f64;
                if m < cand {
                    for i in (m + 1)..=cand {
                        f *= a_step51 / (i as f64) - s;
                    }
                } else if m > cand {
                    for i in (cand + 1)..=m {
                        f /= a_step51 / (i as f64) - s;
                    }
                }
                if v > f {
                    continue 'outer;
                }
            } else {
                // Step 52: squeeze test using Stirling's approximation.
                let kf = k as f64;
                let rho =
                    (kf / nrq) * ((kf * (kf / 3.0 + 0.625) + 0.166_666_666_666_666_66) / nrq + 0.5);
                let t = -kf * kf / (2.0 * nrq);
                let a_log = v.ln();
                if a_log < t - rho {
                    y = cand;
                    break 'outer;
                }
                if a_log > t + rho {
                    continue 'outer;
                }
                // Final Stirling-bounded acceptance.
                let x1 = (cand + 1) as f64;
                let f1 = (m + 1) as f64;
                let z = (n as i64 - m + 1) as f64;
                let w = (n as i64 - cand + 1) as f64;
                let x2 = x1 * x1;
                let f2 = f1 * f1;
                let z2 = z * z;
                let w2 = w * w;
                let bound = xm * (f1 / x1).ln()
                    + (nf - m as f64 + 0.5) * (z / w).ln()
                    + ((cand - m) as f64) * (w * r / (x1 * q)).ln()
                    + (13680.0 - (462.0 - (132.0 - (99.0 - 140.0 / f2) / f2) / f2) / f2)
                        / f1
                        / 166320.0
                    + (13680.0 - (462.0 - (132.0 - (99.0 - 140.0 / z2) / z2) / z2) / z2) / z / 166320.0
                    + (13680.0 - (462.0 - (132.0 - (99.0 - 140.0 / x2) / x2) / x2) / x2)
                        / x1
                        / 166320.0
                    + (13680.0 - (462.0 - (132.0 - (99.0 - 140.0 / w2) / w2) / w2) / w2) / w / 166320.0;
                if a_log > bound {
                    continue 'outer;
                }
            }
            y = cand;
            break 'outer;
        }

        y as u64
    }
}

/// `ln Γ(x)` via libm. Returns the unsigned magnitude — numpy's
/// `loggam` is only called on positive arguments where the sign is +1.
#[inline]
fn lgamma(x: f64) -> f64 {
    libm::lgamma(x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_mt::Mt;

    /// Reference values from `numpy.random.RandomState(0)`. Verified by
    /// running `np.random.seed(0); np.random.randint(0, 2**32, dtype=np.uint32)`
    /// five times.
    #[test]
    fn mt19937_matches_numpy_seed_0() {
        let mut g = Mt::new(0u32);
        let expected = [2357136044, 2546248239, 3071714933, 3626093760, 2588848963];
        for &e in &expected {
            assert_eq!(g.next_u32(), e);
        }
    }

    #[test]
    fn double_stream_is_mt19937s_rk_double() {
        for seed in [0, 1, 100, 22, u32::MAX] {
            let (mut a, mut b) = (DoubleStream::new(seed), Mt::new(seed));
            // Well past several refills.
            for i in 0..5000 {
                assert_eq!(a.double().to_bits(), rk_double(&mut b).to_bits(), "seed {seed}, double {i}");
            }
        }
    }

    #[test]
    fn both_refill_kernels_agree() {
        let key: [u32; WORDS] = std::array::from_fn(|i| (i as u32).wrapping_mul(2_654_435_761));
        let (mut a, mut b) = (key, key);
        let (mut x, mut y) = ([0.0; WORDS / 2], [0.0; WORDS / 2]);
        refill(&mut a, &mut x);
        refill_body::<crate::simd::Unfused>(&mut b, &mut y);
        assert_eq!((a, x), (b, y));
    }

    /// Reference: `np.random.RandomState(0).poisson(5, size=10)`
    ///   →  [9 5 6 5 5 8 4 5 4 3]
    #[test]
    fn poisson_lam5_matches_numpy_seed_0() {
        let mut g = Mt::new(0u32);
        let got: Vec<u64> = (0..10).map(|_| rk_poisson(&mut g, 5.0)).collect();
        assert_eq!(got, vec![9, 5, 6, 5, 5, 8, 4, 5, 4, 3]);
    }

    /// Reference: `np.random.RandomState(0).binomial(20, 0.3, size=10)`
    ///   →  [6 7 6 6 6 7 6 9 10 5]
    #[test]
    fn binomial_n20_p03_matches_numpy_seed_0() {
        let mut g = Mt::new(0u32);
        let got: Vec<u64> = (0..10).map(|_| rk_binomial(&mut g, 20, 0.3)).collect();
        assert_eq!(got, vec![6, 7, 6, 6, 6, 7, 6, 9, 10, 5]);
    }
}
