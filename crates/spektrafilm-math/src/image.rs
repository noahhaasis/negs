use crate::precision::{Scalar, ZERO};
use rayon::prelude::*;

/// Pixels one task of a channel split or merge takes.
const PIXELS: usize = 16_384;

/// Contiguous HxWx3 image buffer, row-major, channel-interleaved.
///
/// Pixel type is `Scalar` — f32 by default, f64 with `--features precision-f64`.
#[derive(Clone)]
pub struct ImageBuf {
    pub width: u32,
    pub height: u32,
    pub data: Vec<Scalar>,
}

impl ImageBuf {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![ZERO; (width as usize) * (height as usize) * 3],
        }
    }

    pub fn from_data(width: u32, height: u32, data: Vec<Scalar>) -> Self {
        assert_eq!(data.len(), (width as usize) * (height as usize) * 3);
        Self {
            width,
            height,
            data,
        }
    }

    /// Panics unless `data` holds exactly `width × height` RGB pixels. The
    /// fields are public, so a struct literal or a `data` resize can break
    /// what `from_data` checked; the pipeline asserts this at stage
    /// boundaries, where a wrong length would otherwise misindex silently.
    /// An empty image passes: that is an operating error (a photograph with
    /// no pixels), which callers report rather than assert.
    #[track_caller]
    pub fn assert_layout(&self) {
        assert_eq!(
            self.data.len(),
            self.pixel_count() * 3,
            "ImageBuf {}×{} holds {} values",
            self.width,
            self.height,
            self.data.len()
        );
    }

    /// [`Self::assert_layout`], and the image is `width × height`: for a
    /// stage that must keep the size it was given.
    #[track_caller]
    pub fn assert_size(&self, width: u32, height: u32) {
        assert_eq!((self.width, self.height), (width, height), "stage changed the image size");
        self.assert_layout();
    }

    pub fn pixel_count(&self) -> usize {
        (self.width as usize) * (self.height as usize)
    }

    #[inline]
    pub fn idx(&self, x: u32, y: u32, c: usize) -> usize {
        ((y as usize) * (self.width as usize) + (x as usize)) * 3 + c
    }

    #[inline]
    pub fn get(&self, x: u32, y: u32) -> [Scalar; 3] {
        let i = self.idx(x, y, 0);
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    #[inline]
    pub fn set(&mut self, x: u32, y: u32, rgb: [Scalar; 3]) {
        let i = self.idx(x, y, 0);
        self.data[i] = rgb[0];
        self.data[i + 1] = rgb[1];
        self.data[i + 2] = rgb[2];
    }

    pub fn pixels(&self) -> impl Iterator<Item = &[Scalar]> {
        self.data.chunks_exact(3)
    }

    pub fn pixels_mut(&mut self) -> impl Iterator<Item = &mut [Scalar]> {
        self.data.chunks_exact_mut(3)
    }

    pub fn par_pixels(&self) -> rayon::slice::ChunksExact<'_, Scalar> {
        self.data.par_chunks_exact(3)
    }

    pub fn par_pixels_mut(&mut self) -> rayon::slice::ChunksExactMut<'_, Scalar> {
        self.data.par_chunks_exact_mut(3)
    }

    pub fn rows(&self) -> impl Iterator<Item = &[Scalar]> {
        self.data.chunks_exact((self.width as usize) * 3)
    }

    pub fn par_rows(&self) -> rayon::slice::ChunksExact<'_, Scalar> {
        self.data.par_chunks_exact((self.width as usize) * 3)
    }

    pub fn par_rows_mut(&mut self) -> rayon::slice::ChunksExactMut<'_, Scalar> {
        let w = (self.width as usize) * 3;
        self.data.par_chunks_exact_mut(w)
    }

    pub fn extract_channel(&self, c: usize) -> Vec<Scalar> {
        assert!(c < 3);
        let mut chan = vec![ZERO; self.pixel_count()];
        chan.par_chunks_mut(PIXELS)
            .zip(self.data.par_chunks(3 * PIXELS))
            .for_each(|(chan, rgb)| {
                for (v, px) in chan.iter_mut().zip(rgb.chunks_exact(3)) {
                    *v = px[c];
                }
            });
        chan
    }

    pub fn write_channel(&mut self, c: usize, chan: &[Scalar]) {
        assert!(c < 3);
        assert_eq!(chan.len(), self.pixel_count());
        self.data
            .par_chunks_mut(3 * PIXELS)
            .zip(chan.par_chunks(PIXELS))
            .for_each(|(rgb, chan)| {
                for (px, &v) in rgb.chunks_exact_mut(3).zip(chan) {
                    px[c] = v;
                }
            });
    }

    /// The three channels as planes, split in one pass.
    pub fn to_planes(&self) -> [Vec<Scalar>; 3] {
        let n = self.pixel_count();
        let [mut r, mut g, mut b] = std::array::from_fn(|_| vec![ZERO; n]);
        r.par_chunks_mut(PIXELS)
            .zip(g.par_chunks_mut(PIXELS))
            .zip(b.par_chunks_mut(PIXELS))
            .zip(self.data.par_chunks(3 * PIXELS))
            .for_each(|(((r, g), b), rgb)| {
                for (((r, g), b), px) in r.iter_mut().zip(g).zip(b).zip(rgb.chunks_exact(3)) {
                    [*r, *g, *b] = [px[0], px[1], px[2]];
                }
            });
        [r, g, b]
    }

    /// Interleave `planes` into the image, in one pass.
    pub fn set_planes(&mut self, planes: &[Vec<Scalar>; 3]) {
        let [r, g, b] = planes;
        let n = self.pixel_count();
        assert!(r.len() == n && g.len() == n && b.len() == n);
        self.data
            .par_chunks_mut(3 * PIXELS)
            .zip(r.par_chunks(PIXELS))
            .zip(g.par_chunks(PIXELS))
            .zip(b.par_chunks(PIXELS))
            .for_each(|(((rgb, r), g), b)| {
                for (((px, &r), &g), &b) in rgb.chunks_exact_mut(3).zip(r).zip(g).zip(b) {
                    px.copy_from_slice(&[r, g, b]);
                }
            });
    }

    /// Apply an EXIF/TIFF orientation tag (1..=8), returning an image
    /// that displays upright. Unknown values (and 1) return `self`
    /// unchanged (no allocation).
    ///
    /// | tag | transform               |
    /// |-----|-------------------------|
    /// | 1   | none                    |
    /// | 2   | flip horizontal         |
    /// | 3   | rotate 180°             |
    /// | 4   | flip vertical           |
    /// | 5   | transpose               |
    /// | 6   | rotate 90° clockwise    |
    /// | 7   | transverse              |
    /// | 8   | rotate 90° counter-cw   |
    pub fn oriented(self, exif_orientation: u16) -> Self {
        if !(2..=8).contains(&exif_orientation) {
            return self;
        }
        let (w, h) = (self.width as usize, self.height as usize);
        let swap = exif_orientation >= 5;
        let (dw, dh) = if swap { (h, w) } else { (w, h) };
        if dw == 0 || dh == 0 {
            // Nothing to move; `par_chunks_exact_mut(0)` would panic.
            return Self {
                width: dw as u32,
                height: dh as u32,
                data: self.data,
            };
        }
        let src = &self.data;
        let mut data = vec![ZERO; src.len()];
        data.par_chunks_exact_mut(dw * 3)
            .enumerate()
            .for_each(|(dy, row)| {
                for dx in 0..dw {
                    let (sx, sy) = match exif_orientation {
                        2 => (w - 1 - dx, dy),
                        3 => (w - 1 - dx, h - 1 - dy),
                        4 => (dx, h - 1 - dy),
                        5 => (dy, dx),
                        6 => (dy, h - 1 - dx),
                        7 => (w - 1 - dy, h - 1 - dx),
                        _ => (w - 1 - dy, dx), // 8
                    };
                    let si = (sy * w + sx) * 3;
                    row[dx * 3..dx * 3 + 3].copy_from_slice(&src[si..si + 3]);
                }
            });
        Self {
            width: dw as u32,
            height: dh as u32,
            data,
        }
    }

    /// Rotate by `quarter_turns` × 90° clockwise (any integer; taken mod 4).
    pub fn rotated_cw(self, quarter_turns: i32) -> Self {
        let tag = match quarter_turns.rem_euclid(4) {
            1 => 6,
            2 => 3,
            3 => 8,
            _ => 1,
        };
        self.oriented(tag)
    }

    /// Mirrored left to right if `flip`, then turned `quarter_turns` × 90°
    /// clockwise: every orientation a photograph can have. A mirror top to
    /// bottom is `flip` with a half turn. Unflipped, it is `rotated_cw`.
    pub fn flipped_rotated_cw(self, flip: bool, quarter_turns: i32) -> Self {
        if !flip {
            return self.rotated_cw(quarter_turns);
        }
        let tag = match quarter_turns.rem_euclid(4) {
            1 => 7,
            2 => 4,
            3 => 5,
            _ => 2,
        };
        self.oriented(tag)
    }
}

