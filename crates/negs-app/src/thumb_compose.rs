//! An edited thumbnail as the edit view shows the photograph
//! (`ThumbnailComposer`): cropped and straightened, turned, and inside its
//! border, through `spektrafilm-io`'s own crop and border, the exporter's.
//! Either from the helper's thumbnail (cropped already), or from the open
//! photograph's settled preview as it's left, so filing its thumbnail
//! costs no develop.

use std::path::PathBuf;

use image::{RgbaImage, imageops};
use spektrafilm_io::border::{BorderOptions, Rgb, add_border, extend_for_instagram};
use spektrafilm_io::vignette::{self, VignetteParams};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{from_f32, to_f32};

use crate::border::BorderSettings;
use crate::crop::CropSettings;

/// How a cropped photograph becomes its thumbnail: its quarter turns and
/// its border (with the film whose 35mm strip it may print, and the data
/// folder the border textures are in).
#[derive(Clone, Debug)]
pub struct Finish {
    pub rotation: i32,
    /// Mirrored left to right before the turns (`io.flip`).
    pub flip: bool,
    /// Post-crop vignette; applied in `from_preview` (the helper's `Thumbnail`
    /// command already applies it before `finish` runs).
    pub vignette: VignetteParams,
    pub border: Option<BorderSettings>,
    pub film: String,
    pub film_seed: u32,
    pub data: Option<PathBuf>,
}

impl Finish {
    pub fn of(state: &crate::state::EditState, data: Option<PathBuf>, film_seed: u32) -> Finish {
        Finish {
            rotation: state.rotation(),
            flip: state.flip(),
            vignette: state.vignette(),
            border: state.border.enabled.then_some(state.border),
            film: state.film.clone(),
            film_seed,
            data,
        }
    }
}

/// `image`, cropped and unturned in sRGB, turned and put inside its border
/// (when the border fits it, as the canvas shows it).
pub fn finish(image: RgbaImage, finish: &Finish) -> RgbaImage {
    let image = if finish.flip { imageops::flip_horizontal(&image) } else { image };
    let image = match finish.rotation.rem_euclid(4) {
        1 => imageops::rotate90(&image),
        2 => imageops::rotate180(&image),
        3 => imageops::rotate270(&image),
        _ => image,
    };
    let (Some(border), Some(data)) = (finish.border, finish.data.as_ref()) else { return image };
    let (w, h) = image.dimensions();
    let Some(border) = border.shown(w, h) else { return image };
    let options = BorderOptions {
        width: border.style_width(),
        line: border.line,
        color: Rgb(border.color.0),
        line_color: Rgb(border.line_color.0),
        seed: finish.film_seed,
    };
    let buffer = buffer(&image);
    let Ok(mut bordered) = add_border(&buffer, border.style, &options, &finish.film, true, data) else { return image };
    if border.instagram {
        bordered = extend_for_instagram(&bordered, border.style, &options, true);
    }
    rgba(&bordered)
}

/// The thumbnail from a settled preview: `pixels` (RGBA) uncropped, `wide` when its
/// primaries are Rec. 2020 (sRGB's curve either way). Reduced first to
/// about twice what the crop needs, then cropped as the exporter crops,
/// turned and bordered. None for an empty preview.
pub fn from_preview(pixels: &[u8], width: u32, height: u32, wide: bool, crop: &CropSettings, finish_with: &Finish, long_side: u32) -> Option<RgbaImage> {
    let image = RgbaImage::from_raw(width, height, pixels.get(..width as usize * height as usize * 4)?.to_vec())?;
    let share = crop.rect.width.max(crop.rect.height).clamp(0.05, 1.0);
    let wanted = (2.0 * long_side as f64 / share).ceil() as u32;
    let longest = width.max(height);
    let mut image = if longest > wanted {
        let scale = wanted as f64 / longest as f64;
        imageops::resize(&image, ((width as f64 * scale).round() as u32).max(1), ((height as f64 * scale).round() as u32).max(1), imageops::FilterType::Triangle)
    } else {
        image
    };
    if wide {
        to_srgb(&mut image);
    }
    let mut cropped = if crop.cropped() { rgba(&crop.engine().apply(&buffer(&image))) } else { image };
    if !finish_with.vignette.is_identity() {
        let (cw, ch) = cropped.dimensions();
        vignette::apply_rgba8_srgb(cropped.as_mut(), cw, ch, &finish_with.vignette);
    }
    Some(finish(cropped, finish_with))
}

