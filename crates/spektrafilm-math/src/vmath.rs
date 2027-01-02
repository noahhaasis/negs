//! `10^x`, `log10`, `cbrt` and `atan2` over lanes and slices, within 1 ulp of
//! libm (`atan2` a few) and many times faster: libm's are calls, one value at
//! a time, and these are straight-line code that LLVM runs in SIMD lanes.
//!
//! Each lane function computes every lane the fast way and then, only if some
//! argument was outside what that takes (NaN, infinite, zero, negative,
//! subnormal, huge), redoes those lanes with libm. So special values come out
//! as libm's.
//!
//! All are `#[inline(always)]` and generic over [`Madd`], to be used inside a
//! [`simd_kernel!`](crate::simd_kernel) body; the `_slice` functions are such
//! kernels themselves.

use crate::simd::Madd;

/// Values a slice kernel takes at once.
const LANES: usize = 16;

/// Adding and subtracting it rounds to an integer, which ends up in the low
/// mantissa bits.
const EXP_SHIFT: f64 = 6755399441055744.0;
const LOG2_10: f64 = std::f64::consts::LOG2_10;
// fdlibm splits: `L2_HI` ends in zero bits, so `k * L2_HI` is exact.
const L2_HI: f64 = 0.30102999566361177;
const L2_LO: f64 = 3.694239077158931e-13;
const LN10: f64 = std::f64::consts::LN_10;
const LN10_LO: f64 = -2.1707562233822494e-16;
const INV_LN10_HI: f64 = 0.4342944818781689;
const INV_LN10_LO: f64 = 2.5082946711645275e-11;

/// `2^x` for `|x| <= 1000`, about 1 ulp: `x = k + r` with `|r| <= 1/2` (the
/// split is exact), a degree-11 fit of `2^r`, `k` added to the exponent.
/// Outside that range the result is garbage; the caller checks.
#[inline(always)]
pub fn exp2_near<M: Madd>(x: f64) -> f64 {
    let shifted = x + EXP_SHIFT;
    let r = x - (shifted - EXP_SHIFT);
    let mut p = M::f64(r, 4.4558179083360645e-10, 7.074194297288521e-9);
    for c in [
        1.0178057087733941e-7,
        0.0000013215432535912375,
        0.000015252733841556773,
        0.00015403530463724353,
        0.001333355814640647,
        0.009618129107587256,
        0.05550410866482163,
        0.24022650695910158,
        std::f64::consts::LN_2,
        1.0,
    ] {
        p = M::f64(p, r, c);
    }
    f64::from_bits(p.to_bits().wrapping_add(shifted.to_bits() << 52))
}

/// `10^x` for `|x| <= 307`; other arguments give garbage, NaN stays NaN.
#[inline(always)]
fn exp10_fast<M: Madd>(x: f64) -> f64 {
    // x = k·log10(2) + r, |r| <= log10(2) / 2.
    let shifted = x * LOG2_10 + EXP_SHIFT;
    let k = shifted - EXP_SHIFT;
    let r = (x - k * L2_HI) - k * L2_LO;
    // e^y for y = r·ln 10, the product's rounding error added back.
    let y = r * LN10;
    let e = M::f64(r, LN10, -y) + r * LN10_LO;
    let y2 = y * y;
    let y4 = y2 * y2;
    let y8 = y4 * y4;
    let a0 = M::f64(y, 0.16666666666666666, 0.5);
    let a1 = M::f64(y, 0.008333333333333333, 0.041666666666666664);
    let a2 = M::f64(y, 0.0001984126984126984, 0.001388888888888889);
    let a3 = M::f64(y, 0.0000027557319223985893, 0.0000248015873015873);
    let a4 = M::f64(y, 2.505210838544172e-8, 2.755731922398589e-7);
    let a5 = M::f64(y, 1.6059043836821613e-10, 2.08767569878681e-9);
    let q = M::f64(y8, M::f64(y2, a5, a4), M::f64(y4, M::f64(y2, a3, a2), M::f64(y2, a1, a0)));
    let m = 1.0 + (y + (e + y2 * q));
    f64::from_bits(m.to_bits().wrapping_add(shifted.to_bits() << 52))
}

