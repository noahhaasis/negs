//! Decodes for the canvas and the film strip, never through the engine:
//! the placeholder shown while a photograph develops, the original for Show
//! Original (non-RAW), and the strip's and grid's thumbnails. On Windows,
//! JPEG, PNG and TIFF go through WIC with the EXIF orientation applied; on
//! macOS they decode from memory through ImageIO (`CGImageSourceCreateWithData`,
//! converting wide-gamut profiles to sRGB; RAW previews arrive from ranged
//! `pread` reads so File Provider placeholders aren't mmap-hydrated, while
//! multi-hundred-MB TIFFs stream through `image`); on Linux they decode
//! through `image`. RAW files always use their embedded preview (never a
//! full development).

use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::crop::Size;
use crate::model::is_raw;
use crate::picture::Picture;

pub struct Decoded {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The photograph's full size, oriented.
    pub full: Size,
}

#[cfg(windows)]
mod backend {
    use super::*;
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::*;
    use windows::Win32::System::Com::*;
    use windows::core::{GUID, PCWSTR, PROPVARIANT};
    use crate::platform::wide;

    /// Initialises COM on a worker thread for WIC and the shell.
    pub fn com_thread() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        }
    }

    pub(crate) fn factory() -> Result<IWICImagingFactory> {
        unsafe { Ok(CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?) }
    }

    fn transform(orientation: u16) -> WICBitmapTransformOptions {
        // WIC applies flip before rotation when both flags are combined, so
        // EXIF 5 (transpose = flipH then rot270 CW) and EXIF 7 (transverse =
        // flipH then rot90 CW) swap 90/270 relative to rotate-then-flip order.
        match orientation {
            2 => WICBitmapTransformFlipHorizontal,
            3 => WICBitmapTransformRotate180,
            4 => WICBitmapTransformFlipVertical,
            5 => WICBitmapTransformOptions(WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0),
            6 => WICBitmapTransformRotate90,
            7 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0),
            8 => WICBitmapTransformRotate270,
            _ => WICBitmapTransformRotate0,
        }
    }

    fn orientation(frame: &IWICBitmapFrameDecode) -> u16 {
        unsafe {
            let Ok(reader) = frame.GetMetadataQueryReader() else { return 1 };
            for query in ["/app1/ifd/{ushort=274}", "/ifd/{ushort=274}"] {
                let name = wide(query);
                let mut value = PROPVARIANT::default();
                if reader.GetMetadataByName(PCWSTR(name.as_ptr()), &mut value).is_ok() {
                    if let Ok(orientation) = u16::try_from(&value) {
                        return orientation;
                    }
                }
            }
            1
        }
    }

    pub fn decode_file(path: &Path, max_pixels: u32, color_managed: bool) -> Result<Decoded> {
        unsafe {
            let factory = factory()?;
            let name = wide(path);
            let decoder = factory.CreateDecoderFromFilename(PCWSTR(name.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            decode_frame(&factory, &decoder.GetFrame(0)?, max_pixels, color_managed, None)
        }
    }

    pub fn decode_jpeg(bytes: &[u8], max_pixels: u32, orientation: Option<u16>) -> Result<Decoded> {
        unsafe {
            let factory = factory()?;
            let stream = factory.CreateStream()?;
            stream.InitializeFromMemory(bytes)?;
            let decoder = factory.CreateDecoderFromStream(&stream, &GUID_ContainerFormatJpeg, WICDecodeMetadataCacheOnDemand)?;
            decode_frame(&factory, &decoder.GetFrame(0)?, max_pixels, false, orientation)
        }
    }

    fn decode_frame(factory: &IWICImagingFactory, frame: &IWICBitmapFrameDecode, max_pixels: u32, color_managed: bool, orientation_given: Option<u16>) -> Result<Decoded> {
        unsafe {
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h)?;
            let orientation = orientation_given.unwrap_or_else(|| orientation(frame));
            let turned = orientation >= 5;
            let full = if turned { Size::new(h as f64, w as f64) } else { Size::new(w as f64, h as f64) };
            let scale = (w.max(h) as f64 / max_pixels as f64).max(1.0);
            let (sw, sh) = (((w as f64 / scale).round() as u32).max(1), ((h as f64 / scale).round() as u32).max(1));
            let mut source: IWICBitmapSource = frame.clone().into();
            if (sw, sh) != (w, h) {
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(&source, sw, sh, WICBitmapInterpolationModeFant)?;
                source = scaler.into();
            }
            if color_managed {
                if let Some(converted) = to_srgb(factory, frame, &source) {
                    source = converted;
                }
            }
            if orientation > 1 {
                if orientation >= 5 {
                    source = factory.CreateBitmapFromSource(&source, WICBitmapCacheOnLoad)?.into();
                }
                let rotator = factory.CreateBitmapFlipRotator()?;
                rotator.Initialize(&source, transform(orientation))?;
                source = rotator.into();
            }
            let converter = factory.CreateFormatConverter()?;
            converter.Initialize(&source, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let (mut ow, mut oh) = (0, 0);
            converter.GetSize(&mut ow, &mut oh)?;
            let mut rgba = vec![0u8; ow as usize * oh as usize * 4];
            converter.CopyPixels(std::ptr::null(), ow * 4, &mut rgba)?;
            Ok(Decoded { rgba, width: ow, height: oh, full })
        }
    }

    fn to_srgb(factory: &IWICImagingFactory, frame: &IWICBitmapFrameDecode, source: &IWICBitmapSource) -> Option<IWICBitmapSource> {
        unsafe {
            let mut count = 0;
            frame.GetColorContexts(&mut [], &mut count).ok()?;
            if count == 0 {
                return None;
            }
            let mut contexts: Vec<Option<IWICColorContext>> = (0..count).map(|_| factory.CreateColorContext().ok()).collect();
            if contexts.iter().any(Option::is_none) {
                return None;
            }
            frame.GetColorContexts(&mut contexts, &mut count).ok()?;
            let input = contexts.into_iter().next()??;
            let srgb = factory.CreateColorContext().ok()?;
            srgb.InitializeFromExifColorSpace(1).ok()?;
            let transformer = factory.CreateColorTransformer().ok()?;
            let format: GUID = GUID_WICPixelFormat32bppRGBA;
            transformer.Initialize(source, &input, &srgb, &format).ok()?;
            Some(transformer.into())
        }
    }

    pub fn non_raw_header_ratio(path: &Path) -> Option<f64> {
        unsafe {
            let factory = factory().ok()?;
            let name = wide(path);
            let decoder = factory.CreateDecoderFromFilename(PCWSTR(name.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h).ok()?;
            if w == 0 || h == 0 {
                return None;
            }
            let turned = orientation(&frame) >= 5;
            Some(if turned { h as f64 / w as f64 } else { w as f64 / h as f64 })
        }
    }
}

#[cfg(target_os = "macos")]
mod backend {
    use super::*;
    use std::ffi::c_void;
    use image::metadata::Orientation;
    use image::{DynamicImage, ImageDecoder, ImageReader, imageops};

    pub fn com_thread() {}

    /// Don't read multi-hundred-MB 16-bit TIFFs whole into RAM; stream them
    /// through `image` instead.
    const MAX_IN_MEMORY_FILE: u64 = 64 << 20;
    /// Cap decoded RGBA output at 256 MiB and declared input dimensions at
    /// 256 MP so a decompression bomb cannot abort the process.
    const MAX_DECODED_BYTES: u64 = 256 << 20;
    const MAX_SOURCE_PIXELS: u64 = 256_000_000;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_autoreleasePoolPush() -> *mut c_void;
        fn objc_autoreleasePoolPop(pool: *mut c_void);
    }

    struct AutoreleasePool(*mut c_void);

    impl AutoreleasePool {
        fn new() -> Self {
            Self(unsafe { objc_autoreleasePoolPush() })
        }
    }

    impl Drop for AutoreleasePool {
        fn drop(&mut self) {
            unsafe { objc_autoreleasePoolPop(self.0) };
        }
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    #[link(name = "CoreGraphics", kind = "framework")]
    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFBooleanFalse: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;
        static kCGImageSourceShouldCache: *const c_void;
        static kCGImageSourceShouldCacheImmediately: *const c_void;
        static kCGImageSourceCreateThumbnailFromImageAlways: *const c_void;
        static kCGImageSourceCreateThumbnailWithTransform: *const c_void;
        static kCGImageSourceThumbnailMaxPixelSize: *const c_void;
        static kCGImagePropertyPixelWidth: *const c_void;
        static kCGImagePropertyPixelHeight: *const c_void;
        static kCGImagePropertyOrientation: *const c_void;
        static kCGColorSpaceSRGB: *const c_void;

        fn CFRelease(cf: *const c_void);
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFNumberGetTypeID() -> usize;
        fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize) -> *const c_void;
        fn CFNumberCreate(allocator: *const c_void, the_type: isize, value_ptr: *const c_void) -> *const c_void;
        fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void) -> bool;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;

        fn CGImageSourceCreateWithData(data: *const c_void, options: *const c_void) -> *const c_void;
        fn CGImageSourceGetStatus(isrc: *const c_void) -> i32;
        fn CGImageSourceGetStatusAtIndex(isrc: *const c_void, index: usize) -> i32;
        fn CGImageSourceCopyPropertiesAtIndex(isrc: *const c_void, index: usize, options: *const c_void) -> *const c_void;
        fn CGImageSourceCreateThumbnailAtIndex(isrc: *const c_void, index: usize, options: *const c_void) -> *const c_void;

        fn CGColorSpaceCreateWithName(name: *const c_void) -> *const c_void;
        fn CGImageGetWidth(image: *const c_void) -> usize;
        fn CGImageGetHeight(image: *const c_void) -> usize;
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *const c_void,
            bitmap_info: u32,
        ) -> *const c_void;
        fn CGContextTranslateCTM(c: *const c_void, tx: f64, ty: f64);
        fn CGContextScaleCTM(c: *const c_void, sx: f64, sy: f64);
        fn CGContextRotateCTM(c: *const c_void, angle: f64);
        fn CGContextSetInterpolationQuality(c: *const c_void, quality: i32);
        fn CGContextDrawImage(c: *const c_void, rect: CGRect, image: *const c_void);
    }

    const K_CF_NUMBER_SINT32: isize = 3;
    const K_CF_NUMBER_SINT64: isize = 4;
    const K_CG_IMAGE_STATUS_COMPLETE: i32 = 0;
    const K_CG_IMAGE_ALPHA_NONE_SKIP_LAST: u32 = 5;
    const K_CG_INTERPOLATION_NONE: i32 = 1;

    struct Cf(*const c_void);

    impl Cf {
        fn new(ptr: *const c_void) -> Option<Self> {
            (!ptr.is_null()).then_some(Self(ptr))
        }
        fn as_ptr(&self) -> *const c_void {
            self.0
        }
    }

    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    unsafe fn cf_dict(keys: &[*const c_void], values: &[*const c_void]) -> Option<Cf> {
        debug_assert_eq!(keys.len(), values.len());
        Cf::new(unsafe {
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                keys.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        })
    }

    unsafe fn dict_i64(dict: *const c_void, key: *const c_void) -> Option<i64> {
        let num = unsafe { CFDictionaryGetValue(dict, key) };
        if num.is_null() || unsafe { CFGetTypeID(num) != CFNumberGetTypeID() } {
            return None;
        }
        let mut out: i64 = 0;
        unsafe { CFNumberGetValue(num, K_CF_NUMBER_SINT64, (&mut out as *mut i64).cast()) }.then_some(out)
    }

    /// Decodes encoded image bytes through ImageIO (`CGImageSourceCreateWithData`),
    /// scaling directly during decode, converting wide-gamut profiles to sRGB,
    /// and refusing truncated images (`kCGImageStatusComplete`).
    fn decode_bytes(bytes: &[u8], max_pixels: u32, orientation_given: Option<u16>) -> Result<Decoded> {
        if bytes.is_empty() || max_pixels == 0 {
            bail!("Empty image");
        }
        // Long-lived Rust worker threads have no Objective-C autorelease pool;
        // ImageIO autoreleases internal temporaries during decode.
        let _pool = AutoreleasePool::new();
        let orientation_given = orientation_given.filter(|&o| (1..=8).contains(&o));
        unsafe {
            let data = Cf::new(CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize)).context("CFDataCreate failed")?;
            let src_opts = cf_dict(&[kCGImageSourceShouldCache], &[kCFBooleanFalse]).context("CFDictionaryCreate failed")?;
            let source = Cf::new(CGImageSourceCreateWithData(data.as_ptr(), src_opts.as_ptr())).context("CGImageSourceCreateWithData failed")?;
            if CGImageSourceGetStatus(source.as_ptr()) != K_CG_IMAGE_STATUS_COMPLETE
                || CGImageSourceGetStatusAtIndex(source.as_ptr(), 0) != K_CG_IMAGE_STATUS_COMPLETE
            {
                bail!("Incomplete image data");
            }

            // Read full stored dimensions + EXIF orientation from header properties.
            let (mut full_w, mut full_h, mut file_orientation) = (0u32, 0u32, 1u16);
            if let Some(props) = Cf::new(CGImageSourceCopyPropertiesAtIndex(source.as_ptr(), 0, src_opts.as_ptr())) {
                if let Some(w) = dict_i64(props.as_ptr(), kCGImagePropertyPixelWidth).filter(|&v| v > 0 && v <= u32::MAX as i64) {
                    full_w = w as u32;
                }
                if let Some(h) = dict_i64(props.as_ptr(), kCGImagePropertyPixelHeight).filter(|&v| v > 0 && v <= u32::MAX as i64) {
                    full_h = h as u32;
                }
                if let Some(o) = dict_i64(props.as_ptr(), kCGImagePropertyOrientation).filter(|&v| (1..=8).contains(&v)) {
                    file_orientation = o as u16;
                }
            }
            if u64::from(full_w).saturating_mul(u64::from(full_h)) > MAX_SOURCE_PIXELS {
                bail!("Image dimensions exceed decode limit ({full_w}x{full_h})");
            }

            let max_i32 = (max_pixels.min(i32::MAX as u32)) as i32;
            let max_num = Cf::new(CFNumberCreate(std::ptr::null(), K_CF_NUMBER_SINT32, (&max_i32 as *const i32).cast())).context("CFNumberCreate failed")?;
            let with_transform = if orientation_given.is_none() { kCFBooleanTrue } else { kCFBooleanFalse };
            let thumb_opts = cf_dict(
                &[
                    kCGImageSourceCreateThumbnailFromImageAlways,
                    kCGImageSourceCreateThumbnailWithTransform,
                    kCGImageSourceThumbnailMaxPixelSize,
                    kCGImageSourceShouldCacheImmediately,
                ],
                &[kCFBooleanTrue, with_transform, max_num.as_ptr(), kCFBooleanTrue],
            )
            .context("CFDictionaryCreate failed")?;

            let cg_image = Cf::new(CGImageSourceCreateThumbnailAtIndex(source.as_ptr(), 0, thumb_opts.as_ptr())).context("CGImageSourceCreateThumbnailAtIndex failed")?;
            let img_w = CGImageGetWidth(cg_image.as_ptr()) as u32;
            let img_h = CGImageGetHeight(cg_image.as_ptr()) as u32;
            if img_w == 0 || img_h == 0 {
                bail!("Empty decoded image");
            }

            // Apply RAW-supplied EXIF orientation in the same CGContext pass that
            // renders into sRGB RGBA8. When `orientation_given` is None, ImageIO
            // already applied the file's own orientation.
            let apply_orientation = orientation_given.unwrap_or(1);
            let turned_draw = apply_orientation >= 5;
            let (out_w, out_h) = if turned_draw { (img_h, img_w) } else { (img_w, img_h) };
            let out_bytes = u64::from(out_w).saturating_mul(u64::from(out_h)).saturating_mul(4);
            if out_bytes == 0 || out_bytes > MAX_DECODED_BYTES {
                bail!("Decoded bitmap exceeds memory limit ({out_w}x{out_h})");
            }

            let space = Cf::new(CGColorSpaceCreateWithName(kCGColorSpaceSRGB)).context("CGColorSpaceCreateWithName failed")?;
            let mut rgba = vec![255u8; out_bytes as usize];
            let ctx = Cf::new(CGBitmapContextCreate(
                rgba.as_mut_ptr().cast(),
                out_w as usize,
                out_h as usize,
                8,
                out_w as usize * 4,
                space.as_ptr(),
                K_CG_IMAGE_ALPHA_NONE_SKIP_LAST,
            ))
            .context("CGBitmapContextCreate failed")?;

            let (w, h) = (img_w as f64, img_h as f64);
            match apply_orientation {
                2 => {
                    CGContextTranslateCTM(ctx.as_ptr(), w, 0.0);
                    CGContextScaleCTM(ctx.as_ptr(), -1.0, 1.0);
                }
                3 => {
                    CGContextTranslateCTM(ctx.as_ptr(), w, h);
                    CGContextRotateCTM(ctx.as_ptr(), std::f64::consts::PI);
                }
                4 => {
                    CGContextTranslateCTM(ctx.as_ptr(), 0.0, h);
                    CGContextScaleCTM(ctx.as_ptr(), 1.0, -1.0);
                }
                5 => {
                    CGContextTranslateCTM(ctx.as_ptr(), h, 0.0);
                    CGContextScaleCTM(ctx.as_ptr(), -1.0, 1.0);
                    CGContextTranslateCTM(ctx.as_ptr(), 0.0, w);
                    CGContextRotateCTM(ctx.as_ptr(), -std::f64::consts::FRAC_PI_2);
                }
                6 => {
                    CGContextTranslateCTM(ctx.as_ptr(), 0.0, w);
                    CGContextRotateCTM(ctx.as_ptr(), -std::f64::consts::FRAC_PI_2);
                }
                7 => {
                    CGContextTranslateCTM(ctx.as_ptr(), 0.0, w);
                    CGContextScaleCTM(ctx.as_ptr(), 1.0, -1.0);
                    CGContextTranslateCTM(ctx.as_ptr(), 0.0, w);
                    CGContextRotateCTM(ctx.as_ptr(), -std::f64::consts::FRAC_PI_2);
                }
                8 => {
                    CGContextTranslateCTM(ctx.as_ptr(), h, 0.0);
                    CGContextRotateCTM(ctx.as_ptr(), std::f64::consts::FRAC_PI_2);
                }
                _ => {}
            }
            CGContextSetInterpolationQuality(ctx.as_ptr(), K_CG_INTERPOLATION_NONE);
            CGContextDrawImage(
                ctx.as_ptr(),
                CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: w, height: h } },
                cg_image.as_ptr(),
            );

            let effective_orientation = orientation_given.unwrap_or(file_orientation);
            let full = if full_w > 0 && full_h > 0 {
                if effective_orientation >= 5 {
                    Size::new(full_h as f64, full_w as f64)
                } else {
                    Size::new(full_w as f64, full_h as f64)
                }
            } else {
                Size::new(out_w as f64, out_h as f64)
            };
            Ok(Decoded { rgba, width: out_w, height: out_h, full })
        }
    }

    fn decode_file_streaming(path: &Path, max_pixels: u32) -> Result<Decoded> {
        let mut decoder = ImageReader::open(path)?.with_guessed_format()?.into_decoder()?;
        let exif = decoder.orientation().unwrap_or(Orientation::NoTransforms).to_exif() as u16;
        let image = DynamicImage::from_decoder(decoder)?;
        let (w, h) = (image.width(), image.height());
        if w == 0 || h == 0 {
            bail!("Empty image");
        }
        let full = if exif >= 5 { Size::new(h as f64, w as f64) } else { Size::new(w as f64, h as f64) };
        let scale = (w.max(h) as f64 / max_pixels as f64).max(1.0);
        let (sw, sh) = (((w as f64 / scale).round() as u32).max(1), ((h as f64 / scale).round() as u32).max(1));
        let mut image = if (sw, sh) != (w, h) {
            DynamicImage::ImageRgba8(imageops::resize(&image.to_rgba8(), sw, sh, imageops::FilterType::Triangle))
        } else {
            image
        };
        image = match exif {
            2 => image.fliph(),
            3 => image.rotate180(),
            4 => image.flipv(),
            5 => image.rotate90().fliph(),
            6 => image.rotate90(),
            7 => image.rotate270().fliph(),
            8 => image.rotate270(),
            _ => image,
        };
        let rgba = image.to_rgba8();
        let (ow, oh) = rgba.dimensions();
        Ok(Decoded { rgba: rgba.into_raw(), width: ow, height: oh, full })
    }

    /// Always converts wide-gamut ICC profiles to sRGB on macOS because both
    /// `Show Original` and thumbnail colour-management (`thumbs::manage`)
    /// expect sRGB pixels.
    pub fn decode_file(path: &Path, max_pixels: u32, _color_managed: bool) -> Result<Decoded> {
        let len = std::fs::metadata(path)?.len();
        if len <= MAX_IN_MEMORY_FILE {
            let bytes = std::fs::read(path)?;
            if let Ok(decoded) = decode_bytes(&bytes, max_pixels, None) {
                return Ok(decoded);
            }
        }
        decode_file_streaming(path, max_pixels)
    }

    pub fn decode_jpeg(bytes: &[u8], max_pixels: u32, orientation_given: Option<u16>) -> Result<Decoded> {
        decode_bytes(bytes, max_pixels, orientation_given)
    }

    pub fn non_raw_header_ratio(path: &Path) -> Option<f64> {
        let mut decoder = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
        let (w, h) = decoder.dimensions();
        if w == 0 || h == 0 {
            return None;
        }
        let exif = decoder.orientation().unwrap_or(Orientation::NoTransforms).to_exif();
        let turned = exif >= 5;
        Some(if turned { h as f64 / w as f64 } else { w as f64 / h as f64 })
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod backend {
    use super::*;
    use image::metadata::Orientation;
    use image::{DynamicImage, GrayImage, ImageDecoder, ImageFormat, ImageReader, RgbImage, imageops};

    pub fn com_thread() {}

    fn orient_exif(image: DynamicImage, orientation: u16) -> DynamicImage {
        match orientation {
            2 => image.fliph(),
            3 => image.rotate180(),
            4 => image.flipv(),
            5 => image.rotate90().fliph(),
            6 => image.rotate90(),
            7 => image.rotate270().fliph(),
            8 => image.rotate270(),
            _ => image,
        }
    }

    /// `image` shrunk to `max_pixels` and turned upright; `full` is the
    /// picture's own size (before any DCT scaling), upright.
    fn finish_decode(image: DynamicImage, max_pixels: u32, orientation_exif: u16, full: (u32, u32)) -> Result<Decoded> {
        let (w, h) = (image.width(), image.height());
        if w == 0 || h == 0 {
            bail!("Empty image");
        }
        let turned = orientation_exif >= 5;
        let full = if turned { Size::new(full.1 as f64, full.0 as f64) } else { Size::new(full.0 as f64, full.1 as f64) };
        let scale = (w.max(h) as f64 / max_pixels as f64).max(1.0);
        let (sw, sh) = (((w as f64 / scale).round() as u32).max(1), ((h as f64 / scale).round() as u32).max(1));
        let mut image = if (sw, sh) != (w, h) {
            DynamicImage::ImageRgba8(imageops::resize(&image.to_rgba8(), sw, sh, imageops::FilterType::Triangle))
        } else {
            image
        };
        if orientation_exif > 1 {
            image = orient_exif(image, orientation_exif);
        }
        let rgba = image.to_rgba8();
        let (ow, oh) = rgba.dimensions();
        Ok(Decoded { rgba: rgba.into_raw(), width: ow, height: oh, full })
    }

    /// A JPEG decoded at the smallest DCT scale (1/8, 1/4, 1/2) that keeps
    /// its long side at least 7/8 of `max_pixels`, as ImageIO and WIC
    /// decode on the Mac and Windows: a 24 MP camera JPEG for a 256 px
    /// thumbnail reads an eighth of its pixels across. `finish_decode`
    /// shrinks the rest of the way; a picture up to 1/8 short of
    /// `max_pixels` stays as it is (a stand-in drawn a little magnified,
    /// under the develop). 8-bit grey and colour JPEGs only; CMYK and
    /// 12-bit ones go to `image`. With the full size.
    fn scaled_jpeg(bytes: &[u8], max_pixels: u32) -> Result<(DynamicImage, (u32, u32))> {
        let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
        decoder.read_info()?;
        let info = decoder.info().context("No JPEG header")?;
        let (w, h) = (u32::from(info.width), u32::from(info.height));
        let long = u64::from(w.max(h).max(1));
        let want = (u64::from(max_pixels) * 7 / 8).max(1);
        // jpeg-decoder picks the smallest scale at least this big.
        let factor = (long / want).clamp(1, 8) as u32;
        let (rw, rh) = ((w / factor).max(1), (h / factor).max(1));
        let (ow, oh) = decoder.scale(rw as u16, rh as u16)?;
        let pixels = decoder.decode()?;
        let (ow, oh) = (u32::from(ow), u32::from(oh));
        let image = match decoder.info().map(|i| i.pixel_format) {
            Some(jpeg_decoder::PixelFormat::RGB24) => RgbImage::from_raw(ow, oh, pixels).map(DynamicImage::ImageRgb8),
            Some(jpeg_decoder::PixelFormat::L8) => GrayImage::from_raw(ow, oh, pixels).map(DynamicImage::ImageLuma8),
            _ => None,
        };
        Ok((image.context("Not an 8-bit grey or colour JPEG")?, (w, h)))
    }

    fn header_orientation(bytes: &[u8]) -> u16 {
        ImageReader::with_format(std::io::Cursor::new(bytes), ImageFormat::Jpeg)
            .into_decoder()
            .ok()
            .and_then(|mut d| d.orientation().ok())
            .unwrap_or(Orientation::NoTransforms)
            .to_exif() as u16
    }

    /// Always converts wide-gamut ICC profiles to sRGB on macOS because both
    /// `Show Original` and thumbnail colour-management (`thumbs::manage`)
    /// expect sRGB pixels.
    pub fn decode_file(path: &Path, max_pixels: u32, _color_managed: bool) -> Result<Decoded> {
        let reader = ImageReader::open(path)?.with_guessed_format()?;
        if reader.format() == Some(ImageFormat::Jpeg) {
            return decode_jpeg(&std::fs::read(path)?, max_pixels, None);
        }
        let mut decoder = reader.into_decoder()?;
        let exif = decoder.orientation().unwrap_or(Orientation::NoTransforms).to_exif() as u16;
        let image = DynamicImage::from_decoder(decoder)?;
        let full = (image.width(), image.height());
        finish_decode(image, max_pixels, exif, full)
    }

    pub fn decode_jpeg(bytes: &[u8], max_pixels: u32, orientation_given: Option<u16>) -> Result<Decoded> {
        let exif = orientation_given.unwrap_or_else(|| header_orientation(bytes));
        if let Ok((image, full)) = scaled_jpeg(bytes, max_pixels) {
            return finish_decode(image, max_pixels, exif, full);
        }
        let decoder = ImageReader::with_format(std::io::Cursor::new(bytes), ImageFormat::Jpeg).into_decoder()?;
        let image = DynamicImage::from_decoder(decoder)?;
        let full = (image.width(), image.height());
        finish_decode(image, max_pixels, exif, full)
    }

    pub fn non_raw_header_ratio(path: &Path) -> Option<f64> {
        let mut decoder = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
        let (w, h) = decoder.dimensions();
        if w == 0 || h == 0 {
            return None;
        }
        let exif = decoder.orientation().unwrap_or(Orientation::NoTransforms).to_exif();
        let turned = exif >= 5;
        Some(if turned { h as f64 / w as f64 } else { w as f64 / h as f64 })
    }
}

pub use backend::{com_thread, decode_jpeg};
#[cfg(windows)]
pub(crate) use backend::factory;

/// Decode a non-RAW image file for previews, thumbnails, or Show Original.
/// HEIC/HEIF/HIF always go through `spektrafilm-io`'s bundled `libheif` so
/// Windows, macOS, and Linux behave identically (including 10-bit and HDR).
pub fn decode_file(path: &Path, max_pixels: u32, color_managed: bool) -> Result<Decoded> {
    if spektrafilm_io::heic::is_heic_path(path) {
        let (rgba, width, height, full_w, full_h) = spektrafilm_io::heic::decode_thumbnail_rgba(path, max_pixels)?;
        return Ok(Decoded { rgba, width, height, full: Size::new(full_w as f64, full_h as f64) });
    }
    backend::decode_file(path, max_pixels, color_managed)
}

/// Windows compatibility aliases.
#[cfg(windows)]
pub fn wic(path: &Path, max_pixels: u32, color_managed: bool) -> Result<Decoded> {
    decode_file(path, max_pixels, color_managed)
}

#[cfg(windows)]
pub fn wic_jpeg(bytes: &[u8], max_pixels: u32, orientation: Option<u16>) -> Result<Decoded> {
    decode_jpeg(bytes, max_pixels, orientation)
}

/// A RAW file's embedded preview, oriented: the smallest JPEG in it big
/// enough, found from its header and decoded scaled; else (CR3, a
/// file it can't read) the one rawler finds, decoded whole and shrunk.
pub fn raw_preview(path: &Path, max_pixels: u32) -> Result<Decoded> {
    let started = std::time::Instant::now();
    if let Some(mut open) = crate::embedded_preview::open(path) {
        if let Some(jpeg) = open.previews().for_size(max_pixels) {
            let orientation = open.previews().orientation;
            let found = started.elapsed();
            let decoded = open
                .bytes(&jpeg)
                .context("Short preview")
                .and_then(|b| decode_jpeg(&b, max_pixels, orientation));
            crate::trace::event("raw_preview", || {
                let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
                serde_json::json!({"fast": true, "find_ms": ms(found), "decode_ms": ms(started.elapsed() - found), "preview": [jpeg.width, jpeg.height], "ok": decoded.is_ok()})
            });
            if let Ok(decoded) = decoded {
                let whole = open.previews().largest().unwrap_or(jpeg);
                return Ok(Decoded { full: upright((whole.width, whole.height), (decoded.width, decoded.height)), ..decoded });
            }
        }
    }
    rawler_preview(path, max_pixels)
}

/// rawler's preview, decoded whole and shrunk. rawler's parsers still
/// panic on some malformed files: that's an error here.
fn rawler_preview(path: &Path, max_pixels: u32) -> Result<Decoded> {
    std::panic::catch_unwind(|| rawler_preview_unguarded(path, max_pixels))
        .unwrap_or_else(|_| bail!("rawler panicked reading the preview"))
}

fn rawler_preview_unguarded(path: &Path, max_pixels: u32) -> Result<Decoded> {
    let started = std::time::Instant::now();
    let source = rawler::rawsource::RawSource::new(path)?;
    let decoder = rawler::get_decoder(&source)?;
    let params = rawler::decoders::RawDecodeParams::default();
    let opened = started.elapsed();
    let image = decoder
        .preview_image(&source, &params)
        .ok()
        .flatten()
        .or_else(|| decoder.thumbnail_image(&source, &params).ok().flatten())
        .context("No embedded preview")?;
    let decoded = started.elapsed();
    let (pw, ph) = (image.width(), image.height());
    let orientation = decoder.raw_metadata(&source, &params).ok().and_then(|m| m.exif.orientation).unwrap_or(1);
    let read_metadata = started.elapsed();
    let mut image = image.thumbnail(max_pixels, max_pixels);
    crate::trace::event("raw_preview", || {
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        serde_json::json!({"open_ms": ms(opened), "decode_ms": ms(decoded - opened), "metadata_ms": ms(read_metadata - decoded), "shrink_ms": ms(started.elapsed() - read_metadata), "preview": [pw, ph]})
    });
    image = match orientation {
        2 => image.fliph(),
        3 => image.rotate180(),
        4 => image.flipv(),
        5 => image.rotate90().fliph(),
        6 => image.rotate90(),
        7 => image.rotate270().fliph(),
        8 => image.rotate270(),
        _ => image,
    };
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        bail!("Empty preview");
    }
    Ok(Decoded { rgba: rgba.into_raw(), width, height, full: upright((pw, ph), (width, height)) })
}