/// Rec. 2020 primaries to sRGB's, both on sRGB's curve, clipped.
fn to_srgb(image: &mut RgbaImage) {
    let decode: Vec<f32> = (0..256).map(|i| srgb_decode(i as f32 / 255.0)).collect();
    let m = crate::icc::REC2020_TO_SRGB;
    for p in image.pixels_mut() {
        let c = [decode[p[0] as usize], decode[p[1] as usize], decode[p[2] as usize]];
        for i in 0..3 {
            let linear = (m[i][0] * c[0] + m[i][1] * c[1] + m[i][2] * c[2]).clamp(0.0, 1.0);
            p[i] = (srgb_encode(linear) * 255.0).round() as u8;
        }
    }
}

fn srgb_decode(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn srgb_encode(v: f32) -> f32 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn buffer(image: &RgbaImage) -> ImageBuf {
    let (w, h) = image.dimensions();
    let data = image.pixels().flat_map(|p| [p[0], p[1], p[2]]).map(|v| from_f32(v as f32 / 255.0)).collect();
    ImageBuf::from_data(w, h, data)
}

fn rgba(buffer: &ImageBuf) -> RgbaImage {
    let pixels = buffer.data.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2]].map(|v| (to_f32(v).clamp(0.0, 1.0) * 255.0).round() as u8).into_iter().chain([255])).collect();
    RgbaImage::from_raw(buffer.width, buffer.height, pixels).expect("buffer size")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::border::BorderStyle;

    fn grey(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, image::Rgba([128, 128, 128, 255]))
    }

    #[test]
    fn a_thumbnail_turns_as_the_photograph_does() {
        let finished = finish(grey(30, 20), &Finish { rotation: 1, flip: false, vignette: VignetteParams::default(), border: None, film: String::new(), film_seed: 0, data: None });
        assert_eq!(finished.dimensions(), (20, 30));
    }

    #[test]
    fn a_solid_border_goes_round_the_thumbnail_in_its_colour() {
        let border = BorderSettings { enabled: true, style: BorderStyle::Solid, color: crate::border::BorderColor([255, 0, 0]), ..Default::default() };
        let finished = finish(grey(300, 200), &Finish { rotation: 0, flip: false, vignette: VignetteParams::default(), border: Some(border), film: String::new(), film_seed: 0, data: Some(PathBuf::from(".")) });
        // 3 % of the long edge on every side.
        assert_eq!(finished.dimensions(), (318, 218));
        assert_eq!(finished.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(finished.get_pixel(159, 109).0, [128, 128, 128, 255]);
    }

    #[test]
    fn a_preview_is_cropped_as_the_exporter_crops() {
        let mut image = grey(400, 200);
        for x in 0..200 {
            for y in 0..200 {
                image.put_pixel(x, y, image::Rgba([10, 20, 30, 255]));
            }
        }
        let crop = CropSettings { rect: crate::crop::Rect::new(0.0, 0.0, 0.5, 1.0), ..Default::default() };
        let plain = Finish { rotation: 0, flip: false, vignette: VignetteParams::default(), border: None, film: String::new(), film_seed: 0, data: None };
        let thumbnail = from_preview(image.as_raw(), 400, 200, false, &crop, &plain, 512).unwrap();
        assert_eq!(thumbnail.dimensions(), (200, 200));
        assert_eq!(thumbnail.get_pixel(100, 100).0, [10, 20, 30, 255]);
    }

    #[test]
    fn a_wide_preview_is_brought_to_srgb() {
        let white = RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
        let plain = Finish { rotation: 0, flip: false, vignette: VignetteParams::default(), border: None, film: String::new(), film_seed: 0, data: None };
        let thumbnail = from_preview(white.as_raw(), 4, 4, true, &CropSettings::default(), &plain, 512).unwrap();
        // White stays white; a saturated Rec. 2020 green clips in sRGB.
        assert_eq!(thumbnail.get_pixel(0, 0).0, [255, 255, 255, 255]);
    }
}