/// `log10 x` for normal positive `x`; other arguments give garbage.
#[inline(always)]
fn log10_fast<M: Madd>(x: f64) -> f64 {
    // x = 2^k · m with m in [sqrt(1/2), sqrt(2)).
    let bits = x.to_bits();
    let t = bits.wrapping_sub(0x3fe6_a09e_667f_3bcd);
    let kbits = t & 0xfff0_0000_0000_0000;
    let m = f64::from_bits(bits.wrapping_sub(kbits));
    // `kbits >> 52`, sign included, as a float through the same shift trick.
    let k = f64::from_bits(((kbits >> 52) ^ 0x800).wrapping_add(0x4338_0000_0000_0000)) - (EXP_SHIFT + 2048.0);
    let f = m - 1.0;
    let s = f / (2.0 + f);
    let z = s * s;
    let w = z * z;
    let t1 = w * M::f64(w, M::f64(w, 0.15313837699209373, 0.22222198432149784), 0.3999999999940942);
    let t2 = z * M::f64(w, M::f64(w, M::f64(w, 0.14798198605116586, 0.1818357216161805), 0.2857142874366239), 0.6666666666666735);
    let hfsq = 0.5 * f * f;
    let rr = t1 + t2;
    // ln m = f - hfsq + s·(hfsq + rr), split so its head times 1/ln 10 is
    // exact enough.
    let head = f64::from_bits((f - hfsq).to_bits() & 0xffff_ffff_0000_0000);
    let tail = ((f - head) - hfsq) + s * (hfsq + rr);
    let vh = head * INV_LN10_HI;
    let y2 = k * L2_HI;
    let vl = k * L2_LO + (tail + head) * INV_LN10_LO + tail * INV_LN10_HI;
    let sum = y2 + vh;
    (vl + ((y2 - sum) + vh)) + sum
}

/// `cbrt z` for `1e-300 <= z <= 1e300`, without divisions: two Newton steps on
/// `z^(-1/3)` from an exponent-divided seed, then one on the root with the
/// residual taken exactly.
#[inline(always)]
fn cbrt_fast<M: Madd>(z: f64) -> f64 {
    let third = ((z.to_bits() >> 32).wrapping_mul(0x5555_5556)) >> 32;
    let r0 = f64::from_bits(0x553e_f0f0u64.wrapping_sub(third) << 32);
    let e0 = M::f64(-(z * r0), r0 * r0, 1.0);
    let r1 = r0 + r0 * (e0 * (0.3333333333333333 + e0 * (0.2222222222222222 + e0 * 0.1728395061728395)));
    let e1 = M::f64(-(z * r1), r1 * r1, 1.0);
    let r = r1 + r1 * (e1 * 0.3333333333333333);
    let inv2 = r * r;
    let y = z * inv2;
    let h = y * y;
    let l = M::f64(y, y, -h);
    let res = M::f64(-h, y, z) - l * y;
    y + res * inv2 * 0.3333333333333333
}

const TAN_PI_8: f64 = 0.41421356237309503;

/// `atan2(y, x)` for finite arguments, signed zeros as libm.
#[inline(always)]
fn atan2_fast(y: f64, x: f64) -> f64 {
    let ax = x.abs();
    let ay = y.abs();
    let swap = ay > ax;
    let hi = if swap { ay } else { ax };
    let lo = if swap { ax } else { ay };
    let mid = lo > TAN_PI_8 * hi;
    let num = if mid { lo - hi } else { lo };
    let den = if mid { lo + hi } else { hi };
    let q = if den > 0.0 { num / den } else { 0.0 };
    let s = q * q;
    let s2 = s * s;
    let s4 = s2 * s2;
    let a0 = -0.3333333333333312 + s * 0.1999999999994035;
    let a1 = -0.14285714279197312 + s * 0.11111110742286896;
    let a2 = -0.0909089673297879 + s * 0.0769204396500265;
    let a3 = -0.06662936116136517 + s * 0.058467627400560856;
    let a4 = -0.05034575594522044 + s * 0.03795171422296338;
    let p = (a0 + s2 * a1) + s4 * (a2 + s2 * a3) + (s4 * s4) * (a4 + s2 * -0.017790395523288063);
    let t = q + q * (s * p);
    let a = if mid { t + std::f64::consts::FRAC_PI_4 } else { t };
    let b = if swap { std::f64::consts::FRAC_PI_2 - a } else { a };
    let c = if x.to_bits() >> 63 == 1 { std::f64::consts::PI - b } else { b };
    c.copysign(y)
}

