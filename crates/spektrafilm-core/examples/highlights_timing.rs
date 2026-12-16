//! Times Prep's Highlights on a 6000 × 4000 frame.
//!
//! `cargo run --release -p spektrafilm-core --example highlights_timing [H] [color_space]`
use spektrafilm_core::prep::{PrepParams, apply_linear};
use spektrafilm_math::{image::ImageBuf, precision::from_f64};

fn main() {
    let h: f32 = std::env::args().nth(1).map_or(-150.0, |v| v.parse().unwrap());
    let cs = std::env::args().nth(2).unwrap_or_else(|| "sRGB".into());
    let (w, hh) = (6000usize, 4000usize);
    let mut data = Vec::with_capacity(w * hh * 3);
    for y in 0..hh {
        for x in 0..w {
            let s = -3.0 + 8.0 * (1.0 - y as f64 / hh as f64) + 0.5 * ((x as f64) * 0.01).sin();
            let v = 0.184 * s.exp2();
            data.extend_from_slice(&[from_f64(v * 1.1), from_f64(v), from_f64(v * 0.8)]);
        }
    }
    let source = ImageBuf::from_data(w as u32, hh as u32, data);
    let params = PrepParams { highlights: h, ..Default::default() };
    let mut times = Vec::new();
    for _ in 0..6 {
        let mut frame = source.clone();
        let t = std::time::Instant::now();
        apply_linear(&mut frame, &params, &cs).unwrap();
        times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    println!("Highlights {h} ({cs}) on 24 MP: median {:.0} ms, best {:.0} ms", times[3], times[0]);
}
