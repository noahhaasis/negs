//! Edge-case references for the Blood port's filming part (`blood-wip/filming`):
//! `blood_filming <default-ref-dir> <out-dir>`. Tiny, odd-sized and non-finite
//! inputs through the upsampler, metering, boost, blurs, halation, unsharp
//! mask and the diffusion filter.
use spektrafilm_core::stages::filming::{self, METERING_METHODS};
use spektrafilm_gpu::cpu_backend::CpuBackend;
use spektrafilm_math::colorspace::RgbColourspace;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::spectral::{self, TcLut};
use spektrafilm_model::diffusion::{self, DiffusionFilter};
use std::path::{Path, PathBuf};

fn rng(s: &mut u64) -> f32 {
    *s ^= *s << 13;
    *s ^= *s >> 7;
    *s ^= *s << 17;
    (*s >> 40) as f32 / (1u32 << 24) as f32
}

/// Scene-like values in [0, 1.2] with a few bright ones; `dirty` adds
/// negatives, zeros, huge values, infinities and NaN.
fn image(w: u32, h: u32, dirty: u8) -> ImageBuf {
    let mut s = 88172645463325252u64 ^ (w as u64 * 1009 + h as u64);
    let mut data: Vec<f32> = (0..(w * h * 3))
        .map(|_| {
            let v = rng(&mut s);
            let p = rng(&mut s);
            if p < 0.02 { v * 40.0 } else { v * v * 1.2 }
        })
        .collect();
    let n = data.len();
    if dirty >= 1 {
        for (i, v) in [(1, -0.5f32), (5, 0.0), (7, -0.0), (11, 1e-30), (13, -3.0), (17, 1e6)] {
            data[(i * 7) % n] = v;
        }
    }
    if dirty == 2 {
        data[n / 2] = f32::NAN;
    }
    if dirty == 3 {
        data[n / 3] = f32::INFINITY;
        data[n - 1] = f32::NEG_INFINITY;
    }
    ImageBuf::from_data(w, h, data)
}

fn f64s(path: &Path) -> Vec<f64> {
    std::fs::read(path).unwrap().chunks_exact(8).map(|b| f64::from_le_bytes(b.try_into().unwrap())).collect()
}

fn nums(params: &str, key: &str) -> Vec<f64> {
    params
        .lines()
        .find_map(|l| l.strip_prefix(&format!("{key} ")))
        .unwrap_or_else(|| panic!("{key}"))
        .split(' ')
        .map(|v| v.parse().unwrap())
        .collect()
}

struct Out {
    dir: PathBuf,
    list: String,
}

