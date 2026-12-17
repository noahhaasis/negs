//! Heals places in a photograph and writes before/after crops, plain and at
//! high contrast: `heal_eval PHOTO OUT.png RADIUS_PX CROP_PX x,y [x,y;x,y ...]`.
//! With `clean N` for the places, heals N random places as they are and
//! reports how far the repairs land from the photograph itself.
use spektrafilm_core::heal::{self, Repair};
use spektrafilm_math::image::ImageBuf;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let image = spektrafilm_io::load_image(std::path::Path::new(&args[0]), spektrafilm_io::Formats::Any).unwrap();
    let (w, h) = (image.width as f64, image.height as f64);
    let long = w.max(h);
    let radius: f64 = args[2].parse::<f64>().unwrap() / long;
    if args[4] == "clean" {
        return clean(&image, radius, &args[5..]);
    }
    let half: i64 = args[3].parse::<i64>().unwrap() / 2;
    let strokes: Vec<Vec<[f64; 2]>> = args[4..]
        .iter()
        .map(|s| {
            s.split(';')
                .map(|p| {
                    let (x, y) = p.split_once(',').unwrap();
                    [x.parse().unwrap(), y.parse().unwrap()]
                })
                .collect()
        })
        .collect();
    let mut healed = image.clone();
    let mut repairs = Vec::new();
    for points in &strokes {
        let t = Instant::now();
        let found = heal::find_sources(&healed, points, radius, 5);
        let search = t.elapsed();
        let Some(best) = found.first() else {
            println!("{points:?}: no source");
            continue;
        };
        let repair = Repair { points: points.clone(), radius, source: best.source };
        let t = Instant::now();
        heal::apply(&mut healed, std::slice::from_ref(&repair));
        println!(
            "{:.3},{:.3}: search {:.1} ms, heal {:.1} ms, misfits {:?}, offset {:.0},{:.0} px",
            points[0][0], points[0][1], search.as_secs_f64() * 1e3, t.elapsed().as_secs_f64() * 1e3,
            found.iter().map(|f| (f.misfit * 1000.0).round() / 1000.0).collect::<Vec<_>>(),
            best.source[0] * w, best.source[1] * h,
        );
        repairs.push(repair);
    }
    // Rows of places; before, after, before and after at high contrast.
    let side = 2 * half;
    let mut out = image::RgbImage::new((4 * side) as u32, (side * strokes.len() as i64) as u32);
    for (row, points) in strokes.iter().enumerate() {
        let mid = points[points.len() / 2];
        let (cx, cy) = ((mid[0] * w) as i64, (mid[1] * h) as i64);
        let at = |im: &ImageBuf, x: i64, y: i64| {
            im.get((cx - half + x).clamp(0, w as i64 - 1) as u32, (cy - half + y).clamp(0, h as i64 - 1) as u32)
        };
        let mut lum: Vec<f32> = (0..side * side).map(|i| at(&image, i % side, i / side)[1].max(1e-6)).collect();
        lum.sort_by(f32::total_cmp);
        let middle = lum[lum.len() / 2];
        for (col, im) in [&image, &healed, &image, &healed].into_iter().enumerate() {
            for y in 0..side {
                for x in 0..side {
                    let p = at(im, x, y);
                    let px = if col < 2 {
                        p.map(|v| ((v / middle * 0.25).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8)
                    } else {
                        [(((p[1].max(1e-6) / middle).log2() * 1.6 + 0.5).clamp(0.0, 1.0) * 255.0) as u8; 3]
                    };
                    out.put_pixel((col as i64 * side + x) as u32, (row as i64 * side + y) as u32, image::Rgb(px));
                }
            }
        }
    }
    out.save(&args[1]).unwrap();
    println!("{}", serde_json::to_string(&repairs).unwrap());
}

/// Repairs of clean places: the photograph itself is the right answer.
fn clean(image: &ImageBuf, radius: f64, args: &[String]) {
    let (w, h) = (image.width as f64, image.height as f64);
    let r = radius * w.max(h);
    let count: usize = args[0].parse().unwrap();
    let area: Vec<f64> = args.get(1).map_or(vec![0.0, 0.0, 1.0, 1.0], |a| a.split(',').map(|v| v.parse().unwrap()).collect());
    let mut seed = 7u64;
    let mut random = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as f64 / (1u64 << 31) as f64
    };
    let (mut errors, mut worst, mut negative, mut times) = (Vec::new(), Vec::new(), 0, Vec::new());
    for _ in 0..count {
        let p = [area[0] + random() * (area[2] - area[0]), area[1] + random() * (area[3] - area[1])];
        let t = Instant::now();
        let found = heal::find_sources(image, &[p], radius, 1);
        let Some(best) = found.first() else { continue };
        let mut healed = image.clone();
        times.push(t.elapsed().as_secs_f64() * 1e3);
        heal::apply(&mut healed, &[Repair { points: vec![p], radius, source: best.source }]);
        // Means of small squares, so the grain doesn't count.
        let cell = ((r / 4.0) as i64).max(3);
        let (mut sum, mut n, mut most) = (0.0, 0.0, 0.0f64);
        let mean = |im: &ImageBuf, cx: i64, cy: i64| {
            let mut s = 0.0;
            for y in cy..cy + cell {
                for x in cx..cx + cell {
                    s += im.get(x.clamp(0, w as i64 - 1) as u32, y.clamp(0, h as i64 - 1) as u32)[1] as f64;
                }
            }
            s / (cell * cell) as f64
        };
        for gy in -3..3 {
            for gx in -3..3 {
                let (x, y) = ((p[0] * w) as i64 + gx * cell, (p[1] * h) as i64 + gy * cell);
                let (a, b) = (mean(image, x, y), mean(&healed, x, y));
                if b <= 0.0 && a > 0.0 {
                    negative += 1;
                }
                let e = ((b.max(0.0) + 1e-4) / (a.max(0.0) + 1e-4)).log2();
                sum += e * e;
                n += 1.0;
                most = most.max(e.abs());
            }
        }
        errors.push((f64::sqrt(sum / n), best.misfit, p));
        worst.push(most);
    }
    errors.sort_by(|a, b| a.0.total_cmp(&b.0));
    worst.sort_by(f64::total_cmp);
    times.sort_by(f64::total_cmp);
    let at = |q: f64| ((errors.len() - 1) as f64 * q) as usize;
    println!(
        "n {} rms stops: median {:.4} p90 {:.4} max {:.3} | worst square: median {:.3} p90 {:.3} max {:.3} | below zero {} | search median {:.1} ms",
        errors.len(), errors[at(0.5)].0, errors[at(0.9)].0, errors[at(1.0)].0,
        worst[at(0.5)], worst[at(0.9)], worst[at(1.0)], negative, times[at(0.5)],
    );
    for e in errors.iter().rev().take(4) {
        println!("  worst: {:.3} stops at {:.3},{:.3}, misfit {:.3}", e.0, e.2[0], e.2[1], e.1);
    }
}
