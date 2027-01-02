use super::*;
use rawler::{
    cfa::PlaneColor,
    decoders::Camera,
    pixarray::PixU16,
    rawimage::{BlackLevel, CFAConfig, WhiteLevel},
};

const BLACK: u16 = 512;
const WHITE: u16 = 16383;

/// A camera whose blue lies outside sRGB, as real ones do.
fn camera() -> Camera {
    let mut camera = Camera::new();
    camera.color_matrix.insert(rawler::imgop::xyz::Illuminant::D65, vec![0.75, -0.2, -0.05, -0.4, 1.25, 0.15, -0.05, 0.2, 0.6]);
    camera
}

/// A Bayer frame of `scene(x, y) -> linear camera RGB` (white level 1),
/// clipped at `saturation` of the white level.
fn bayer(width: usize, height: usize, saturation: f32, scene: impl Fn(usize, usize) -> [f32; 3]) -> RawImage {
    let cfa = CFA::new("RGGB");
    let range = f32::from(WHITE - BLACK);
    let data = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            let v = scene(x, y)[cfa.color_at(y, x)].clamp(0.0, saturation);
            BLACK + (v * range).round() as u16
        })
        .collect();
    RawImage::new(
        camera(),
        PixU16::new_with(data, width, height),
        1,
        [2.0, 1.0, 1.6, f32::NAN],
        RawPhotometricInterpretation::Cfa(CFAConfig::new(&cfa, &PlaneColor::new("RGB"))),
        Some(BlackLevel::new(&[BLACK; 4], 2, 2, 1)),
        Some(WhiteLevel::new(vec![u32::from(WHITE)])),
        false,
    )
}

/// A dim background, a white lamp blown in all channels and a blue light
/// blown only in blue, each with a soft glow for the correction to learn
/// from.
fn scene(x: usize, y: usize) -> [f32; 3] {
    let glow = |cx: f32, cy: f32, r: f32| {
        let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
        (1.0 - (d - r).max(0.0) / 12.0).max(0.0)
    };
    let base = [0.05, 0.08, 0.06];
    let lamp = glow(30.0, 30.0, 10.0);
    let blue = glow(90.0, 40.0, 9.0);
    [base[0] + 2.0 * lamp + 0.05 * blue, base[1] + 2.0 * lamp + 0.15 * blue, base[2] + 2.0 * lamp + 3.0 * blue]
}

fn develop(raw: RawImage) -> spektrafilm_math::image::ImageBuf {
    crate::develop_decoded(raw, Default::default()).unwrap()
}

fn pixel(img: &spektrafilm_math::image::ImageBuf, x: usize, y: usize) -> [f32; 3] {
    let i = (y * img.width as usize + x) * 3;
    std::array::from_fn(|c| spektrafilm_math::precision::to_f32(img.data[i + c]))
}

fn spread(p: [f32; 3]) -> f32 {
    p.iter().copied().fold(f32::MIN, f32::max) - p.iter().copied().fold(f32::MAX, f32::min)
}

#[test]
fn a_blown_white_lamp_turns_neutral_not_magenta() {
    let img = develop(bayer(128, 72, 1.0, scene));
    for (x, y) in [(30, 30), (27, 33), (33, 28)] {
        let p = pixel(&img, x, y);
        assert!(spread(p) < 1e-3 * p[1], "({x},{y}) {p:?}");
        assert!(p[1] > 1.5, "({x},{y}) {p:?}");
    }
}

/// Issue #49: the core of a blue light, clipped in blue only, stays blue and
/// bright: never black, never grey.
#[test]
fn a_blown_blue_light_keeps_its_colour() {
    let img = develop(bayer(128, 72, 1.0, scene));
    let p = pixel(&img, 90, 40);
    assert!(p[2] > 1.0, "{p:?}");
    assert!(p[2] > 2.0 * p[0].max(p[1]), "{p:?}");
}

#[test]
fn unclipped_photosites_are_only_balanced() {
    let raw = bayer(128, 72, 1.0, scene);
    let hl = Highlights::new(&raw, Default::default(), &[]);
    assert!(hl.recon.is_some());
    let mut scaled = raw.clone();
    scaled.apply_scaling().unwrap();
    let RawImageData::Float(before) = scaled.data.clone() else { unreachable!() };
    hl.develop_full(&mut scaled, &[], false);
    let RawImageData::Float(after) = scaled.data else { unreachable!() };
    let cfa = CFA::new("RGGB");
    let mut changed = 0;
    for (i, (&b, &a)) in before.iter().zip(&after).enumerate() {
        let (x, y) = (i % raw.width, i / raw.width);
        let balanced = b * raw.wb_coeffs[cfa.color_at(y, x)];
        if b < CLIP {
            assert_eq!(a, balanced, "({x},{y})");
        } else {
            assert!(a >= balanced, "({x},{y}) {a} < {balanced}");
            changed += (a > balanced) as usize;
        }
    }
    assert!(changed > 0);
}

/// LibRaw gives many Nikons a white level 3 % above where the sensor
/// saturates; the clipped photosites pile up there and are found.
#[test]
fn saturation_below_the_white_level_is_found() {
    let raw = bayer(128, 72, 0.969, scene);
    let hl = Highlights::new(&raw, Default::default(), &[]);
    for c in 0..3 {
        assert!((hl.clip[c] - CLIP * 0.969).abs() < 0.003, "{c}: {}", hl.clip[c]);
    }
    let p = pixel(&develop(raw), 30, 30);
    assert!(spread(p) < 1e-3 * p[1], "{p:?}");
}

fn bin(v: f32) -> usize {
    ((v - HIST_FROM) / (HIST_TO - HIST_FROM) * HIST_BINS as f32) as usize
}