/// `v[i] = fast(v[i])`, lanes whose argument fails `takes` by `exact`.
#[inline(always)]
fn map_lanes<const N: usize>(v: &mut [f64; N], takes: impl Fn(f64) -> bool, fast: impl Fn(f64) -> f64, exact: impl Fn(f64) -> f64) {
    let x = *v;
    let mut all = true;
    for i in 0..N {
        all &= takes(x[i]);
        v[i] = fast(x[i]);
    }
    if !all {
        for i in 0..N {
            if !takes(x[i]) {
                v[i] = exact(x[i]);
            }
        }
    }
}

/// `10^v` in place, libm's `pow(10, x)` at the edges.
#[inline(always)]
pub fn exp10_lanes<M: Madd, const N: usize>(v: &mut [f64; N]) {
    map_lanes(v, |x| x.abs() <= 307.0, exp10_fast::<M>, |x| 10f64.powf(x));
}

/// `log10 v` in place.
#[inline(always)]
pub fn log10_lanes<M: Madd, const N: usize>(v: &mut [f64; N]) {
    map_lanes(v, |x| (f64::MIN_POSITIVE..=f64::MAX).contains(&x), log10_fast::<M>, f64::log10);
}

/// `cbrt v` in place, negative values included.
#[inline(always)]
pub fn cbrt_lanes<M: Madd, const N: usize>(v: &mut [f64; N]) {
    map_lanes(v, |x| (1e-300..=1e300).contains(&x.abs()), |x| cbrt_fast::<M>(x.abs()).copysign(x), f64::cbrt);
}

/// `atan2(y, x)` lane by lane.
#[inline(always)]
pub fn atan2_lanes<const N: usize>(y: &[f64; N], x: &[f64; N]) -> [f64; N] {
    let mut out = [0.0; N];
    let mut finite = true;
    for i in 0..N {
        finite &= y[i].abs() <= f64::MAX && x[i].abs() <= f64::MAX;
        out[i] = atan2_fast(y[i], x[i]);
    }
    if !finite {
        for i in 0..N {
            out[i] = y[i].atan2(x[i]);
        }
    }
    out
}

/// Runs a lane function over a whole slice; the last lanes are padded with 1,
/// which every function takes the fast way.
#[inline(always)]
fn over_slice(v: &mut [f64], lanes: impl Fn(&mut [f64; LANES])) {
    let (blocks, rest) = v.as_chunks_mut::<LANES>();
    blocks.iter_mut().for_each(&lanes);
    if !rest.is_empty() {
        let mut last = [1.0; LANES];
        last[..rest.len()].copy_from_slice(rest);
        lanes(&mut last);
        rest.copy_from_slice(&last[..rest.len()]);
    }
}

#[inline(always)]
fn exp10_body<M: Madd>(v: &mut [f64]) {
    over_slice(v, exp10_lanes::<M, LANES>);
}

#[inline(always)]
fn log10_body<M: Madd>(v: &mut [f64]) {
    over_slice(v, log10_lanes::<M, LANES>);
}

#[inline(always)]
fn cbrt_body<M: Madd>(v: &mut [f64]) {
    over_slice(v, cbrt_lanes::<M, LANES>);
}

