//! Reference blurs and timings for the Blood port's `gauss.blood`:
//! `blood_gauss <out-dir>` writes, `blood_gauss time <w> <h>` times.
use spektrafilm_math::gaussian::{exponential_filter_channel, gaussian_blur_channel};
use std::time::Instant;

fn plane(w: usize, h: usize) -> Vec<f32> {
    let mut s = 88172645463325252u64;
    (0..w * h)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s >> 40) as f32 / (1u32 << 24) as f32
        })
        .collect()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a[1] == "time" {
        let (w, h): (usize, usize) = (a[2].parse().unwrap(), a[3].parse().unwrap());
        let src = plane(w, h);
        for sigma in [0.7f32, 2.5, 12.0] {
            let ms: Vec<String> = (0..7)
                .map(|_| {
                    let t = Instant::now();
                    std::hint::black_box(gaussian_blur_channel(&src, w as u32, h as u32, sigma));
                    format!("{:.1}", t.elapsed().as_secs_f64() * 1e3)
                })
                .collect();
            println!("sigma {sigma} {}", ms.join(" "));
        }
        return;
    }
    let (w, h) = (333usize, 217usize);
    let src = plane(w, h);
    let dir = std::path::Path::new(&a[1]);
    std::fs::create_dir_all(dir).unwrap();
    let put = |n: String, v: &[f32]| {
        std::fs::write(dir.join(n), v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap()
    };
    put("src.f32".into(), &src);
    for s in [0.02f32, 0.7, 0.89, 1.5, 2.9, 3.0, 7.25, 60.0, 400.0] {
        put(format!("g{s}.f32"), &gaussian_blur_channel(&src, w as u32, h as u32, s));
    }
    put("e2.4.f32".into(), &exponential_filter_channel(&src, w as u32, h as u32, 2.4));
}