#[test]
fn a_smooth_bright_gradient_is_not_mistaken_for_clipping() {
    let mut hist = [0u32; HIST_BINS];
    for (b, h) in hist.iter_mut().enumerate() {
        *h = 2000u32.saturating_sub(2 * b as u32);
    }
    assert_eq!(clip_level(&hist), None);
    // A bright, unclipped wall makes a peak, with values above it.
    for b in bin(0.8)..bin(0.86) {
        hist[b] += 3000;
    }
    assert_eq!(clip_level(&hist), None);
}

#[test]
fn the_clip_pile_is_found_sharp_spread_and_above_white() {
    let mut hist = [0u32; HIST_BINS];
    for (b, h) in hist.iter_mut().enumerate().take(bin(1.0)) {
        *h = 1000 - b as u32;
    }
    let mut sharp = hist;
    sharp[bin(0.981)] = 50_000;
    let c = clip_level(&sharp).unwrap();
    assert!((CLIP * 0.982 - c).abs() < 1e-3, "{c}");
    // Spread over 2 %, as resampled and lossy data have it, nothing above:
    // from its edge.
    let mut spread = hist;
    spread[bin(0.952)..].fill(0);
    for (i, b) in (bin(0.952)..bin(0.976)).enumerate() {
        spread[b] += 4_000 + 400 * (12 - (i as i32 - 12).abs()) as u32;
    }
    let c = clip_level(&spread).unwrap();
    assert!((0.95..0.957).contains(&c), "{c}");
    // Above the white level.
    let mut above = hist;
    above[bin(1.059)] = 80_000;
    let c = clip_level(&above).unwrap();
    assert!((CLIP * 1.06 - c).abs() < 1e-3, "{c}");
}

#[test]
fn nothing_clipped_is_left_alone() {
    let raw = bayer(64, 48, 1.0, |_, _| [0.4, 0.5, 0.3]);
    assert!(Highlights::new(&raw, Default::default(), &[]).recon.is_none());
}

#[test]
fn tiny_and_odd_frames_do_not_panic() {
    for (w, h) in [(1, 1), (2, 2), (3, 5), (7, 7), (9, 4)] {
        let _ = crate::develop_decoded(bayer(w, h, 1.0, |_, _| [2.0, 2.0, 2.0]), Default::default());
    }
}

#[test]
fn the_estimate_is_in_the_chosen_white_balance() {
    let recon = Recon { chroma: [0.0; 3], white: [10.0; 3], correction: [0.5, 1.0, 2.0] };
    // Neutral in the chosen balance: red at 2 and blue at 0.5 read as 1.
    assert!((linear_reference([2.0, 1.0, 0.5], 1, recon.correction) - 1.0).abs() < 1e-5);
    assert!((linear_estimate([2.0, 0.2, 0.5], 1, 0b010, recon) - 1.0).abs() < 1e-5);
    assert_eq!(linear_estimate([1.0, 2.0, 3.0], 0, 0b111, recon), 3.0);
}

/// One clipped colour leaves the colour known; a second one clipping makes
/// it unknown, gradually.
#[test]
fn colour_becomes_unknown_with_the_second_clipped_colour() {
    let white = [2.0, 1.0, 1.5];
    assert_eq!(unknown(0b100, [0.1, 0.1, 1.5], white), 0.0);
    assert_eq!(unknown(0b110, [0.1, 1.0, 1.5], white), 1.0);
    assert_eq!(unknown(0b111, [2.0, 1.0, 1.5], white), 1.0);
    let ramp: Vec<f32> = [0.85, 0.9, 0.95, 0.99, 1.0].iter().map(|&g| unknown(0b100, [0.1, g, 1.5], white)).collect();
    assert!(ramp.windows(2).all(|w| w[0] <= w[1]), "{ramp:?}");
    assert_eq!(ramp[0], 0.0);
    assert!((ramp[4] - 1.0).abs() < 1e-6);
}

/// An overcast sky blown in green and blue, red below its clip: the
/// colour is unknown and red, the one value known, is above both bounds,
/// so the sky turns neutral, not the bounds' peach.
#[test]
fn a_sky_blown_in_two_channels_turns_neutral() {
    let recon = Recon { chroma: [0.6, 0.0, -0.1], white: [1.95, 0.987, 1.17], correction: [1.0; 3] };
    let p = [1.6, 1.059, 1.25];
    let out: Vec<f32> = (0..3).map(|c| if c == 0 { p[0] } else { linear_estimate(p, c, 0b110, recon) }).collect();
    assert!(out.iter().all(|&v| (v - 1.6).abs() < 1e-6), "{out:?}");
}

#[test]
fn dilation_reaches_a_7x7_neighbourhood_without_its_corners() {
    let mut n = 1u32;
    for (w, h) in [(1, 1), (1, 9), (2, 3), (4, 4), (9, 1), (7, 7), (31, 23)] {
        let mask: Vec<u8> = (0..w * h)
            .map(|_| {
                n = n.wrapping_mul(1664525).wrapping_add(1013904223);
                if n >> 28 == 0 { (n >> 20) as u8 & 7 } else { 0 }
            })
            .collect();
        let expected: Vec<u8> = (0..w * h)
            .map(|i| {
                let near = |j: &usize| {
                    let (dx, dy) = ((j % w).abs_diff(i % w), (j / w).abs_diff(i / w));
                    dx <= 3 && dy <= 3 && dx + dy < 6
                };
                (0..w * h).filter(near).fold(0, |m, j| m | mask[j])
            })
            .collect();
        assert_eq!(dilate(&mask, w, h), expected, "{w}x{h}");
    }
}