/// A preview's size turned as its picture `shown` is.
fn upright(size: (u32, u32), shown: (u32, u32)) -> Size {
    let turned = (size.0 > size.1) != (shown.0 > shown.1);
    let (width, height) = if turned { (size.1, size.0) } else { size };
    Size::new(width as f64, height as f64)
}

/// The photograph at once, laid out at its full size so the canvas doesn't
/// jump when the developed render arrives. RAW: the embedded preview.
pub fn placeholder(path: &Path) -> Option<(Picture, Size)> {
    let (rgba, width, height, full) = placeholder_pixels(path)?;
    Some((Picture::new(rgba, width, height), full))
}

/// `placeholder`'s RGBA pixels, kept on the CPU (Compare's stand-in).
pub fn placeholder_pixels(path: &Path) -> Option<(Vec<u8>, u32, u32, Size)> {
    com_thread();
    let raw = is_raw(path);
    let decoded = if raw { raw_preview(path, 2048).ok()? } else { decode_file(path, 2048, false).ok()? };
    let full = if raw { Size::new(decoded.width as f64, decoded.height as f64) } else { decoded.full };
    Some((decoded.rgba, decoded.width, decoded.height, full))
}

/// The camera's own picture for a photograph without a film, `pixels` on
/// its long side at most, and its whole size: a RAW's largest embedded
/// preview, the file itself otherwise.
pub fn camera_picture(path: &Path, pixels: u32) -> Option<(Picture, Size)> {
    com_thread();
    let decoded = if is_raw(path) { raw_preview(path, pixels).ok()? } else { decode_file(path, pixels, false).ok()? };
    Some((Picture::new(decoded.rgba, decoded.width, decoded.height), decoded.full))
}

