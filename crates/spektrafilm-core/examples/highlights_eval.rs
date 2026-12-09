//! Measures negative Highlights on synthetic scenes, in stops:
//!
//! - wedge: a ramp from -8 to +12 stops over mid grey must come out rising;
//! - halo: next to a step from a dark region to a bright one, how far each
//!   pixel's change differs from what a flat field at its level gets, and
//!   over how many pixels the difference is over 0.05 stops;
//! - line: the same around thin dark lines (branches, wires) on a sky;
//! - texture: how much of a sky's ±0.25-stop texture survives, against the
//!   flattening a per-pixel curve would give;
//! - scale: a 6000 px frame and a 1500 px one of the same scene, the large
//!   one's change averaged down, so a preview shows what the export does.
//!
//! `cargo run --release -p spektrafilm-core --example highlights_eval [H]`
use spektrafilm_core::prep::{PrepParams, apply_linear};
use spektrafilm_math::{image::ImageBuf, precision::{from_f64, to_f64}};

const GREY: f64 = 0.184;

fn frame(w: usize, h: usize, stops: impl Fn(usize, usize) -> f64) -> ImageBuf {
    let mut data = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let v = from_f64(GREY * stops(x, y).exp2());
            data.extend_from_slice(&[v, v, v]);
        }
    }
    ImageBuf::from_data(w as u32, h as u32, data)
}

fn run(image: &ImageBuf, h: f32) -> ImageBuf {
    let mut out = image.clone();
    let p = PrepParams { highlights: h, ..Default::default() };
    apply_linear(&mut out, &p, "sRGB").unwrap();
    out
}

fn stops_at(image: &ImageBuf, x: usize, y: usize) -> f64 {
    (to_f64(image.get(x as u32, y as u32)[1]) / GREY).log2()
}

/// What a flat field at `level` stops comes out as.
fn flat(level: f64, h: f32) -> f64 {
    stops_at(&run(&frame(64, 64, |_, _| level), h), 32, 32)
}

