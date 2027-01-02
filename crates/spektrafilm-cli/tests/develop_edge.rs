//! `--develop-edge`: a small result from a reduced development.
use std::{fs, path::Path, process::Command};

fn mean(image: &image::RgbImage) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for p in image.pixels() {
        for c in 0..3 {
            sum[c] += f64::from(p[c]);
        }
    }
    sum.map(|s| s / (image.width() * image.height()) as f64)
}

#[test]
fn a_reduced_development_looks_like_the_full_one() {
    let directory = std::env::temp_dir().join(format!("spektrafilm-cli-develop-edge-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let input = directory.join("input.png");
    // Ramps, with hard edges and a small light for the halation.
    image::RgbImage::from_fn(900, 600, |x, y| {
        let ramp = |v: u32, n: u32| (20 + 200 * v / n) as u8;
        let light = x.abs_diff(620) < 12 && y.abs_diff(200) < 12;
        if light { image::Rgb([255; 3]) } else { image::Rgb([ramp(x, 900), ramp(y, 600), if (x / 90 + y / 90) % 2 == 0 { 60 } else { 140 }]) }
    })
    .save(&input)
    .unwrap();
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
    let develop = |name: &str, crop: &str, edge: Option<&str>| {
        let output = directory.join(name);
        let mut command = Command::new(env!("CARGO_BIN_EXE_spektrafilm"));
        command.env("SPEKTRAFILM_BACKEND", "cpu").arg("process").arg(&input).arg("--output").arg(&output);
        command.args(["--film", "kodak_portra_400", "--paper", "kodak_portra_endura", "--long-edge", "200", "--crop", crop, "--data-dir"]).arg(&data);
        if let Some(edge) = edge {
            command.args(["--develop-edge", edge]);
        }
        let result = command.output().unwrap();
        let words = String::from_utf8_lossy(&result.stderr).into_owned();
        assert!(result.status.success(), "{words}");
        (image::open(&output).unwrap().to_rgb8(), words)
    };
    // The whole photograph, and half of it: the edge is the crop's.
    // (Sizes that divide evenly: rounding twice can move a side by a pixel.)
    for (crop, edge) in [("0,0,1,1", "600"), ("0.25,0.25,0.5,0.5", "300")] {
        let (full, words) = develop("full.png", crop, None);
        assert!(!words.contains("Developing at"));
        let (reduced, words) = develop("reduced.png", crop, Some(edge));
        assert!(words.contains("Developing at 600x400"), "{words}");
        assert_eq!(full.dimensions(), reduced.dimensions());
        let (a, b) = (mean(&full), mean(&reduced));
        assert!((0..3).all(|c| (a[c] - b[c]).abs() < 1.0), "{crop}: {a:?} {b:?}");
        let square: f64 = full.as_raw().iter().zip(reduced.as_raw()).map(|(a, b)| (f64::from(*a) - f64::from(*b)).powi(2)).sum();
        let rms = (square / full.as_raw().len() as f64).sqrt();
        println!("{crop}: means {a:?} {b:?}, RMS {rms:.2}");
        assert!(rms < 6.0, "{crop}: {rms}");
        // A photograph no larger develops as without it.
        let (same, words) = develop("same.png", crop, Some("900"));
        assert!(!words.contains("Developing at"));
        assert_eq!(full.as_raw(), same.as_raw());
    }
    fs::remove_dir_all(directory).unwrap();
}