/// Show Original for JPEG, PNG and TIFF: the file itself with its colour
/// profile, at the preview's size.
pub fn original(path: &Path, max_pixels: u32) -> Result<(Vec<u8>, u32, u32)> {
    com_thread();
    let decoded = decode_file(path, max_pixels, true)?;
    Ok((decoded.rgba, decoded.width, decoded.height))
}

/// The photograph's shape as shown upright, from its header alone: a RAW's
/// largest embedded preview (when its IFDs say how it's turned), else the
/// file's own size and orientation from its header.
pub fn header_ratio(path: &Path) -> Option<f64> {
    if is_raw(path) {
        let previews = crate::embedded_preview::find(path)?;
        previews.orientation?;
        return previews.ratio();
    }
    if spektrafilm_io::heic::is_heic_path(path) {
        let (w, h) = spektrafilm_io::heic::probe_dimensions(path).ok()?;
        return (w > 0 && h > 0).then_some(w as f64 / h as f64);
    }
    backend::non_raw_header_ratio(path)
}

/// The small thumbnail a camera writes into its RAWs, as its JPEG: some
/// 8 KB beside the header, where the previews the strip and grid show are
/// most of a megabyte. Shown until one of those is read.
pub struct Small {
    jpeg: Vec<u8>,
    orientation: Option<u16>,
    /// The photograph's shape, upright.
    ratio: f64,
}