impl Out {
    fn f32s(&mut self, name: &str, v: &[f32]) {
        std::fs::write(self.dir.join(format!("{name}.f32")), v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
    }
    fn img(&mut self, name: &str, v: &ImageBuf) {
        self.list.push_str(&format!("{name} {} {}\n", v.width, v.height));
        self.f32s(name, &v.data);
    }
}

/// `time <ref-dir>`: the metering of that reference's input, which
/// `blood_ref time` doesn't include.
fn time(reference: &Path) {
    let params = std::fs::read_to_string(reference.join("params.txt")).unwrap();
    let size = nums(&params, "size");
    let data: Vec<f32> = std::fs::read(reference.join("in.f32")).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    let img = ImageBuf::from_data(size[0] as u32, size[1] as u32, data);
    let mat = |k: &str| -> [[f64; 3]; 3] {
        let v = nums(&params, k);
        std::array::from_fn(|r| std::array::from_fn(|c| v[3 * r + c]))
    };
    let (m, adapt) = (mat("input.rgb_to_xyz"), mat("input.adapt"));
    let size = nums(&params, "tc_lut.size")[0] as usize;
    let lut = TcLut { data: f64s(&reference.join("tc_lut.f64")), size, channels: 3 };
    let method = params.lines().find_map(|l| l.strip_prefix("autoexposure.method ")).unwrap().to_string();
    print!("meter");
    for _ in 0..7 {
        let t = std::time::Instant::now();
        let preview = filming::metering_preview(&img);
        let raw = spectral::hanatos2025_rgb_to_raw_prepared(&preview, &lut, &m, &adapt, true);
        let ev = filming::measure_raw_autoexposure_ev(&raw, &method, 1.0);
        print!(" {:.3}", t.elapsed().as_secs_f64() * 1e3);
        std::hint::black_box(ev);
    }
    println!();
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a[1] == "time" {
        return time(Path::new(&a[2]));
    }
    let reference = PathBuf::from(&a[1]);
    let mut out = Out { dir: PathBuf::from(&a[2]), list: String::new() };
    std::fs::create_dir_all(&out.dir).unwrap();
    let params = std::fs::read_to_string(reference.join("params.txt")).unwrap();
    let mat = |k: &str| -> [[f64; 3]; 3] {
        let v = nums(&params, k);
        std::array::from_fn(|r| std::array::from_fn(|c| v[3 * r + c]))
    };
    let (m, adapt) = (mat("input.rgb_to_xyz"), mat("input.adapt"));
    let size = nums(&params, "tc_lut.size")[0] as usize;
    let lut = TcLut { data: f64s(&reference.join("tc_lut.f64")), size, channels: 3 };
    let cpu = CpuBackend;
    let mut evs = String::new();

    // Input decoding of every colourspace.
    let ramp: Vec<f32> = (-200..2000).map(|i| i as f32 / 977.0).chain([0.040449936, 0.181, 0.02740668, f32::NAN, f32::INFINITY, -f32::INFINITY, -0.0]).collect();
    out.f32s("ramp", &ramp);
    for (i, name) in ["sRGB", "DCI-P3", "Display P3", "Adobe RGB (1998)", "ITU-R BT.2020", "ProPhoto RGB", "ACES2065-1", "ACEScg", "DaVinci Wide Gamut", "V-Gamut"]
        .iter()
        .enumerate()
    {
        let c = RgbColourspace::input(name).cctf;
        out.f32s(&format!("decode{i}"), &ramp.iter().map(|&v| c.decode(v as f64) as f32).collect::<Vec<_>>());
    }

    for (w, h) in [(1u32, 1u32), (5, 3), (17, 400), (333, 217), (600, 2)] {
        for dirty in 0..4u8 {
            let tag = format!("{w}x{h}d{dirty}");
            let img = image(w, h, dirty);
            out.img(&format!("in_{tag}"), &img);
            for (g, guard) in [true, false].into_iter().enumerate() {
                out.img(&format!("raw{g}_{tag}"), &spectral::hanatos2025_rgb_to_raw_prepared(&img, &lut, &m, &adapt, guard));
            }
            // Metering: the preview, and every method on the image as a field.
            // Rust panics on an all-NaN image's empty clamp range.
            let preview = filming::metering_preview(&img);
            out.img(&format!("preview_{tag}"), &preview);
            for method in METERING_METHODS.iter().chain(&["bogus"]) {
                let ev = filming::measure_raw_autoexposure_ev(&preview, method, 1.0);
                evs.push_str(&format!("{tag} {method} {:?}\n", ev));
            }
            // Boost.
            for (i, (ev, range, protect)) in [(1.5, 0.3f32 as f64, 4.0), (2.0, 0.5, -2.0)].into_iter().enumerate() {
                out.img(&format!("boost{i}_{tag}"), &diffusion::boost_highlights(&img, ev, range, protect));
            }
            for (i, (um, px)) in [(6.0f32, 2.0f32), (6.0, 12.0), (6.0, 1.0)].into_iter().enumerate() {
                out.img(&format!("blur{i}_{tag}"), &diffusion::apply_gaussian_blur_um(&img, um, px, &cpu));
            }
            for (i, (sigma, amount)) in [(0.7f32, 0.7f32), (4.0, 1.0), (0.0, 1.0), (1.3, 0.0)].into_iter().enumerate() {
                out.img(&format!("usm{i}_{tag}"), &diffusion::apply_unsharp_mask(img.clone(), sigma, amount, &cpu));
            }
            // Halation with the reference's settings at three pixel pitches.
            let v3 = |k: &str| -> [f64; 3] { nums(&params, k).try_into().unwrap() };
            for (i, px) in [83.33f32, 14.583333, 3.0].into_iter().enumerate() {
                let hal = nums(&params, "halation.scatter");
                let hh = nums(&params, "halation.halation");
                let b = nums(&params, "halation.bounces");
                let res = diffusion::apply_halation_um(
                    &img, px, hal[0], hal[1], v3("halation.scatter_core_um"), v3("halation.scatter_tail_um"),
                    v3("halation.scatter_tail_weight"), hh[0], hh[1], v3("halation.strength"),
                    v3("halation.first_sigma_um"), b[0] as u32, b[1], true, &cpu);
                out.img(&format!("hal{i}_{tag}"), &res);
            }
            // Diffusion (Rust panics below a 2-pixel short side).
            if w.min(h) >= 2 {
                for (i, (family, px)) in [("black_pro_mist", 83.33), ("cinebloom", 14.0), ("glimmerglass", 40.0), ("pro_mist", 200.0)]
                    .into_iter()
                    .enumerate()
                {
                    let df = DiffusionFilter {
                        family,
                        strength: [0.5, 1.0, 2.0, 0.125][i],
                        spatial_scale: [1.0, 0.5, 2.0, 1.0][i],
                        halo_warmth: [0.0, 0.5, -1.0, 0.2][i],
                        core_intensity: [1.0, 2.0, 1.0, 0.0][i],
                        core_size: [1.0, 0.7, 1.0, 1.0][i],
                        halo_intensity: [1.0, 1.0, 0.5, 1.0][i],
                        halo_size: [1.0, 1.0, 1.3, 1.0][i],
                        bloom_intensity: [1.0, 1.0, 1.0, 3.0][i],
                        bloom_size: [1.0, 1.0, 0.8, 1.0][i],
                    };
                    out.img(&format!("diff{i}_{tag}"), &diffusion::apply_diffusion_filter_um(&img, &df, px));
                }
            }
        }
    }
    std::fs::write(out.dir.join("list.txt"), &out.list).unwrap();
    std::fs::write(out.dir.join("ev.txt"), &evs).unwrap();
}
