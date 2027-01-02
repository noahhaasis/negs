//! `blood_kernel_back <ref-dir> <reps>`: the Blood port's print exposure
//! (`blood/spectral.blood`, `blood/printing.blood`) translated back to safe
//! Rust, to tell what the language is worth from what the rewrite is worth.
//! Checks the result against the engine's own `print_log_raw`.
use rayon::prelude::*;
use std::path::Path;
use std::time::Instant;

const SPAN: usize = 12288;
const EXP_SHIFT: f64 = 6755399441055744.0;
const LOG2_10: f64 = 3.321928094887362;
const L2_HI: f64 = 0.30102999566361177;
const L2_LO: f64 = 3.694239077158931e-13;
const LN10: f64 = 2.302585092994046;
const LN10_LO: f64 = -2.1707562233822494e-16;
const INV_LN10_HI: f64 = 0.4342944818781689;
const INV_LN10_LO: f64 = 2.5082946711645275e-11;

type Lanes = [f64; 16];

#[inline(always)]
fn exp2_near(x: f64) -> f64 {
    let shifted = x + EXP_SHIFT;
    let r = x - (shifted - EXP_SHIFT);
    let mut p = r.mul_add(4.4558179083360645e-10, 7.074194297288521e-9);
    for c in [
        1.0178057087733941e-7, 0.0000013215432535912375, 0.000015252733841556773, 0.00015403530463724353,
        0.001333355814640647, 0.009618129107587256, 0.05550410866482163, 0.24022650695910158,
        0.6931471805599453, 1.0,
    ] {
        p = p.mul_add(r, c);
    }
    f64::from_bits(p.to_bits().wrapping_add(shifted.to_bits() << 52))
}

#[inline(always)]
fn exp10(x0: f64) -> f64 {
    let lo = if x0 < -307.0 { -307.0 } else { x0 };
    let x = if lo > 308.0 { 308.0 } else { lo };
    let shifted = x * LOG2_10 + EXP_SHIFT;
    let k = shifted - EXP_SHIFT;
    let r = (x - k * L2_HI) - k * L2_LO;
    let y = r * LN10;
    let e = r.mul_add(LN10, -y) + r * LN10_LO;
    let y2 = y * y;
    let y4 = y2 * y2;
    let y8 = y4 * y4;
    let a0 = y.mul_add(0.16666666666666666, 0.5);
    let a1 = y.mul_add(0.008333333333333333, 0.041666666666666664);
    let a2 = y.mul_add(0.0001984126984126984, 0.001388888888888889);
    let a3 = y.mul_add(0.0000027557319223985893, 0.0000248015873015873);
    let a4 = y.mul_add(2.505210838544172e-8, 2.755731922398589e-7);
    let a5 = y.mul_add(1.6059043836821613e-10, 2.08767569878681e-9);
    let q = y8.mul_add(y2.mul_add(a5, a4), y4.mul_add(y2.mul_add(a3, a2), y2.mul_add(a1, a0)));
    let m = 1.0 + (y + (e + y2 * q));
    f64::from_bits(m.to_bits().wrapping_add(shifted.to_bits() << 52))
}

#[inline(always)]
fn log10_any(x: f64) -> f64 {
    let bits = x.to_bits();
    let t = bits.wrapping_sub(0x3fe6_a09e_667f_3bcd);
    let kbits = t & 0xfff0_0000_0000_0000;
    let m = f64::from_bits(bits.wrapping_sub(kbits));
    let k = f64::from_bits(((kbits >> 52) ^ 0x800).wrapping_add(0x4338_0000_0000_0000)) - (EXP_SHIFT + 2048.0);
    let f = m - 1.0;
    let s = f / (2.0 + f);
    let z = s * s;
    let w = z * z;
    let t1 = w * w.mul_add(w.mul_add(0.15313837699209373, 0.22222198432149784), 0.3999999999940942);
    let t2 = z * w.mul_add(w.mul_add(w.mul_add(0.14798198605116586, 0.1818357216161805), 0.2857142874366239), 0.6666666666666735);
    let hfsq = 0.5 * f * f;
    let rr = t1 + t2;
    let head = f64::from_bits((f - hfsq).to_bits() & 0xffff_ffff_0000_0000);
    let tail = ((f - head) - hfsq) + s * (hfsq + rr);
    let vh = head * INV_LN10_HI;
    let y2 = k * L2_HI;
    let vl = k * L2_LO + (tail + head) * INV_LN10_LO + tail * INV_LN10_HI;
    let sum = y2 + vh;
    let l = (vl + ((y2 - sum) + vh)) + sum;
    if x == f64::INFINITY { f64::INFINITY } else { l }
}

#[inline(always)]
fn floored(v: f64) -> f64 {
    (if v > 0.0 { v } else { 0.0 }) + 1e-10
}

struct Spectral {
    /// Per wavelength: `-log2(10) · channel_density` and the weights.
    coef: Vec<[f64; 6]>,
    limit: f64,
}