impl std::fmt::Debug for ImageBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ImageBuf({}x{}, {} pixels)",
            self.width,
            self.height,
            self.pixel_count()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_assertions_accept_valid_and_empty_images() {
        ImageBuf::new(3, 2).assert_size(3, 2);
        // No pixels is an operating error the caller reports, not a broken invariant.
        ImageBuf::new(0, 0).assert_layout();
    }

    #[test]
    #[should_panic(expected = "holds 17 values")]
    fn layout_assertion_catches_a_short_buffer() {
        let mut image = ImageBuf::new(3, 2);
        image.data.pop();
        image.assert_layout();
    }

    #[test]
    #[should_panic(expected = "stage changed the image size")]
    fn size_assertion_catches_a_resized_stage_output() {
        ImageBuf::new(3, 2).assert_size(2, 3);
    }
    use crate::precision::from_f64;

    #[test]
    fn test_new_and_dimensions() {
        let img = ImageBuf::new(4, 3);
        assert_eq!(img.width, 4);
        assert_eq!(img.height, 3);
        assert_eq!(img.data.len(), 4 * 3 * 3);
        assert_eq!(img.pixel_count(), 12);
    }

    #[test]
    fn test_get_set_pixel() {
        let mut img = ImageBuf::new(2, 2);
        img.set(1, 0, [from_f64(0.5), from_f64(0.6), from_f64(0.7)]);
        let px = img.get(1, 0);
        assert_eq!(px, [from_f64(0.5), from_f64(0.6), from_f64(0.7)]);
    }

    #[test]
    fn test_pixels_iter() {
        let img = ImageBuf::from_data(
            2,
            1,
            vec![
                from_f64(1.0),
                from_f64(2.0),
                from_f64(3.0),
                from_f64(4.0),
                from_f64(5.0),
                from_f64(6.0),
            ],
        );
        let pixels: Vec<&[Scalar]> = img.pixels().collect();
        assert_eq!(pixels.len(), 2);
        assert_eq!(pixels[0], &[from_f64(1.0), from_f64(2.0), from_f64(3.0)]);
        assert_eq!(pixels[1], &[from_f64(4.0), from_f64(5.0), from_f64(6.0)]);
    }

    /// 3×2 image where pixel (x, y) holds [x, y, 0].
    fn coord_img() -> ImageBuf {
        let mut img = ImageBuf::new(3, 2);
        for y in 0..2 {
            for x in 0..3 {
                img.set(
                    x,
                    y,
                    [from_f64(x as f64), from_f64(y as f64), from_f64(0.0)],
                );
            }
        }
        img
    }

    fn src_at(img: &ImageBuf, x: u32, y: u32) -> (u32, u32) {
        let p = img.get(x, y);
        (p[0] as u32, p[1] as u32)
    }

    #[test]
    fn test_rotate_cw() {
        let r = coord_img().rotated_cw(1);
        assert_eq!((r.width, r.height), (2, 3));
        // Top-left after a CW turn is the old bottom-left.
        assert_eq!(src_at(&r, 0, 0), (0, 1));
        // Top-right is the old top-left.
        assert_eq!(src_at(&r, 1, 0), (0, 0));
        // Bottom-right is the old top-right.
        assert_eq!(src_at(&r, 1, 2), (2, 0));
    }

    #[test]
    fn test_rotate_ccw_and_roundtrip() {
        let r = coord_img().rotated_cw(-1);
        assert_eq!((r.width, r.height), (2, 3));
        // Top-left after a CCW turn is the old top-right.
        assert_eq!(src_at(&r, 0, 0), (2, 0));
        let back = r.rotated_cw(1);
        assert_eq!(back.data, coord_img().data);
        let r180 = coord_img().rotated_cw(2);
        assert_eq!(src_at(&r180, 0, 0), (2, 1));
    }

    #[test]
    fn test_exif_flips() {
        assert_eq!(src_at(&coord_img().oriented(2), 0, 0), (2, 0));
        assert_eq!(src_at(&coord_img().oriented(4), 0, 0), (0, 1));
        let t = coord_img().oriented(5);
        assert_eq!((t.width, t.height), (2, 3));
        assert_eq!(src_at(&t, 1, 2), (2, 1));
        let tv = coord_img().oriented(7);
        assert_eq!(src_at(&tv, 0, 0), (2, 1));
    }

    #[test]
    fn test_flip_then_turn() {
        // Flipped alone: the top-left pixel is the old top-right.
        let f = coord_img().flipped_rotated_cw(true, 0);
        assert_eq!((f.width, f.height), (3, 2));
        assert_eq!(src_at(&f, 0, 0), (2, 0));
        // Every turn of the flipped image is the mirror, then the turn.
        for turns in -4..8 {
            let mirrored = coord_img().flipped_rotated_cw(true, 0);
            assert_eq!(coord_img().flipped_rotated_cw(true, turns).data, mirrored.rotated_cw(turns).data, "{turns}");
            assert_eq!(coord_img().flipped_rotated_cw(false, turns).data, coord_img().rotated_cw(turns).data);
        }
        // A mirror top to bottom is a flip and a half turn, pixel for pixel.
        let v = coord_img().flipped_rotated_cw(true, 2);
        for y in 0..2 {
            for x in 0..3 {
                assert_eq!(src_at(&v, x, y), (x, 1 - y));
            }
        }
    }

    #[test]
    fn test_orient_empty() {
        let r = ImageBuf::new(0, 5).rotated_cw(1);
        assert_eq!((r.width, r.height), (5, 0));
        assert!(r.data.is_empty());
    }

    #[test]
    fn test_extract_write_channel() {
        let mut img = ImageBuf::from_data(
            2,
            1,
            vec![
                from_f64(1.0),
                from_f64(2.0),
                from_f64(3.0),
                from_f64(4.0),
                from_f64(5.0),
                from_f64(6.0),
            ],
        );
        let g = img.extract_channel(1);
        assert_eq!(g, vec![from_f64(2.0), from_f64(5.0)]);
        img.write_channel(1, &[from_f64(10.0), from_f64(20.0)]);
        let mut merged = ImageBuf::new(2, 1);
        merged.set_planes(&img.to_planes());
        assert_eq!(merged.data, img.data);
        assert_eq!(
            img.get(0, 0),
            [from_f64(1.0), from_f64(10.0), from_f64(3.0)]
        );
        assert_eq!(
            img.get(1, 0),
            [from_f64(4.0), from_f64(20.0), from_f64(6.0)]
        );
    }
}
