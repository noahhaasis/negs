//! DNGs made tag by tag: what the tags say against what comes out.
use super::*;
use crate::bounded::CompactRawSensor;
use spektrafilm_math::precision::to_f32;

const BLACK: u16 = 1000;
const WHITE: u32 = 11000;

struct Dng {
    /// Tag, TIFF type and value.
    tags: Vec<(u16, u16, Vec<u8>)>,
    data: Vec<u8>,
}

fn shorts(v: &[u16]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn longs(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// RATIONAL or SRATIONAL.
fn rationals(v: &[f64]) -> Vec<u8> {
    v.iter().flat_map(|v| [((v * 10000.0).round() as i32).to_le_bytes(), 10000i32.to_le_bytes()].concat()).collect()
}

const CFA: u16 = 32803;
const LINEAR: u16 = 34892;

impl Dng {
    /// `value(x, y, channel)` of white level 1, in the sensor's coordinates.
    fn new(w: u32, h: u32, channels: u16, photometric: u16, value: impl Fn(u32, u32, usize) -> f64) -> Self {
        let range = f64::from(WHITE) - f64::from(BLACK);
        let sample = |i: u32| {
            let (c, i) = (i % u32::from(channels), i / u32::from(channels));
            BLACK + (value(i % w, i / w, c as usize) * range).round() as u16
        };
        let data = shorts(&(0..w * h * u32::from(channels)).map(sample).collect::<Vec<_>>());
        let mut dng = Self { tags: Vec::new(), data };
        for (tag, kind, value) in [
            (254, 4, longs(&[0])),
            (256, 4, longs(&[w])),
            (257, 4, longs(&[h])),
            (258, 3, shorts(&vec![16; channels.into()])),
            (259, 3, shorts(&[1])),
            (262, 3, shorts(&[photometric])),
            (271, 2, b"Test\0".to_vec()),
            (272, 2, b"Test 1\0".to_vec()),
            (273, 4, longs(&[0])), // where the strip is, set by `bytes`
            (277, 3, shorts(&[channels])),
            (278, 4, longs(&[h])),
            (279, 4, longs(&[dng.data.len() as u32])),
            (50706, 1, vec![1, 4, 0, 0]),
            (50708, 2, b"Test 1\0".to_vec()),
            (50714, 3, shorts(&vec![BLACK; channels.into()])),
            (50717, 4, longs(&[WHITE])),
            (50721, 10, rationals(&[0.7, -0.1, -0.05, -0.2, 1.1, 0.1, 0.05, -0.15, 0.9])),
            (50728, 5, rationals(&[1.0; 3])),
            (50778, 3, shorts(&[21])),
        ] {
            dng.set(tag, kind, value);
        }
        if photometric == CFA {
            dng.pattern(&rawler::CFA::new("RGGB"));
        }
        dng
    }

    fn set(&mut self, tag: u16, kind: u16, value: Vec<u8>) {
        self.tags.retain(|t| t.0 != tag);
        self.tags.push((tag, kind, value));
        self.tags.sort_by_key(|t| t.0);
    }

    fn pattern(&mut self, cfa: &rawler::CFA) {
        self.set(33421, 3, shorts(&[cfa.height as u16, cfa.width as u16]));
        let cells = (0..cfa.height * cfa.width).map(|i| cfa.color_at(i / cfa.width, i % cfa.width) as u8);
        self.set(33422, 1, cells.collect());
    }

    /// ActiveArea, down to the far corner.
    fn active_from(&mut self, left: u32, top: u32, w: u32, h: u32) {
        self.set(50829, 4, longs(&[top, left, h, w]));
    }

    fn bytes(&self) -> Vec<u8> {
        let size = |kind: u16| match kind { 1 | 2 => 1, 3 => 2, 4 => 4, _ => 8 };
        let values = 8 + 2 + self.tags.len() * 12 + 4;
        let (mut directory, mut long) = (Vec::new(), Vec::new());
        let strip = values + self.tags.iter().filter(|t| t.2.len() > 4).map(|t| t.2.len().next_multiple_of(4)).sum::<usize>();
        for (tag, kind, value) in &self.tags {
            directory.extend([shorts(&[*tag, *kind]), longs(&[(value.len() / size(*kind)) as u32])].concat());
            let mut field = if *tag == 273 { longs(&[strip as u32]) } else { value.clone() };
            if field.len() > 4 {
                field = longs(&[(values + long.len()) as u32]);
                long.extend(value);
                long.resize(long.len().next_multiple_of(4), 0);
            }
            field.resize(4, 0);
            directory.extend(field);
        }
        [b"II\x2a\0\x08\0\0\0".to_vec(), shorts(&[self.tags.len() as u16]), directory, vec![0; 4], long, self.data.clone()].concat()
    }

    fn develop(&self) -> ImageBuf {
        load_raw_bytes(&self.bytes(), Default::default()).unwrap()
    }

    /// As a tiled export reads it.
    fn develop_in_tiles(&self) -> ImageBuf {
        let sensor = CompactRawSensor::try_open_bytes(&self.bytes(), Default::default(), Default::default(), 0).unwrap().unwrap();
        let (w, h) = sensor.full_size();
        let mut image = ImageBuf::from_data(w, h, vec![Default::default(); (w * h * 3) as usize]);
        for (x, y) in (0..h).step_by(17).flat_map(|y| (0..w).step_by(23).map(move |x| (x, y))) {
            let (tw, th) = (23.min(w - x), 17.min(h - y));
            let tile = sensor.extract_upright_rect(x, y, tw, th).unwrap();
            for (row, line) in tile.data.chunks_exact(tw as usize * 3).enumerate() {
                let at = ((y as usize + row) * w as usize + x as usize) * 3;
                image.data[at..at + line.len()].copy_from_slice(line);
            }
        }
        image
    }
}

fn pixel(image: &ImageBuf, x: u32, y: u32) -> [f32; 3] {
    image.get(x, y).map(to_f32)
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    (0..3).all(|c| (a[c] - b[c]).abs() < 1e-3)
}

/// An image without a mosaic isn't cut to its active area, so the crop is
/// where the sensor has it.
#[test]
fn a_linear_dng_is_cropped_where_its_active_area_is() {
    let (w, h) = (96, 80);
    let column = |x: u32, _: u32, _: usize| f64::from(x) / 100.0;
    for channels in [3, 1] {
        let mut dng = Dng::new(w, h, channels, LINEAR, column);
        dng.active_from(8, 4, w, h);
        let image = dng.develop();
        if channels == 3 {
            assert!(dng.develop_in_tiles().data == image.data);
        }
        assert_eq!((image.width, image.height), (w - 8, h - 4));
        assert!(near(pixel(&image, 0, 5), [0.08; 3]), "{channels} channels start at column {:?}", pixel(&image, 0, 5).map(|v| v * 100.0));
    }
}

/// CFAPattern begins at the active area's corner.
#[test]
fn an_xtrans_pattern_begins_at_the_active_area() {
    let (w, h) = (120, 120);
    let cfa = rawler::CFA::new("GBGGRGRGRBGBGBGGRGGRGGBGBGBRGRGRGGBG");
    let of = |left: u32, top: u32| {
        let value = |x: u32, y: u32, _: usize| {
            if x < left || y < top { 0.0 } else { [0.8, 0.4, 0.1][cfa.color_at((y - top) as usize, (x - left) as usize)] }
        };
        let mut dng = Dng::new(w, h, 1, CFA, value);
        dng.pattern(&cfa);
        dng.active_from(left, top, w, h);
        pixel(&dng.develop(), 50, 50)
    };
    for (left, top) in [(0, 3), (0, 5), (1, 0), (4, 2)] {
        assert!(near(of(left, top), of(0, 0)), "from {left},{top}: {:?}, not {:?}", of(left, top), of(0, 0));
    }
}

/// BlackLevelRepeatDim: a black level for each pixel of 2 rows of 3, from
/// the active area's corner, as a mosaic's, without one.
#[test]
fn a_linear_dng_may_repeat_its_black_levels() {
    let (w, h) = (48u32, 40u32);
    for channels in [1u32, 3] {
        for (left, top) in [(0, 0), (4, 6), (5, 3)] {
            let level = |x: u32, y: u32, c: u32| 500 + 100 * ((y + 2 - top % 2) % 2 * 3 + (x + 3 - left % 3) % 3) + 1000 * c;
            let light = |x: u32| 0.1 + 0.8 * f64::from(x) / f64::from(w);
            let mut dng = Dng::new(w, h, channels as u16, LINEAR, |_, _, _| 0.0);
            let sample = |i: u32| {
                let (x, y, c) = (i / channels % w, i / channels / w, i % channels);
                let (black, white) = (f64::from(level(x, y, c)), f64::from(WHITE + 100 * c));
                (black + light(x) * (white - black)).round() as u16
            };
            dng.data = shorts(&(0..w * h * channels).map(sample).collect::<Vec<_>>());
            dng.active_from(left, top, w, h);
            dng.set(50713, 3, shorts(&[2, 3]));
            let levels = (0..6 * channels).map(|i| level(left + i / channels % 3, top + i / channels / 3, i % channels) as u16);
            dng.set(50714, 3, shorts(&levels.collect::<Vec<_>>()));
            dng.set(50717, 4, longs(&(0..channels).map(|c| WHITE + 100 * c).collect::<Vec<_>>()));
            let image = dng.develop();
            for (x, y) in (0..image.height).flat_map(|y| (0..image.width).map(move |x| (x, y))) {
                let (got, want) = (pixel(&image, x, y), [light(x + left) as f32; 3]);
                assert!(near(got, want), "{channels} channels from {left},{top} at {x},{y}: {got:?}, not {want:?}");
            }
            if channels == 3 {
                assert!(dng.develop_in_tiles().data == image.data);
            }
        }
    }
}

/// The last column and row of a mosaic with odd sides.
#[test]
fn an_odd_mosaic_is_scaled_to_its_edges() {
    for (w, h) in [(97, 81), (96, 81), (97, 80)] {
        let mut dng = Dng::new(w, h, 1, CFA, |_, _, _| 0.5);
        let image = dng.develop();
        for (x, y) in [(40, 40), (w - 1, 40), (40, h - 1), (w - 1, h - 1)] {
            assert!(near(pixel(&image, x, y), [0.5; 3]), "({x},{y}) {:?}", pixel(&image, x, y));
        }
        assert!(dng.develop_in_tiles().data == image.data);
        // And clipped there, which is made good.
        dng.data = shorts(&vec![WHITE as u16; (w * h) as usize]);
        assert!(dng.develop_in_tiles().data == dng.develop().data);
    }
}

/// Highlights clip no higher than the DNG says its sensor is linear; without
/// the tag, with its default and with what isn't a limit they stay as they are.
#[test]
fn a_dngs_linear_response_limit_is_kept() {
    // A light whose green, then red, stop short of what they should be.
    let light = |x: u32, y: u32, c: usize| {
        let (far, colour) = (f64::from(x.abs_diff(48)).hypot(f64::from(y.abs_diff(48))), if c == 0 { (x % 2 + y % 2) as usize } else { c });
        let v = (1.6 - far / 40.0).max(0.05) * [0.9, 1.0, 0.9][colour];
        if v > 0.8 { (0.8 + (v - 0.8) * 0.3).min(1.0) } else { v }
    };
    for (channels, photometric) in [(1, CFA), (3, LINEAR)] {
        let with = |limit: Option<f64>| {
            let mut dng = Dng::new(96, 96, channels, photometric, light);
            if let Some(limit) = limit {
                dng.set(50734, 5, rationals(&[limit]));
            }
            let image = dng.develop();
            assert!(dng.develop_in_tiles().data == image.data);
            image.data
        };
        let without = with(None);
        for limit in [1.0, 0.0, 0.3, 1.5] {
            assert!(with(Some(limit)) == without, "limit {limit}");
        }
        assert!(with(Some(0.8)) != without, "{channels} channels");
    }
}

/// White not above black, and sizes no picture has.
#[test]
fn rawler_refuses_a_damaged_dng() {
    let sound = |channels, photometric| Dng::new(32, 32, channels, photometric, |_, _, _| 0.5);
    let refused = |dng: Dng, what: &str| {
        let bytes = dng.bytes();
        assert!(rawler::decode(&rawler::rawsource::RawSource::new_from_slice(&bytes), &Default::default()).is_err(), "{what}");
        // LibRaw then may make a picture of it.
        if let Ok(image) = load_raw_bytes(&bytes, Default::default()) {
            assert!(image.data.iter().all(|v| v.is_finite()), "{what}");
        }
    };
    for (channels, photometric) in [(1, CFA), (1, LINEAR), (3, LINEAR)] {
        for white in [u32::from(BLACK), 0] {
            let mut dng = sound(channels, photometric);
            dng.set(50717, 4, longs(&[white]));
            refused(dng, "levels");
        }
        let mut dng = sound(channels, photometric);
        dng.set(256, 4, longs(&[u32::MAX]));
        dng.set(257, 4, longs(&[u32::MAX]));
        refused(dng, "size");
        for side in [0, u32::MAX] {
            let mut dng = sound(channels, photometric);
            dng.tags.retain(|t| ![273, 278, 279].contains(&t.0));
            for (tag, value) in [(322, side), (323, side), (324, 8), (325, 64)] {
                dng.set(tag, 4, longs(&[value]));
            }
            refused(dng, "tiles");
        }
        // An active area past the edges ends there.
        let mut dng = sound(channels, photometric);
        dng.active_from(0, 0, 4000, u32::MAX);
        assert!(dng.develop().data == sound(channels, photometric).develop().data);
    }
    // Too small a one for the demosaic, which never ended.
    let mut dng = sound(1, CFA);
    dng.active_from(28, 28, 32, 32);
    assert!(load_raw_bytes(&dng.bytes(), Default::default()).is_err());
}