/// The small thumbnail's long side and length at most.
const SMALL_PIXELS: u32 = 320;
const SMALL_BYTES: u64 = 64 << 10;

impl Small {
    pub fn bytes(&self) -> usize {
        self.jpeg.len()
    }

    /// As BGRA, upright, without the bands that fill it to 4:3.
    pub fn decode(&self) -> Option<(Vec<u8>, u32, u32)> {
        let decoded = decode_jpeg(&self.jpeg, SMALL_PIXELS, self.orientation).ok()?;
        let (rgba, width, height) = centre_crop(decoded.rgba, decoded.width, decoded.height, self.ratio);
        Some((to_bgra(rgba), width, height))
    }
}

/// The middle of a picture, cut to `ratio` (width ÷ height).
fn centre_crop(rgba: Vec<u8>, width: u32, height: u32, ratio: f64) -> (Vec<u8>, u32, u32) {
    let (w, h) = (width as f64, height as f64);
    let cut_w = if w > h * ratio { ((h * ratio).floor() as u32).clamp(1, width) } else { width };
    let cut_h = if w > h * ratio { height } else { ((w / ratio).floor() as u32).clamp(1, height) };
    // Within a pixel of it already.
    if !(ratio.is_finite() && ratio > 0.0) || (width - cut_w <= 1 && height - cut_h <= 1) {
        return (rgba, width, height);
    }
    let (left, top) = (((width - cut_w).div_ceil(2)) as usize, ((height - cut_h).div_ceil(2)) as usize);
    let (stride, row) = (width as usize * 4, cut_w as usize * 4);
    let mut out = Vec::with_capacity(row * cut_h as usize);
    for y in top..top + cut_h as usize {
        let start = y * stride + left * 4;
        out.extend_from_slice(&rgba[start..start + row]);
    }
    (out, cut_w, cut_h)
}

