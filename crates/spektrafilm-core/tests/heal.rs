//! Heal (`spektrafilm_core::heal`): the light it matches, what it leaves
//! alone, and that every way of reading a photograph gets the same repairs.
use spektrafilm_core::{
    heal::{self, Healed, Repair, find_sources},
    tiled_export::ExportSource,
};
use spektrafilm_math::{image::ImageBuf, precision::from_f64};

/// Noise between -1 and 1, the same for the same pixel.
fn noise(x: u32, y: u32, c: usize) -> f64 {
    let mut v = (u64::from(x) << 34) ^ (u64::from(y) << 4) ^ c as u64;
    v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
    ((v ^ (v >> 31)) >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

fn picture(w: u32, h: u32, f: impl Fn(u32, u32, usize) -> f64) -> ImageBuf {
    let mut image = ImageBuf::new(w, h);
    for y in 0..h {
        for x in 0..w {
            image.set(x, y, std::array::from_fn(|c| from_f64(f(x, y, c))));
        }
    }
    image
}

/// `image` with a soft dark speck, as dust on the sensor leaves.
fn dusty(image: &ImageBuf, cx: f64, cy: f64, r: f64) -> ImageBuf {
    let mut out = image.clone();
    for y in 0..image.height {
        for x in 0..image.width {
            let d = (f64::from(x) + 0.5 - cx).hypot(f64::from(y) + 0.5 - cy) / r;
            let light = 1.0 - 0.6 * (1.0 - d * d).max(0.0);
            out.set(x, y, image.get(x, y).map(|v| from_f64(f64::from(v) * light)));
        }
    }
    out
}

fn spot(image: &ImageBuf, x: f64, y: f64, r: f64, source: (f64, f64)) -> Repair {
    let (w, h) = (f64::from(image.width), f64::from(image.height));
    Repair { points: vec![[x / w, y / h]], radius: r / w.max(h), source: [source.0 / w, source.1 / h] }
}

/// The largest relative difference between two pictures of positive light.
fn off(a: &ImageBuf, b: &ImageBuf) -> f64 {
    a.data.iter().zip(&b.data).map(|(a, b)| (f64::from(*a) / f64::from(*b) - 1.0).abs()).fold(0.0, f64::max)
}

#[test]
fn a_speck_heals_to_the_light_around_it() {
    // Flat, and gradients both ways, steeper than a sunset's.
    let grounds: [fn(u32, u32, usize) -> f64; 3] = [
        |_, _, c| 0.2 + 0.1 * c as f64,
        |x, y, c| 0.1 * (f64::from(x) / 150.0 + f64::from(y) / 300.0 * (1.0 + c as f64 * 0.3)).exp2(),
        |x, y, _| 0.1 + f64::from(x) * 0.002 + f64::from(y) * 0.001,
    ];
    for (i, ground) in grounds.into_iter().enumerate() {
        let clean = picture(300, 200, ground);
        let mut image = dusty(&clean, 120.0, 90.0, 14.0);
        assert!(off(&image, &clean) > 0.5);
        let repair = spot(&image, 120.0, 90.0, 17.0, (60.0, 25.0));
        heal::apply(&mut image, &[repair]);
        let worst = off(&image, &clean);
        assert!(worst < 0.006, "ground {i}: {worst}");
    }
}

#[test]
fn colours_outside_srgb_heal_too() {
    // A deep blue sky's red is below zero in linear sRGB.
    let clean = picture(200, 200, |x, _, c| [-0.02, 0.2, 0.7][c] * (f64::from(x) / 300.0).exp2());
    let mut image = dusty(&clean, 100.0, 100.0, 12.0);
    let repair = spot(&image, 100.0, 100.0, 15.0, (-50.0, 10.0));
    heal::apply(&mut image, &[repair]);
    let worst = image.data.iter().zip(&clean.data).map(|(a, b)| f64::from((a - b).abs())).fold(0.0, f64::max);
    assert!(worst < 0.003, "{worst}");
}

/// A patch of sky laid against a roof the source doesn't have stays sky.
#[test]
fn a_dark_edge_does_not_smear_into_the_patch() {
    let image = picture(300, 300, |x, y, c| {
        if y > 160 { [0.02, 0.015, 0.01][c] } else { [0.3, 0.4, 0.7][c] * (f64::from(x) / 900.0).exp2() }
    });
    let mut healed = image.clone();
    // The roof's edge cuts the repair's band, a little into the patch.
    let repair = spot(&image, 150.0, 140.0, 22.0, (70.0, -60.0));
    heal::apply(&mut healed, &[repair]);
    for (x, y) in [(150, 140), (150, 155), (140, 157), (160, 157), (150, 120)] {
        let (a, b) = (f64::from(healed.get(x, y)[1]), f64::from(image.get(x, y)[1]));
        assert!((a / b - 1.0).abs() < 0.03, "{x},{y}: {a} for {b}");
    }
}

#[test]
fn the_patch_keeps_its_noise() {
    let mut image = picture(400, 400, |x, y, c| 0.3 * (1.0 + 0.2 * noise(x, y, c)));
    let untouched = image.clone();
    let repair = spot(&image, 200.0, 200.0, 50.0, (130.0, 20.0));
    heal::apply(&mut image, &[repair]);
    let spread = |image: &ImageBuf| {
        let mut v: Vec<f64> = Vec::new();
        for y in 170..230 {
            for x in 170..230 {
                v.push(f64::from(image.get(x, y)[1]));
            }
        }
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
    };
    let (before, after) = (spread(&untouched), spread(&image));
    assert!((after / before - 1.0).abs() < 0.06, "{before} {after}");
}

fn textured(w: u32, h: u32) -> ImageBuf {
    picture(w, h, |x, y, c| {
        (0.2 + 0.15 * (f64::from(x) / 37.0).sin() * (f64::from(y) / 23.0 + c as f64).cos()) * (1.0 + 0.1 * noise(x, y, c))
    })
}

fn several(image: &ImageBuf) -> Vec<Repair> {
    let long = f64::from(image.width.max(image.height));
    vec![
        spot(image, 300.0, 200.0, 20.0, (70.0, 10.0)),
        // Copies from the repair before it.
        spot(image, 240.0, 190.0, 15.0, (60.0, 10.0)),
        // Over both, across a block's edge, and from past the frame's.
        Repair { points: vec![[0.2, 0.2], [0.6, 0.45], [0.8, 0.3]], radius: 9.0 / long, source: [0.0, -0.3] },
        // Cut by the corner.
        spot(image, 2.0, 1.0, 25.0, (80.0, 60.0)),
        // Off the photograph altogether: nothing to do.
        spot(image, -200.0, 50.0, 10.0, (300.0, 0.0)),
    ]
}

#[test]
fn a_photograph_read_in_pieces_gets_the_same_repairs() {
    let image = textured(900, 700);
    let repairs = several(&image);
    let mut whole = image.clone();
    heal::apply(&mut whole, &repairs);
    assert!(whole.data != image.data);
    let metering = ExportSource::from_image(image.clone()).metering_preview().unwrap();
    let source = ExportSource::from_image(image).healed(&repairs).unwrap();
    for (ox, oy, w, h) in [(0, 0, 900, 700), (0, 0, 500, 400), (230, 150, 333, 101), (870, 0, 30, 700), (511, 511, 2, 2)] {
        let tile = source.extract_rect(ox, oy, w, h).unwrap();
        for y in 0..h {
            for x in 0..w {
                assert_eq!(tile.get(x, y), whole.get(ox + x, oy + y), "{},{} in {ox},{oy}", ox + x, oy + y);
            }
        }
    }
    // Metered as it was taken.
    assert!(source.metering_preview().unwrap().data == metering.data);
}

#[test]
fn repairs_come_off_and_change_without_a_trace() {
    let image = textured(900, 700);
    let mut repairs = several(&image);
    let fresh = |repairs: &[Repair]| {
        let mut image = image.clone();
        heal::apply(&mut image, repairs);
        image.data
    };
    let mut kept = image.clone();
    let mut healed = Healed::default();
    assert!(!healed.set(&mut kept, &[]));
    assert!(kept.data == image.data);
    assert!(healed.set(&mut kept, &repairs));
    assert!(!healed.set(&mut kept, &repairs));
    assert!(kept.data == fresh(&repairs));
    assert!(healed.without(&mut kept, |k| k.data == image.data));
    assert!(kept.data == fresh(&repairs));
    // One in the middle moves its source, and one goes.
    repairs[1].source = [0.1, 0.12];
    repairs.remove(0);
    assert!(healed.set(&mut kept, &repairs));
    assert!(kept.data == fresh(&repairs));
    healed.set(&mut kept, &[]);
    assert!(kept.data == image.data && healed.is_empty() && healed.bytes() == 0);
}

/// Thumbnails read a photograph reduced and heal that: it must show what the
/// whole photograph's repairs, reduced, do.
#[test]
fn a_reduced_photograph_heals_alike() {
    let clean = picture(1200, 800, |x, y, c| (0.2 + 0.05 * c as f64) * ((f64::from(x) + 0.5 * f64::from(y)) / 900.0).exp2());
    let image = dusty(&clean, 400.0, 300.0, 40.0);
    let repairs = [spot(&image, 400.0, 300.0, 46.0, (140.0, -60.0))];
    let mut small = spektrafilm_core::preview::downsample_area(&image, (300, 200));
    heal::apply(&mut small, &repairs);
    let mut whole = image;
    heal::apply(&mut whole, &repairs);
    let worst = off(&small, &spektrafilm_core::preview::downsample_area(&whole, (300, 200)));
    assert!(worst < 0.01, "{worst}");
}

#[test]
fn the_source_is_clean_lines_up_and_lies_inside() {
    let (w, h) = (600.0, 400.0);
    // A skyline falling to the right, a speck on it, and more dust beside it.
    let line = |x: f64| 180.0 + 0.4 * x;
    let clean = picture(600, 400, |x, y, c| {
        let light = if f64::from(y) > line(f64::from(x)) { 0.03 } else { 0.5 };
        light * (1.0 + 0.1 * c as f64) * (1.0 + 0.03 * noise(x, y, c))
    });
    let at = (300.0, line(300.0));
    let mut image = dusty(&dusty(&clean, at.0, at.1, 10.0), at.0 + 40.0, at.1 + 16.0, 8.0);
    let found = find_sources(&image, &[[at.0 / w, at.1 / h]], 13.0 / w, 6);
    assert!(found.len() > 1 && found.windows(2).all(|f| f[0].misfit <= f[1].misfit));
    let best = found[0].source;
    let (dx, dy) = (best[0] * w, best[1] * h);
    assert!((dy - 0.4 * dx).abs() < 1.5, "{dx},{dy} leaves the skyline");
    assert!(dx.hypot(dy) >= 26.0, "{dx},{dy} copies the speck itself");
    assert!((dx - 40.0).hypot(dy - 16.0) > 18.0, "{dx},{dy} copies the other speck");
    let repair = spot(&image, at.0, at.1, 13.0, (dx, dy));
    heal::apply(&mut image, &[repair]);
    for (x, y) in [(300, 290), (300, 310), (295, 292), (306, 310)] {
        let (a, b) = (f64::from(image.get(x, y)[1]), f64::from(clean.get(x, y)[1]));
        assert!((a / b - 1.0).abs() < 0.12, "{x},{y}: {a} for {b}");
    }

    // Sources lie inside the photograph, even for a speck on its edge, and
    // beside a stroke, not along it.
    for points in [vec![[0.999, 0.3]], vec![[0.0, 0.0]], vec![[0.1, 0.2], [0.9, 0.25]]] {
        let found = find_sources(&image, &points, 8.0 / w, 6);
        assert!(!found.is_empty(), "{points:?}");
        for f in found {
            for p in &points {
                let at = [p[0] + f.source[0], p[1] + f.source[1]];
                assert!(at.iter().all(|v| (0.0..=1.0).contains(v)), "{points:?} from {at:?}");
            }
            assert!((f.source[0] * w).hypot(f.source[1] * h) >= 16.0);
        }
    }
}

/// A dead pixel in a floating-point file is a blemish like any other.
#[test]
fn a_pixel_that_is_not_a_number_heals() {
    let mut image = picture(80, 60, |_, _, _| 0.3);
    image.set(40, 30, [from_f64(f64::NAN), from_f64(f64::INFINITY), from_f64(f64::NEG_INFINITY)]);
    let repair = spot(&image, 40.5, 30.5, 4.0, (20.0, 0.0));
    heal::apply(&mut image, &[repair]);
    for c in 0..3 {
        assert!((f64::from(image.get(40, 30)[c]) - 0.3).abs() < 1e-3, "{:?}", image.get(40, 30));
    }
}

#[test]
fn odd_photographs_do_not_panic() {
    let mut holes = textured(64, 48);
    for i in 0..holes.data.len() / 7 {
        holes.data[i * 7] = [from_f64(f64::NAN), from_f64(f64::INFINITY), from_f64(-1.0)][i % 3];
    }
    for mut image in [holes, picture(64, 48, |_, _, _| 0.0), textured(1, 1), textured(3, 900)] {
        for points in [vec![[0.5, 0.5]], vec![[0.0, 0.0], [1.0, 1.0], [1.0, 1.0]], vec![[-0.5, 1.5]]] {
            for radius in [1e-9, 0.01, heal::MAX_RADIUS] {
                let source = find_sources(&image, &points, radius, 4).first().map_or([1.0, -1.0], |f| f.source);
                heal::apply(&mut image, &[Repair { points: points.clone(), radius, source }]);
            }
        }
    }
}

#[test]
fn repairs_are_checked_when_read() {
    let read = |text: &str| serde_json::from_str::<Repair>(text);
    let good = read(r#"{"points": [[0.5, 0.5]], "radius": 0.01, "source": [0.1, 0], "later": 1}"#).unwrap();
    assert_eq!(read(&serde_json::to_string(&good).unwrap()).unwrap(), good);
    for bad in [
        r#"{"points": [], "radius": 0.01, "source": [0.1, 0]}"#,
        r#"{"points": [[0.5, 9]], "radius": 0.01, "source": [0.1, 0]}"#,
        r#"{"points": [[0.5, 0.5]], "radius": 0, "source": [0.1, 0]}"#,
        r#"{"points": [[0.5, 0.5]], "radius": 0.5, "source": [0.1, 0]}"#,
        r#"{"points": [[0.5, 0.5]], "radius": 0.01, "source": [2, 0]}"#,
        r#"{"points": [[0.5, 0.5]], "radius": 0.01}"#,
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
}
