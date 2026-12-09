//! Prints negative Highlights along one column of a real photograph: the
//! reading going in, coming out, and what a per-pixel curve would give.
//!
//! `cargo run --release -p spektrafilm-cli --example highlights_profile --
//!  <raw> <long edge> <exposure stops> <highlights> <x fraction> <y0 fraction> <y1 fraction>`
use spektrafilm_core::prep::{PrepParams, apply_linear};
use spektrafilm_math::{image::ImageBuf, precision::{from_f64, to_f64}};

fn reading(p: [f64; 3]) -> f64 {
    ((0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]).max(1e-9) / 0.184).log2()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let raw = spektrafilm_io::load_raw(std::path::Path::new(&a[1])).unwrap();
    let long: usize = a[2].parse().unwrap();
    let ev: f64 = a[3].parse().unwrap();
    let h: f32 = a[4].parse().unwrap();
    let (fx, fy0, fy1): (f64, f64, f64) = (a[5].parse().unwrap(), a[6].parse().unwrap(), a[7].parse().unwrap());
    // Box-average down to `long` on the long edge.
    let k = (raw.width.max(raw.height) as usize).div_ceil(long);
    let (w, hh) = (raw.width as usize / k, raw.height as usize / k);
    let mut data = vec![from_f64(0.0); w * hh * 3];
    for y in 0..hh {
        for x in 0..w {
            let mut s = [0.0f64; 3];
            for yy in y * k..(y + 1) * k {
                for xx in x * k..(x + 1) * k {
                    let p = raw.get(xx as u32, yy as u32);
                    for c in 0..3 {
                        s[c] += to_f64(p[c]);
                    }
                }
            }
            for c in 0..3 {
                data[(y * w + x) * 3 + c] = from_f64(s[c] / (k * k) as f64 * ev.exp2());
            }
        }
    }
    let input = ImageBuf::from_data(w as u32, hh as u32, data);
    let mut out = input.clone();
    apply_linear(&mut out, &PrepParams { highlights: h, ..Default::default() }, "sRGB").unwrap();
    let flat = |g: f64| {
        let v = from_f64(0.184 * g.exp2());
        let mut f = ImageBuf::from_data(16, 16, vec![v; 16 * 16 * 3]);
        apply_linear(&mut f, &PrepParams { highlights: h, ..Default::default() }, "sRGB").unwrap();
        reading(f.get(8, 8).map(to_f64))
    };
    let x = (fx * w as f64) as u32;
    println!("frame {w}x{hh}, column {x}");
    for y in (fy0 * hh as f64) as u32..(fy1 * hh as f64) as u32 {
        let i = reading(input.get(x, y).map(to_f64));
        let o = reading(out.get(x, y).map(to_f64));
        println!("{y:5} in {i:+.3} out {o:+.3} per-pixel {:+.3} diff {:+.3}", flat(i), o - flat(i));
    }
}