fn main() {
    let h: f32 = std::env::args().nth(1).map_or(-150.0, |v| v.parse().unwrap());
    println!("Highlights {h}");

    // Wedge.
    let (w, rows) = (4096, 64);
    let wedge = frame(w, rows, |x, _| -8.0 + 20.0 * x as f64 / (w - 1) as f64);
    let out = run(&wedge, h);
    let y = rows / 2;
    let mut worst = f64::INFINITY;
    for x in 1..w {
        worst = worst.min(stops_at(&out, x, y) - stops_at(&out, x - 1, y));
    }
    println!("wedge: smallest step {worst:+.5} stops (must be > 0)");
    print!("transfer:");
    for g in [-2.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0] {
        print!("  {g:+}→{:+.2}", flat(g, h));
    }
    println!();

    // Halo at a step, and around thin lines.
    for (name, dark, bright) in [
        ("step -3|+4", -3.0, 4.0),
        ("step 0|+4", 0.0, 4.0),
        ("step +1|+6", 1.0, 6.0),
        ("soft step +2|+3", 2.0, 3.0),
        ("soft step +2.5|+4", 2.5, 4.0),
        ("soft step +3|+5", 3.0, 5.0),
        ("soft step -0.5|+1.5", -0.5, 1.5),
    ] {
        let (w, rows) = (6000, 400);
        let scene = frame(w, rows, |x, _| if x < w / 2 { dark } else { bright });
        let out = run(&scene, h);
        let want = [flat(dark, h) - dark, flat(bright, h) - bright];
        let (mut peak, mut width) = (0.0f64, 0);
        for x in w / 2 - 300..w / 2 + 300 {
            let level = if x < w / 2 { dark } else { bright };
            let err = (stops_at(&out, x, rows / 2) - level) - want[usize::from(x >= w / 2)];
            peak = peak.max(err.abs());
            width += usize::from(err.abs() > 0.05);
        }
        println!("halo {name}: worst {peak:.3} stops, {width} px over 0.05");
    }
    {
        let (w, rows) = (6000, 400);
        let scene = frame(w, rows, |x, _| if x % 150 < 3 { -3.0 } else { 4.0 });
        let out = run(&scene, h);
        let want = [flat(-3.0, h) + 3.0, flat(4.0, h) - 4.0];
        let (mut dark, mut bright) = (0.0f64, 0.0f64);
        for x in 1500..4500 {
            let line = x % 150 < 3;
            let level = if line { -3.0 } else { 4.0 };
            let err = (stops_at(&out, x, rows / 2) - level) - want[usize::from(!line)];
            if line { dark = dark.max(err.abs()) } else { bright = bright.max(err.abs()) }
        }
        println!("lines 3 px -3 on +4: lines off by {dark:.3}, sky off by {bright:.3} stops");
    }

    // A soft edge, as a defocused ridge against the sky: the profile across
    // it must keep rising (no bright or dark line along it).
    for (dark, bright, width) in [(-1.0, 3.0, 8.0), (-1.0, 3.0, 30.0), (0.0, 4.0, 12.0), (1.5, 3.5, 20.0), (-2.0, 5.0, 16.0), (0.5, 3.5, 60.0)] {
        let (w, rows) = (6000, 200);
        let scene = frame(w, rows, |x, _| {
            let t = ((x as f64 - w as f64 / 2.0) / width).tanh() * 0.5 + 0.5;
            dark + (bright - dark) * t
        });
        let out = run(&scene, h);
        let mut worst = f64::INFINITY;
        let mut off = 0.0f64;
        for x in w / 2 - 400..w / 2 + 400 {
            worst = worst.min(stops_at(&out, x + 1, rows / 2) - stops_at(&out, x, rows / 2));
            off = off.max((stops_at(&out, x, rows / 2) - flat(stops_at(&scene, x, rows / 2), h)).abs());
        }
        println!("soft edge {dark:+}..{bright:+} over {width} px: smallest step {worst:+.4} stops (must be > 0), off a per-pixel curve by up to {off:.3}");
    }
    // Texture, fine and cloud-sized.
    for (amp, period) in [(0.25, 24.0), (0.5, 24.0), (0.5, 300.0), (1.0, 300.0)] {
        let (w, rows) = (6000, 400);
        let base = 4.0;
        let scene = frame(w, rows, |x, _| base + amp * (x as f64 * std::f64::consts::TAU / period).sin());
        let out = run(&scene, h);
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        for x in 2400..2400 + 2 * period as usize {
            let s = stops_at(&out, x, rows / 2);
            lo = lo.min(s);
            hi = hi.max(s);
        }
        let global = flat(base + amp, h) - flat(base - amp, h);
        println!(
            "texture ±{amp} every {period} px at +{base}: keeps {:.0} % (a per-pixel curve keeps {:.0} %)",
            100.0 * (hi - lo) / (2.0 * amp),
            100.0 * global / (2.0 * amp)
        );
    }

    // A sky's slow gradient, two to six stops over grey across the frame:
    // the change must follow it smoothly, no steps from the grid.
    {
        let (w, rows) = (6000, 64);
        let scene = frame(w, rows, |x, _| 2.0 + 4.0 * x as f64 / (w - 1) as f64);
        let out = run(&scene, h);
        let (mut worst_curve, mut worst_err) = (0.0f64, 0.0f64);
        let d = |x: usize| stops_at(&out, x, rows / 2) - stops_at(&scene, x, rows / 2);
        for x in 1..w - 1 {
            worst_curve = worst_curve.max((d(x + 1) - 2.0 * d(x) + d(x - 1)).abs());
        }
        for x in (0..w).step_by(50) {
            let level = stops_at(&scene, x, rows / 2);
            worst_err = worst_err.max((d(x) - (flat(level, h) - level)).abs());
        }
        println!("gradient +2..+6: off a flat field by at most {worst_err:.3} stops; largest bend {worst_curve:.6} stops/px²");
    }
    // Noise on a sky: the grain must stay grain, at its own strength.
    {
        let (w, rows) = (2000, 400);
        let mut seed = 0x9e3779b97f4a7c15u64;
        let mut noise = move || {
            // Box-Muller from a xorshift.
            let mut u = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 11) as f64 / (1u64 << 53) as f64 };
            let (a, b) = (u().max(1e-12), u());
            (-2.0 * a.ln()).sqrt() * (std::f64::consts::TAU * b).cos()
        };
        let levels: Vec<f64> = (0..w * rows).map(|_| 4.0 + 0.15 * noise()).collect();
        let scene = frame(w, rows, |x, y| levels[y * w + x]);
        let out = run(&scene, h);
        let sd = |img: &ImageBuf| {
            let v: Vec<f64> = (0..w * rows).map(|i| stops_at(img, i % w, i / w)).collect();
            let m = v.iter().sum::<f64>() / v.len() as f64;
            (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt()
        };
        println!("noise 0.15 stops at +4: comes out {:.3} stops", sd(&out) / sd(&scene) * 0.15);
    }

    // Preview against export.
    {
        let scene = |x: f64, y: f64| {
            // Sky over a hill with trees: soft gradient, a ridge, blobs.
            let ridge = 0.55 + 0.08 * (x * 9.0).sin() + 0.03 * (x * 41.0).sin();
            if y < ridge {
                3.0 + 2.0 * (1.0 - y / ridge) + 0.3 * ((x * 60.0).sin() * (y * 50.0).cos())
            } else {
                -2.0 + 0.8 * ((x * 80.0).sin() + (y * 70.0).cos())
            }
        };
        let (bw, bh) = (6000usize, 4000usize);
        let big = frame(bw, bh, |x, y| scene(x as f64 / bw as f64, y as f64 / bh as f64));
        let big_out = run(&big, h);
        let k = 4;
        let (sw, sh) = (bw / k, bh / k);
        // The small frame is the big one averaged down, as a preview is made.
        let mut small = ImageBuf::from_data(sw as u32, sh as u32, vec![from_f64(0.0); sw * sh * 3]);
        let mut big_delta = vec![0.0f64; sw * sh];
        for sy in 0..sh {
            for sx in 0..sw {
                let (mut sum_in, mut sum_out) = (0.0, 0.0);
                for y in sy * k..(sy + 1) * k {
                    for x in sx * k..(sx + 1) * k {
                        sum_in += to_f64(big.get(x as u32, y as u32)[1]);
                        sum_out += to_f64(big_out.get(x as u32, y as u32)[1]);
                    }
                }
                let i = (sy * sw + sx) * 3;
                let v = from_f64(sum_in / (k * k) as f64);
                small.data[i..i + 3].copy_from_slice(&[v, v, v]);
                big_delta[sy * sw + sx] = (sum_out / sum_in).log2();
            }
        }
        let small_out = run(&small, h);
        let mixed: Vec<bool> = (0..sw * sh)
            .map(|i| {
                let (sx, sy) = (i % sw, i / sw);
                let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
                for y in sy * k..(sy + 1) * k {
                    for x in sx * k..(sx + 1) * k {
                        let s = stops_at(&big, x, y);
                        lo = lo.min(s);
                        hi = hi.max(s);
                    }
                }
                hi - lo > 0.5
            })
            .collect();
        let mut diffs: Vec<f64> = (0..sw * sh)
            .filter(|&i| !mixed[i])
            .map(|i| {
                let (x, y) = ((i % sw) as u32, (i / sw) as u32);
                ((to_f64(small_out.get(x, y)[1]) / to_f64(small.get(x, y)[1])).log2() - big_delta[i]).abs()
            })
            .collect();
        diffs.sort_by(f64::total_cmp);
        let mean = diffs.iter().sum::<f64>() / diffs.len() as f64;
        println!(
            "preview 1500 vs export 6000, blocks of one region ({} % of them): mean {mean:.3}, 99th {:.3}, worst {:.3} stops",
            100 * diffs.len() / (sw * sh),
            diffs[diffs.len() * 99 / 100],
            diffs[diffs.len() - 1]
        );
    }
}