crate::simd_kernel!(
    /// `10^v` in place.
    pub fn exp10_slice(v: &mut [f64]) = exp10_body
);
crate::simd_kernel!(
    /// `log10 v` in place.
    pub fn log10_slice(v: &mut [f64]) = log10_body
);
crate::simd_kernel!(
    /// `cbrt v` in place.
    pub fn cbrt_slice(v: &mut [f64]) = cbrt_body
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simd::{Fused, Unfused};

    /// Distance in representable values; 0 for the same value or two NaNs.
    fn ulps(a: f64, b: f64) -> u64 {
        if a == b || (a.is_nan() && b.is_nan()) {
            return 0;
        }
        let order = |v: f64| {
            let m = (v.to_bits() & !(1 << 63)) as i128;
            if v.is_sign_negative() { -m } else { m }
        };
        (order(a) - order(b)).unsigned_abs().min(u128::from(u64::MAX)) as u64
    }

    const ODD: [f64; 24] = [
        0.0, -0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0, -1.0, 8.0, -27.0, 1e-10, 306.9, -306.9, 307.5,
        -307.5, 308.2, 309.0, -324.0, 1e-308, 5e-324, 1e301, -1e-301, f64::MAX, f64::MIN, f64::MIN_POSITIVE,
    ];

    /// `n` values spread over `lo..hi`, then the odd ones.
    fn values(lo: f64, hi: f64, n: usize) -> Vec<f64> {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        (0..n)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                lo + (hi - lo) * ((state >> 11) as f64 / (1u64 << 53) as f64)
            })
            .chain(ODD)
            .collect()
    }

    fn check(name: &str, mut got: Vec<f64>, run: impl Fn(&mut [f64]), exact: impl Fn(f64) -> f64, within: u64) {
        let input = got.clone();
        run(&mut got);
        for (x, y) in input.iter().zip(&got) {
            let want = exact(*x);
            assert!(ulps(*y, want) <= within, "{name}({x:e}) = {y:e}, libm {want:e}");
        }
    }

    fn all<M: Madd>() {
        let pow = |x: f64| 10f64.powf(x);
        for (lo, hi) in [(-12.0, 4.0), (-307.0, 307.0), (-0.01, 0.01)] {
            check("exp10", values(lo, hi, 200_000), exp10_body::<M>, pow, 1);
        }
        for (lo, hi) in [(1e-10, 2.0), (0.5, 1.5), (0.0, 1e300)] {
            check("log10", values(lo, hi, 200_000), log10_body::<M>, f64::log10, 1);
        }
        for (lo, hi) in [(-2.0, 2.0), (0.0, 1e-6), (-1e200, 1e200)] {
            check("cbrt", values(lo, hi, 200_000), cbrt_body::<M>, f64::cbrt, 2);
        }
        for x in values(-1000.0, 1000.0, 100_000) {
            if x.abs() <= 1000.0 {
                assert!(ulps(exp2_near::<M>(x), x.exp2()) <= 2, "exp2({x})");
            }
        }
    }

    #[test]
    fn fused_and_unfused_match_libm() {
        all::<Fused>();
        all::<Unfused>();
    }

    #[test]
    fn atan2_matches_libm() {
        let ys = values(-2.0, 2.0, 100_000);
        let mut xs = values(-2.0, 2.0, 100_000);
        xs.rotate_left(7);
        let pairs = ys.iter().zip(&xs).map(|(&y, &x)| (y, x));
        // Every odd value against every other.
        let pairs: Vec<(f64, f64)> = pairs.chain(ODD.iter().flat_map(|&y| ODD.iter().map(move |&x| (y, x)))).collect();
        for chunk in pairs.chunks(LANES) {
            let mut y = [0.0; LANES];
            let mut x = [1.0; LANES];
            for (i, &(a, b)) in chunk.iter().enumerate() {
                (y[i], x[i]) = (a, b);
            }
            let got = atan2_lanes(&y, &x);
            for i in 0..chunk.len() {
                let want = y[i].atan2(x[i]);
                assert!(ulps(got[i], want) <= 3, "atan2({:e}, {:e}) = {:e}, libm {want:e}", y[i], x[i], got[i]);
            }
        }
    }

    #[test]
    fn the_slice_kernels_take_any_length() {
        for n in [0, 1, 15, 16, 17, 33] {
            let mut v: Vec<f64> = (0..n).map(|i| i as f64 / 8.0).collect();
            exp10_slice(&mut v);
            log10_slice(&mut v);
            for (i, x) in v.iter().enumerate() {
                assert!((x - i as f64 / 8.0).abs() < 1e-15, "{n}: {i}");
            }
        }
    }
}