/// `header_ratio`, and a RAW's small thumbnail read along with it.
pub fn header(path: &Path) -> (Option<f64>, Option<Small>) {
    if !is_raw(path) {
        return (header_ratio(path), None);
    }
    let Some(mut open) = crate::embedded_preview::open(path) else { return (None, None) };
    let previews = open.previews();
    let orientation = previews.orientation;
    let Some(ratio) = orientation.and_then(|_| previews.ratio()) else { return (None, None) };
    let small = previews.small(SMALL_PIXELS, SMALL_BYTES);
    (Some(ratio), small.and_then(|j| open.bytes(&j)).map(|jpeg| Small { jpeg, orientation, ratio }))
}

fn to_bgra(mut rgba: Vec<u8>) -> Vec<u8> {
    for p in rgba.chunks_exact_mut(4) {
        p.swap(0, 2);
        p[3] = 255;
    }
    rgba
}

/// A strip or grid thumbnail, as BGRA: the embedded preview of a RAW, the
/// file itself otherwise, `pixels` on its long side at most.
pub fn read(path: &Path, pixels: u32) -> Option<(Vec<u8>, u32, u32)> {
    let decoded = if is_raw(path) { raw_preview(path, pixels).ok()? } else { decode_file(path, pixels, false).ok()? };
    Some((to_bgra(decoded.rgba), decoded.width, decoded.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes an asymmetric 4-quadrant RGB image as JPEG (different colour in
    /// each corner so every rotation/flip is unambiguous).
    fn quadrant_jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut img = image::RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let color = match (x < w / 2, y < h / 2) {
                    (true, true) => [240, 20, 20],   // top-left: red
                    (false, true) => [20, 240, 20],  // top-right: green
                    (true, false) => [20, 20, 240],  // bottom-left: blue
                    (false, false) => [240, 240, 240], // bottom-right: white
                };
                img.put_pixel(x, y, image::Rgb(color));
            }
        }
        let mut out = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 100);
        enc.encode_image(&img).unwrap();
        out
    }

    #[test]
    fn decode_jpeg_applies_all_eight_exif_orientations() {
        com_thread();
        let jpeg = quadrant_jpeg(32, 16);
        let base = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap();
        for o in 1u16..=8 {
            let expected = match o {
                2 => base.fliph(),
                3 => base.rotate180(),
                4 => base.flipv(),
                5 => base.rotate90().fliph(),
                6 => base.rotate90(),
                7 => base.rotate270().fliph(),
                8 => base.rotate270(),
                _ => base.clone(),
            }
            .to_rgba8();
            let got = decode_jpeg(&jpeg, 32, Some(o)).unwrap();
            assert_eq!((got.width, got.height), expected.dimensions(), "orientation {o}");
            let expected_full = if o >= 5 { Size::new(16.0, 32.0) } else { Size::new(32.0, 16.0) };
            assert_eq!(got.full, expected_full, "full size for orientation {o}");
            let diff: f64 = got
                .rgba
                .chunks_exact(4)
                .zip(expected.as_raw().chunks_exact(4))
                .map(|(a, b)| {
                    assert_eq!(a[3], 255, "opaque alpha for orientation {o}");
                    ((a[0] as f64 - b[0] as f64).abs() + (a[1] as f64 - b[1] as f64).abs() + (a[2] as f64 - b[2] as f64).abs()) / 3.0
                })
                .sum::<f64>()
                / (got.width * got.height) as f64;
            assert!(diff < 4.0, "orientation {o}: mean RGB diff {diff:.2}");
        }
    }

    #[test]
    fn a_small_thumbnail_loses_its_bands_and_keeps_its_middle() {
        // 160 × 120 with a 3:2 picture in it: rows 7 to 112 are the picture.
        let mut rgba = vec![0u8; 160 * 120 * 4];
        rgba[7 * 160 * 4..113 * 160 * 4].fill(200);
        let (cut, w, h) = centre_crop(rgba.clone(), 160, 120, 1.5);
        assert_eq!((w, h, cut.len()), (160, 106, 160 * 106 * 4));
        assert!(cut.iter().all(|&v| v == 200), "no band left");
        // Turned upright, the bands stand at its sides.
        let (cut, w, h) = centre_crop(vec![1; 120 * 160 * 4], 120, 160, 1.0 / 1.5);
        assert_eq!((w, h, cut.len()), (106, 160, 106 * 160 * 4));
        // Already its shape, or no shape to cut to: left alone.
        assert_eq!(centre_crop(vec![1; 160 * 107 * 4], 160, 107, 1.5).2, 107);
        assert_eq!(centre_crop(rgba, 160, 120, f64::NAN).2, 120);
    }

    #[test]
    fn decode_jpeg_refuses_truncated_input() {
        com_thread();
        let jpeg = quadrant_jpeg(64, 48);
        assert!(decode_jpeg(&jpeg, 64, None).is_ok());
        assert!(decode_jpeg(&jpeg[..jpeg.len() / 2], 64, None).is_err());
    }

    /// `NEGS_PREVIEW_FOLDER=<folder>`: each RAW's small thumbnail against
    /// the preview it stands in for: the same shape, nearly the same picture.
    #[test]
    #[ignore]
    fn small_thumbnails_match_the_previews() {
        let Some(folder) = std::env::var_os("NEGS_PREVIEW_FOLDER") else { return };
        com_thread();
        let mut paths: Vec<_> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()).filter(|p| is_raw(p)).collect();
        paths.sort();
        let (mut failures, mut without) = (vec![], 0);
        for path in &paths {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let (Some(small), Some((bgra, w, h))) = (header(path).1, read(path, 384)) else {
                without += 1;
                println!("  none {name}");
                continue;
            };
            let bytes = small.bytes();
            let started = std::time::Instant::now();
            let (stand_in, sw, sh) = small.decode().unwrap();
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let shape = (sw as f64 / sh as f64) / (w as f64 / h as f64) - 1.0;
            let real = image::imageops::resize(&image::RgbaImage::from_raw(w, h, bgra).unwrap(), sw, sh, image::imageops::FilterType::Triangle);
            let diff = stand_in.iter().zip(real.as_raw()).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / stand_in.len() as f64;
            // The first and last rows and columns: a band left there is black.
            let edge = |x: u32, y: u32| stand_in[((y * sw + x) * 4 + 1) as usize] as f64 - real.get_pixel(x, y)[1] as f64;
            let sides = [
                (0..sw).map(|x| edge(x, 0)).sum::<f64>() / sw as f64,
                (0..sw).map(|x| edge(x, sh - 1)).sum::<f64>() / sw as f64,
                (0..sh).map(|y| edge(0, y)).sum::<f64>() / sh as f64,
                (0..sh).map(|y| edge(sw - 1, y)).sum::<f64>() / sh as f64,
            ];
            println!("{ms:>5.2} ms {bytes:>6} B {sw}x{sh} vs {w}x{h} shape {shape:+.3} diff {diff:.1} edges {sides:.0?} {name}");
            if shape.abs() > 0.02 || diff > 12.0 {
                failures.push(name);
            }
        }
        println!("{} RAWs, {without} without", paths.len());
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// `NEGS_PREVIEW_FOLDER=<folder>`: each RAW's preview from its header
    /// against rawler's, as the strip reads them: the same shape and
    /// orientation, and nearly the same picture.
    #[test]
    #[ignore]
    fn header_previews_match_rawlers() {
        let Some(folder) = std::env::var_os("NEGS_PREVIEW_FOLDER") else { return };
        com_thread();
        let mut paths: Vec<_> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()).filter(|p| is_raw(p)).collect();
        paths.sort();
        let mut failures = vec![];
        for path in &paths {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let started = std::time::Instant::now();
            let fast = crate::embedded_preview::find(path)
                .and_then(|p| p.for_size(432).map(|j| (p.clone(), j)))
                .and_then(|(p, j)| crate::embedded_preview::bytes(path, &j).map(|b| (p, b)))
                .map(|(p, b)| decode_jpeg(&b, 432, p.orientation));
            let fast_ms = started.elapsed().as_secs_f64() * 1000.0;
            let started = std::time::Instant::now();
            let slow = rawler_preview(path, 432);
            let slow_ms = started.elapsed().as_secs_f64() * 1000.0;
            match (fast, slow) {
                (Some(Ok(a)), Ok(b)) => {
                    let ratio = |d: &Decoded| d.width as f64 / d.height as f64;
                    let shape = (ratio(&a) - ratio(&b)).abs() / ratio(&b);
                    let diff = if (a.width, a.height) == (b.width, b.height) {
                        a.rgba.iter().zip(&b.rgba).map(|(x, y)| (*x as f64 - *y as f64).abs()).sum::<f64>() / a.rgba.len() as f64
                    } else {
                        f64::NAN
                    };
                    println!("{fast_ms:>6.1} ms vs {slow_ms:>6.1} ms {}x{} vs {}x{} shape {shape:.4} diff {diff:.2} {name}", a.width, a.height, b.width, b.height);
                    if shape > 0.02 || diff > 12.0 {
                        failures.push(name);
                    }
                }
                (None, Ok(_)) => println!("  none   rawler {slow_ms:.0} ms {name}"),
                (fast, slow) => println!("  fast {:?} slow {:?} {name}", fast.map(|f| f.err().map(|e| e.to_string())), slow.err().map(|e| e.to_string())),
            }
        }
        assert!(failures.is_empty(), "{failures:?}");
    }

    #[test]
    fn heic_thumbnail_header_brightness_and_xmp_rating_roundtrip() {
        let dir = std::env::temp_dir().join(format!("negs-heic-app-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.heic");

        let (w, h) = (96u32, 64u32);
        let mut data = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                data.push(x as f32 / (w - 1) as f32);
                data.push(y as f32 / (h - 1) as f32);
                data.push((x + y) as f32 / (w + h - 2) as f32);
            }
        }
        let img = spektrafilm_math::image::ImageBuf::from_data(w, h, data);
        let opts = spektrafilm_io::save::SaveOptions {
            jpeg_quality: 92,
            bit_depth: Some(10),
            color_space: "Display P3".into(),
            ..Default::default()
        };
        spektrafilm_io::save::save_image_with_options(&img, &path, None, &opts).unwrap();

        // Thumbnail & header ratio via bundled libheif
        let ratio = header_ratio(&path).expect("HEIC header ratio");
        assert!((ratio - 1.5).abs() < 0.01, "ratio={ratio}");
        let thumb = decode_file(&path, 64, true).expect("HEIC thumbnail decode");
        assert_eq!((thumb.width, thumb.height), (64, 43));
        assert_eq!(thumb.full, Size::new(96.0, 64.0));

        // Brightness reference works on HEIC (kept at <= LONG_SIDE=512).
        let ref_png = crate::brightness::file_reference(&path, (w, h)).expect("HEIC brightness ref");
        let ref_img = image::load_from_memory(&ref_png).unwrap();
        assert_eq!((ref_img.width(), ref_img.height()), (w, h));

        // XMP rating insert (4) and replace (-1) both stay valid for libheif
        let inserted = negs_library::xmp::embed_in_file(&path, 4).expect("embed rating 4");
        assert!(inserted);
        assert_eq!(negs_library::xmp::read_rating(&std::fs::read(&path).unwrap()), Some(4));
        let dec1 = spektrafilm_io::load_image_colour(&path, spektrafilm_io::Formats::Any, Default::default(), Default::default(), &Default::default()).unwrap();
        assert_eq!((dec1.image.width, dec1.image.height), (w, h));

        let replaced = negs_library::xmp::embed_in_file(&path, -1).expect("replace rating -1");
        assert!(replaced);
        assert_eq!(negs_library::xmp::read_rating(&std::fs::read(&path).unwrap()), Some(-1));
        let dec2 = spektrafilm_io::load_image_colour(&path, spektrafilm_io::Formats::Any, Default::default(), Default::default(), &Default::default()).unwrap();
        assert_eq!((dec2.image.width, dec2.image.height), (w, h));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