impl Spectral {
    fn new(cd: &[f64], base: &[f64], illuminant: &[f64], proj: &[f64]) -> Self {
        let mut widest = 0.0f64;
        let coef: Vec<[f64; 6]> = (0..illuminant.len())
            .map(|w| {
                // As in the port: a NaN wavelength counts for nothing.
                if cd[w * 3..w * 3 + 3].iter().chain([&base[w], &illuminant[w]]).any(|v| v.is_nan()) {
                    return [0.0; 6];
                }
                let t = 10f64.powf(-base[w]) * illuminant[w];
                let c: [f64; 3] = std::array::from_fn(|k| -(cd[w * 3 + k] * LOG2_10));
                widest = widest.max(c.iter().map(|v| v.abs()).sum());
                [c[0], c[1], c[2], t * proj[w * 3], t * proj[w * 3 + 1], t * proj[w * 3 + 2]]
            })
            .collect();
        assert!(coef.iter().flatten().all(|v| v.is_finite()), "the port's literal path isn't here");
        Spectral { coef, limit: 1000.0 / widest }
    }

    #[inline]
    fn integrate(&self, d: &[Lanes; 3], t: &mut [Lanes]) -> [Lanes; 3] {
        let mut fits = true;
        for c in d {
            for v in c {
                fits &= v.abs() <= self.limit;
            }
        }
        assert!(fits, "the port's literal path isn't here");
        for (t, k) in t.iter_mut().zip(&self.coef) {
            for i in 0..16 {
                t[i] = exp2_near(d[2][i].mul_add(k[2], d[1][i].mul_add(k[1], d[0][i] * k[0])));
            }
        }
        let mut out = [[0.0; 16]; 3];
        for h in 0..2 {
            let mut acc = [[0.0f64; 8]; 3];
            for (t, k) in t.iter().zip(&self.coef) {
                let v: &[f64; 8] = t[h * 8..h * 8 + 8].try_into().unwrap();
                for (a, w) in acc.iter_mut().zip(&k[3..6]) {
                    for i in 0..8 {
                        a[i] = v[i].mul_add(*w, a[i]);
                    }
                }
            }
            for (o, a) in out.iter_mut().zip(&acc) {
                o[h * 8..h * 8 + 8].copy_from_slice(a);
            }
        }
        out
    }
}

struct Print {
    factor: f64,
    preflash: Vec<f64>,
    exposure: f64,
    bw: f64,
}

fn expose_span(p: &Print, s: &Spectral, px: &mut [f32]) {
    let mut t = vec![[0.0f64; 16]; s.coef.len()];
    for block in px.chunks_mut(48) {
        let mut d = [[0.0f64; 16]; 3];
        for (i, v) in block.chunks_exact(3).enumerate() {
            for c in 0..3 {
                d[c][i] = v[c] as f64;
            }
        }
        let mut d = s.integrate(&d, &mut t);
        for (v, preflash) in d.iter_mut().zip(&p.preflash) {
            for x in v.iter_mut() {
                *x = log10_any(floored(*x * p.factor + preflash)) as f32 as f64;
            }
            for x in v.iter_mut() {
                let light = exp10(*x);
                *x = (if *x == f64::INFINITY { f64::INFINITY } else { light }) * p.exposure * p.bw;
            }
            for x in v.iter_mut() {
                *x = log10_any(floored(*x));
            }
        }
        for (i, v) in block.chunks_exact_mut(3).enumerate() {
            for c in 0..3 {
                v[c] = d[c][i] as f32;
            }
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = Path::new(&a[1]);
    let f64s = |n: &str| -> Vec<f64> {
        std::fs::read(dir.join(format!("{n}.f64"))).unwrap().chunks_exact(8).map(|b| f64::from_le_bytes(b.try_into().unwrap())).collect()
    };
    let f32s = |n: &str| -> Vec<f32> {
        std::fs::read(dir.join(format!("{n}.f32"))).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect()
    };
    let text = std::fs::read_to_string(dir.join("params.txt")).unwrap();
    let nums = |key: &str| -> Vec<f64> {
        text.lines().find_map(|l| l.strip_prefix(&format!("{key} "))).unwrap().split(' ').map(|v| v.parse().unwrap()).collect()
    };
    let p = Print {
        factor: nums("print.exposure_factor")[0],
        preflash: nums("print.preflash"),
        exposure: nums("print.exposure")[0],
        bw: nums("color_ref.printing")[0],
    };
    let (cd, base, il, sens) =
        (f64s("film.channel_density"), f64s("film.base_density"), f64s("print.illuminant"), f64s("print.sensitivity"));
    let (input, want) = (f32s("film_density"), f32s("print_log_raw"));
    let mut line = String::from("rust-back");
    for r in 0..a[2].parse::<usize>().unwrap() {
        // The input copy counts, as it does in the Blood timing.
        let t = Instant::now();
        let mut img = input.clone();
        let s = Spectral::new(&cd, &base, &il, &sens);
        img.par_chunks_mut(SPAN).for_each(|px| expose_span(&p, &s, px));
        line.push_str(&format!(" {:.1}", t.elapsed().as_secs_f64() * 1e3));
        if r == 0 {
            let differ = img.iter().zip(&want).filter(|(a, b)| a.to_bits() != b.to_bits()).count();
            let max = img.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            println!("{differ}/{} differ from the engine, max abs {max:e}", want.len());
        }
    }
    println!("{line}");
}
