//! Retouch › Show dust: the photograph as a grey, very contrasty picture in
//! which specks and hairs stand out, for finding them by eye. Only a way of
//! looking: it's made from the pixels about to be shown, and nothing is
//! detected.
//!
//! What's left is the detail between two blurs: one that takes the grain
//! off, one that keeps only what's larger than dust. A sky, a wall or a
//! gradient comes out flat mid grey, and a speck a per cent darker than its
//! surroundings clearly dark.

use std::sync::Arc;

use gpui::RenderImage;

use crate::color_display::bgra_to_render_image;

/// The blurs, as fractions of the photograph's long side (a box's half
/// width, run twice).
const GRAIN: f32 = 0.0005;
const AROUND: f32 = 0.011;
/// How much the difference is stretched, over 0…1 tones.
const GAIN: f32 = 11.0;

/// `image` as the dust view. `long` is the whole photograph's long side at
/// the image's scale, in its pixels.
pub fn view(image: &RenderImage, long: f32) -> Option<Arc<RenderImage>> {
    let size = image.size(0);
    let (w, h) = (i32::from(size.width) as usize, i32::from(size.height) as usize);
    let bytes = image.as_bytes(0)?;
    if w == 0 || h == 0 || bytes.len() != w * h * 4 {
        return None;
    }
    let luma: Vec<f32> = bytes.chunks_exact(4).map(|p| (0.0722 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.2126 * f32::from(p[2])) / 255.0).collect();
    let grey = grey(&luma, w, h, long);
    let mut out = Vec::with_capacity(bytes.len());
    for (v, p) in grey.iter().zip(bytes.chunks_exact(4)) {
        let v = (v * 255.0).round() as u8;
        out.extend_from_slice(&[v, v, v, p[3]]);
    }
    Some(bgra_to_render_image(out, w as u32, h as u32))
}

/// The view's tones, 0…1 with 0.5 for nothing there.
fn grey(luma: &[f32], w: usize, h: usize, long: f32) -> Vec<f32> {
    let fine = blurred(luma, w, h, (long * GRAIN).round() as usize);
    let around = blurred(luma, w, h, ((long * AROUND).round() as usize).max(3));
    fine.iter().zip(&around).map(|(a, b)| (0.5 + (a - b) * GAIN).clamp(0.0, 1.0)).collect()
}

/// Two box blurs of half width `r`, edges held.
fn blurred(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut a = src.to_vec();
    if r == 0 {
        return a;
    }
    let mut b = vec![0.0; a.len()];
    for _ in 0..2 {
        rows(&a, &mut b, w, h, r);
        columns(&b, &mut a, w, h, r);
    }
    a
}

fn rows(src: &[f32], out: &mut [f32], w: usize, h: usize, r: usize) {
    let scale = 1.0 / (2 * r + 1) as f64;
    for y in 0..h {
        let line = &src[y * w..(y + 1) * w];
        let at = |x: isize| f64::from(line[x.clamp(0, w as isize - 1) as usize]);
        let r = r as isize;
        let mut sum: f64 = (-r..=r).map(at).sum();
        for x in 0..w as isize {
            out[y * w + x as usize] = (sum * scale) as f32;
            sum += at(x + r + 1) - at(x - r);
        }
    }
}

/// Down the columns, a whole row at a time.
fn columns(src: &[f32], out: &mut [f32], w: usize, h: usize, r: usize) {
    let scale = 1.0 / (2 * r + 1) as f64;
    let line = |y: isize| {
        let y = y.clamp(0, h as isize - 1) as usize;
        &src[y * w..(y + 1) * w]
    };
    let r = r as isize;
    let mut sums = vec![0.0f64; w];
    for y in -r..=r {
        for (s, v) in sums.iter_mut().zip(line(y)) {
            *s += f64::from(*v);
        }
    }
    for y in 0..h as isize {
        let (add, take) = (line(y + r + 1), line(y - r));
        for (x, s) in sums.iter_mut().enumerate() {
            out[y as usize * w + x] = (*s * scale) as f32;
            *s += f64::from(add[x]) - f64::from(take[x]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_speck_shows_and_a_sky_does_not() {
        let (w, h) = (600, 400);
        // A sky's gradient, with a speck 2% darker and a few pixels across.
        let mut luma: Vec<f32> = (0..w * h).map(|i| 0.4 + 0.3 * (i / w) as f32 / h as f32).collect();
        for y in 195..203 {
            for x in 295..303 {
                luma[y * w + x] *= 0.98;
            }
        }
        let grey = grey(&luma, w, h, 600.0);
        let at = |x: usize, y: usize| grey[y * w + x];
        assert!((at(100, 100) - 0.5).abs() < 0.02, "sky: {}", at(100, 100));
        assert!(at(299, 199) < 0.42, "speck: {}", at(299, 199));
        assert!(grey.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn a_blur_keeps_a_flat_field_to_its_edges() {
        for r in [0, 1, 7, 50] {
            assert!(blurred(&[0.25; 30 * 20], 30, 20, r).iter().all(|v| (v - 0.25).abs() < 1e-6));
        }
    }
}
