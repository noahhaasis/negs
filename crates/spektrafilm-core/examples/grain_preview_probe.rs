//! Renders synthetic frames for checking that a reduced preview predicts the
//! export (`docs/grain-preview-scale.md`). One JSON job per line on stdin:
//!
//! ```json
//! {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {..},
//!  "scene": "grey" | "edge", "export": [6000, 4000], "render": [1980, 1320],
//!  "pixel_scale": 0.33, "cpu": false, "reduce": [[1980, 1320]], "out": "/tmp/name"}
//! ```
//!
//! The scene is made at export size and area-averaged to `render`, as the
//! native helper makes an interactive frame. Every size in `reduce` is written
//! as `<out>-<w>x<h>.f32`, linear RGB area-averaged from the rendered frame.

use serde_json::Value;
use spektrafilm_core::{params::RuntimeParams, pipeline::Pipeline, preview::downsample_area, profile};
use spektrafilm_gpu::{ComputeBackend, cpu_backend::CpuBackend, select_backend};
use spektrafilm_math::{image::ImageBuf, precision::from_f64};
use std::{io::BufRead, path::Path};

/// `patch` over `base`, recursing into objects.
fn merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                merge(b.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// 18 % grey, or an edge 5° off vertical between 6 % and 45 %.
fn scene(name: &str, (w, h): (u32, u32)) -> ImageBuf {
    let mut img = ImageBuf::new(w, h);
    let slope = 5f64.to_radians().tan();
    for (i, px) in img.pixels_mut().enumerate() {
        let v = if name == "edge" {
            let (x, y) = ((i as u32 % w) as f64 + 0.5, (i as u32 / w) as f64 + 0.5);
            let d = x - w as f64 / 2.0 - (y - h as f64 / 2.0) * slope;
            0.06 + 0.39 * (d + 0.5).clamp(0.0, 1.0)
        } else {
            0.18
        };
        px.fill(from_f64(v));
    }
    img
}

fn size(v: &Value) -> (u32, u32) {
    (v[0].as_u64().unwrap() as u32, v[1].as_u64().unwrap() as u32)
}

fn main() {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let gpu = select_backend();
    eprintln!("backend {}", gpu.name());
    for line in std::io::stdin().lock().lines() {
        let job: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let mut params = RuntimeParams::default();
        params.camera.auto_exposure = false;
        params.io.output_cctf_encoding = false;
        let mut v = serde_json::to_value(&params).unwrap();
        merge(&mut v, &job["params"]);
        let params: RuntimeParams = serde_json::from_value(v).unwrap();
        let load = |k: &str| profile::load_profile_by_name(&data, job[k].as_str().unwrap()).unwrap();
        let pipeline = Pipeline::new_with_spectral(load("film"), load("paper"), params, &data)
            .unwrap()
            .with_pixel_scale(job["pixel_scale"].as_f64().unwrap_or(1.0));
        let (export, render) = (size(&job["export"]), size(&job["render"]));
        let mut image = scene(job["scene"].as_str().unwrap(), export);
        if render != export {
            image = downsample_area(&image, render);
        }
        let backend: &dyn ComputeBackend = if job["cpu"] == true { &CpuBackend } else { gpu.as_ref() };
        let started = std::time::Instant::now();
        let out = pipeline.process(image, backend);
        let ms = started.elapsed().as_millis();
        for to in job["reduce"].as_array().unwrap().iter().map(size) {
            let small = if to == render { out.clone() } else { downsample_area(&out, to) };
            let bytes: Vec<u8> = small.data.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(format!("{}-{}x{}.f32", job["out"].as_str().unwrap(), to.0, to.1), bytes).unwrap();
        }
        println!("{} {ms} ms", job["out"].as_str().unwrap());
    }
}
