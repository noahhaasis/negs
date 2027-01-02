use spektrafilm_core::{params::RuntimeParams, pipeline::Pipeline, profile};
use spektrafilm_math::image::ImageBuf;
// zz_gpu <f32> w h reps film... ; prints median ms and a hash of the output
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (w, h): (u32, u32) = (a[2].parse().unwrap(), a[3].parse().unwrap());
    let raw = std::fs::read(&a[1]).unwrap();
    let v: Vec<f32> = raw[..(w * h * 12) as usize].chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    let img = ImageBuf::from_data(w, h, v);
    let data = std::path::Path::new("data");
    let load = |n: &str| profile::load_profile_by_name(data, n).unwrap();
    let gpu = spektrafilm_gpu::select_backend();
    for film in &a[5..] {
        let (film, scan) = film.strip_suffix("+scan").map_or((film.as_str(), false), |f| (f, true));
        let mut p = RuntimeParams::default();
        p.io.scan_film = scan;
        let pipe = Pipeline::new_with_spectral(load(film), load("kodak_portra_endura"), p, data).unwrap();
        let mut t = vec![];
        let mut out = None;
        for _ in 0..a[4].parse::<usize>().unwrap() {
            let c = img.clone();
            let s = std::time::Instant::now();
            let r = pipe.process_with_backend(c, gpu.as_ref());
            t.push(s.elapsed().as_secs_f64() * 1e3);
            assert_ne!(r.1, "cpu");
            out = Some(r.0);
        }
        let out = out.unwrap();
        let hash = out.data.iter().fold(0xcbf29ce484222325u64, |h, v| (h ^ v.to_bits() as u64).wrapping_mul(0x100000001b3));
        if let Ok(p) = std::env::var("OUT") {
            std::fs::write(format!("{p}-{film}.f32"), out.data.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
        }
        t.sort_by(f64::total_cmp);
        println!("{film:<24} median {:7.1} min {:7.1} hash {hash:016x}", t[t.len() / 2], t[0]);
    }
}
