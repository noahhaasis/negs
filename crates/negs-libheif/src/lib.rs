//! Safe Rust wrapper around vendored libheif (1.23.7) + libde265 (1.1.3) +
//! x265 (4.1, 8-bit & 10-bit).

use std::ffi::CStr;
use std::os::raw::c_char;
use std::ptr;
use std::sync::Once;

#[repr(C)]
struct RawProbe {
    width: u32,
    height: u32,
    bit_depth: u8,
    has_alpha: u8,
    has_thumbnail: u8,
    _pad: u8,
}

#[repr(C)]
struct RawDecoded {
    pixels: *mut u8,
    pixels_len: usize,
    width: u32,
    height: u32,
    full_width: u32,
    full_height: u32,
    bit_depth: u8,
    is_u16: u8,
    has_alpha: u8,
    has_nclx: u8,
    nclx: [u8; 4],
    icc: *mut u8,
    icc_len: usize,
    exif: *mut u8,
    exif_len: usize,
    xmp: *mut u8,
    xmp_len: usize,
    error: *mut c_char,
}

#[repr(C)]
struct RawEncoded {
    data: *mut u8,
    data_len: usize,
    error: *mut c_char,
}

#[repr(C)]
struct RawEncodeParams {
    pixels: *const u8,
    pixels_len: usize,
    width: u32,
    height: u32,
    bit_depth: u8,
    quality: u8,
    lossless: u8,
    has_nclx: u8,
    nclx: [u8; 4],
    icc: *const u8,
    icc_len: usize,
    exif: *const u8,
    exif_len: usize,
    xmp: *const u8,
    xmp_len: usize,
}

unsafe extern "C" {
    fn negs_heif_init();
    fn negs_heif_probe(data: *const u8, len: usize, out: *mut RawProbe, err: *mut *mut c_char) -> i32;
    fn negs_heif_read_exif(data: *const u8, len: usize, out: *mut *mut u8, out_len: *mut usize) -> i32;
    fn negs_heif_decode(data: *const u8, len: usize, thumb_min_long_side: u32) -> RawDecoded;
    fn negs_heif_encode(params: *const RawEncodeParams) -> RawEncoded;
    fn negs_heif_free_decoded(d: *mut RawDecoded);
    fn negs_heif_free_encoded(e: *mut RawEncoded);
    fn negs_heif_free_bytes(ptr: *mut u8);
    fn negs_heif_free_string(ptr: *mut c_char);
}

fn ensure_init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| unsafe { negs_heif_init() });
}

fn take_c_string(ptr: *mut c_char) -> String {
    if ptr.is_null() {
        return "unknown libheif error".to_string();
    }
    let s = unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned();
    unsafe { negs_heif_free_string(ptr) };
    s
}

unsafe fn copy_opt_bytes(ptr: *const u8, len: usize) -> Option<Vec<u8>> {
    if ptr.is_null() || len == 0 {
        None
    } else {
        Some(unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec())
    }
}

/// Basic metadata from a HEIF header, without decoding any pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeInfo {
    pub width: u32,
    pub height: u32,
    pub bit_depth: u8,
    pub has_alpha: bool,
    pub has_thumbnail: bool,
}

/// Decoded interleaved RGB pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeifPixels {
    Rgb8(Vec<u8>),
    /// Interleaved RGB in little-endian `u16` samples holding `0..=((1 << bit_depth) - 1)`.
    RgbU16(Vec<u16>),
}

/// Fully decoded HEIF image with colour profiles and metadata.
#[derive(Clone, Debug)]
pub struct DecodedHeif {
    pub pixels: HeifPixels,
    pub width: u32,
    pub height: u32,
    pub full_width: u32,
    pub full_height: u32,
    pub bit_depth: u8,
    pub has_alpha: bool,
    /// `[primaries, transfer, matrix, full_range]`.
    pub nclx: Option<[u8; 4]>,
    pub icc: Option<Vec<u8>>,
    /// Raw TIFF-structured EXIF starting at `II*\0` or `MM\0*`.
    pub exif: Option<Vec<u8>>,
    pub xmp: Option<Vec<u8>>,
}

/// Pixel buffer passed to [`encode`].
pub enum EncodePixels<'a> {
    Rgb8(&'a [u8]),
    /// Interleaved 10-bit RGB samples in `0..=1023`.
    Rgb10(&'a [u16]),
}

/// Parameters for encoding a HEIC still image via x265.
pub struct EncodeInput<'a> {
    pub pixels: EncodePixels<'a>,
    pub width: u32,
    pub height: u32,
    /// Lossy quality (`1..=100`). Ignored when `lossless` is true.
    pub quality: u8,
    pub lossless: bool,
    /// Optional `[primaries, transfer, matrix, full_range]` NCLX code.
    pub nclx: Option<[u8; 4]>,
    pub icc: Option<&'a [u8]>,
    /// Optional raw TIFF EXIF block starting at `II*\0` or `MM\0*`.
    pub exif: Option<&'a [u8]>,
    pub xmp: Option<&'a [u8]>,
}

/// Read dimensions, bit depth, alpha and thumbnail presence from header only.
pub fn probe(bytes: &[u8]) -> Result<ProbeInfo, String> {
    ensure_init();
    let mut out = RawProbe {
        width: 0,
        height: 0,
        bit_depth: 0,
        has_alpha: 0,
        has_thumbnail: 0,
        _pad: 0,
    };
    let mut err: *mut c_char = ptr::null_mut();
    let rc = unsafe { negs_heif_probe(bytes.as_ptr(), bytes.len(), &mut out, &mut err) };
    if rc != 0 {
        return Err(take_c_string(err));
    }
    Ok(ProbeInfo {
        width: out.width,
        height: out.height,
        bit_depth: out.bit_depth,
        has_alpha: out.has_alpha != 0,
        has_thumbnail: out.has_thumbnail != 0,
    })
}

/// Extract raw TIFF-structured EXIF block from header only (no pixel decode).
pub fn read_exif(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    ensure_init();
    let mut out: *mut u8 = ptr::null_mut();
    let mut out_len: usize = 0;
    let rc = unsafe { negs_heif_read_exif(bytes.as_ptr(), bytes.len(), &mut out, &mut out_len) };
    if rc == 0 && !out.is_null() && out_len > 0 {
        let vec = unsafe { std::slice::from_raw_parts(out, out_len) }.to_vec();
        unsafe { negs_heif_free_bytes(out) };
        Ok(Some(vec))
    } else if rc == 1 {
        Ok(None)
    } else {
        Err("failed to read HEIF EXIF metadata".to_string())
    }
}

/// Decode the primary image with transformations (`irot`/`imir`/`clap`) applied.
pub fn decode(bytes: &[u8]) -> Result<DecodedHeif, String> {
    decode_inner(bytes, 0)
}

/// Decode the smallest embedded thumbnail at least `min_long_side` pixels on
/// its long edge, falling back to the primary image if none qualifies.
pub fn decode_thumbnail(bytes: &[u8], min_long_side: u32) -> Result<DecodedHeif, String> {
    decode_inner(bytes, min_long_side.max(1))
}

fn decode_inner(bytes: &[u8], thumb_min_long_side: u32) -> Result<DecodedHeif, String> {
    ensure_init();
    let mut raw = unsafe { negs_heif_decode(bytes.as_ptr(), bytes.len(), thumb_min_long_side) };
    if !raw.error.is_null() {
        let msg = unsafe { CStr::from_ptr(raw.error) }.to_string_lossy().into_owned();
        unsafe { negs_heif_free_decoded(&mut raw) };
        return Err(msg);
    }
    let result = unsafe {
        let pixels = if raw.is_u16 != 0 {
            let bytes_slice = std::slice::from_raw_parts(raw.pixels, raw.pixels_len);
            let mut vals = Vec::with_capacity(bytes_slice.len() / 2);
            for chunk in bytes_slice.chunks_exact(2) {
                vals.push(u16::from_le_bytes([chunk[0], chunk[1]]));
            }
            HeifPixels::RgbU16(vals)
        } else {
            HeifPixels::Rgb8(std::slice::from_raw_parts(raw.pixels, raw.pixels_len).to_vec())
        };
        DecodedHeif {
            pixels,
            width: raw.width,
            height: raw.height,
            full_width: raw.full_width,
            full_height: raw.full_height,
            bit_depth: raw.bit_depth,
            has_alpha: raw.has_alpha != 0,
            nclx: (raw.has_nclx != 0).then_some(raw.nclx),
            icc: copy_opt_bytes(raw.icc, raw.icc_len),
            exif: copy_opt_bytes(raw.exif, raw.exif_len),
            xmp: copy_opt_bytes(raw.xmp, raw.xmp_len),
        }
    };
    unsafe { negs_heif_free_decoded(&mut raw) };
    Ok(result)
}

/// Encode an 8-bit or 10-bit RGB image as a HEIC byte vector.
pub fn encode(input: EncodeInput<'_>) -> Result<Vec<u8>, String> {
    ensure_init();
    let u16_bytes: Vec<u8>;
    let (pixels_ptr, pixels_len, bit_depth) = match input.pixels {
        EncodePixels::Rgb8(data) => (data.as_ptr(), data.len(), 8u8),
        EncodePixels::Rgb10(data) => {
            u16_bytes = data.iter().flat_map(|v| v.to_le_bytes()).collect();
            (u16_bytes.as_ptr(), u16_bytes.len(), 10u8)
        }
    };
    let (has_nclx, nclx) = match input.nclx {
        Some(n) => (1u8, n),
        None => (0u8, [0u8; 4]),
    };
    let params = RawEncodeParams {
        pixels: pixels_ptr,
        pixels_len,
        width: input.width,
        height: input.height,
        bit_depth,
        quality: input.quality.clamp(1, 100),
        lossless: u8::from(input.lossless),
        has_nclx,
        nclx,
        icc: input.icc.map_or(ptr::null(), |b| b.as_ptr()),
        icc_len: input.icc.map_or(0, |b| b.len()),
        exif: input.exif.map_or(ptr::null(), |b| b.as_ptr()),
        exif_len: input.exif.map_or(0, |b| b.len()),
        xmp: input.xmp.map_or(ptr::null(), |b| b.as_ptr()),
        xmp_len: input.xmp.map_or(0, |b| b.len()),
    };
    let mut raw = unsafe { negs_heif_encode(&params) };
    if !raw.error.is_null() {
        let msg = unsafe { CStr::from_ptr(raw.error) }.to_string_lossy().into_owned();
        unsafe { negs_heif_free_encoded(&mut raw) };
        return Err(msg);
    }
    let vec = unsafe { std::slice::from_raw_parts(raw.data, raw.data_len) }.to_vec();
    unsafe { negs_heif_free_encoded(&mut raw) };
    Ok(vec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient_rgb8(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                out.push(((x * 255) / (w - 1).max(1)) as u8);
                out.push(((y * 255) / (h - 1).max(1)) as u8);
                out.push((((x + y) * 255) / (w + h - 2).max(1)) as u8);
            }
        }
        out
    }

    fn gradient_rgb10(w: u32, h: u32) -> Vec<u16> {
        let mut out = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                out.push(((x * 1023) / (w - 1).max(1)) as u16);
                out.push(((y * 1023) / (h - 1).max(1)) as u16);
                out.push((((x + y) * 1023) / (w + h - 2).max(1)) as u16);
            }
        }
        out
    }

    fn minimal_tiff_exif() -> Vec<u8> {
        // Minimal little-endian TIFF header + 1 empty-ish IFD (Make = "Negs")
        let mut b = Vec::new();
        b.extend_from_slice(b"II*\0");
        b.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
        b.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
        b.extend_from_slice(&0x010Fu16.to_le_bytes()); // Make
        b.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        b.extend_from_slice(&5u32.to_le_bytes()); // "Negs\0"
        b.extend_from_slice(&26u32.to_le_bytes()); // offset
        b.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        b.extend_from_slice(b"Negs\0");
        b
    }

    #[test]
    fn roundtrip_8bit_with_metadata() {
        let (w, h) = (64, 48);
        let src = gradient_rgb8(w, h);
        let exif = minimal_tiff_exif();
        let xmp = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
        let fake_icc = b"dummy-icc-bytes-for-test".as_slice();
        let nclx = [12, 13, 1, 1]; // Display P3 / sRGB / BT.709 / full

        let heic = encode(EncodeInput {
            pixels: EncodePixels::Rgb8(&src),
            width: w,
            height: h,
            quality: 92,
            lossless: false,
            nclx: Some(nclx),
            icc: Some(fake_icc),
            exif: Some(&exif),
            xmp: Some(xmp),
        })
        .expect("encode 8-bit HEIC");

        let info = probe(&heic).expect("probe 8-bit HEIC");
        assert_eq!((info.width, info.height, info.bit_depth), (w, h, 8));

        let read_e = read_exif(&heic).expect("read_exif").expect("exif present");
        assert_eq!(read_e, exif);

        let dec = decode(&heic).expect("decode 8-bit HEIC");
        assert_eq!((dec.width, dec.height, dec.bit_depth), (w, h, 8));
        assert_eq!(dec.nclx, Some(nclx));
        assert_eq!(dec.icc.as_deref(), Some(fake_icc));
        assert_eq!(dec.exif.as_deref(), Some(exif.as_slice()));
        assert_eq!(dec.xmp.as_deref(), Some(xmp.as_slice()));

        let HeifPixels::Rgb8(px) = dec.pixels else {
            panic!("expected Rgb8");
        };
        assert_eq!(px.len(), src.len());
        let mean_err: f64 = src
            .iter()
            .zip(&px)
            .map(|(a, b)| (*a as f64 - *b as f64).abs())
            .sum::<f64>()
            / src.len() as f64;
        assert!(mean_err < 3.0, "mean error too high: {mean_err}");
    }

    #[test]
    fn roundtrip_10bit_lossy_and_lossless() {
        let (w, h) = (64, 48);
        let src = gradient_rgb10(w, h);
        let nclx = [9, 16, 9, 1]; // BT.2020 PQ full-range

        let lossy = encode(EncodeInput {
            pixels: EncodePixels::Rgb10(&src),
            width: w,
            height: h,
            quality: 95,
            lossless: false,
            nclx: Some(nclx),
            icc: None,
            exif: None,
            xmp: None,
        })
        .expect("encode 10-bit lossy HEIC");

        let info = probe(&lossy).expect("probe 10-bit");
        assert_eq!(info.bit_depth, 10);

        let dec = decode(&lossy).expect("decode 10-bit lossy");
        assert_eq!(dec.bit_depth, 10);
        assert_eq!(dec.nclx, Some(nclx));
        let HeifPixels::RgbU16(px) = dec.pixels else {
            panic!("expected RgbU16 for 10-bit HEIC");
        };
        assert_eq!(px.len(), src.len());
        let max_val = *px.iter().max().unwrap();
        assert!(max_val > 900 && max_val <= 1023, "unexpected 10-bit range max={max_val}");
        let mean_err: f64 = src
            .iter()
            .zip(&px)
            .map(|(a, b)| (*a as f64 - *b as f64).abs())
            .sum::<f64>()
            / src.len() as f64;
        assert!(mean_err < 8.0, "10-bit lossy mean error too high: {mean_err}");

        // Lossless 10-bit should preserve near-exact (or exact) values.
        let ll = encode(EncodeInput {
            pixels: EncodePixels::Rgb10(&src),
            width: w,
            height: h,
            quality: 100,
            lossless: true,
            nclx: Some([12, 13, 0, 1]), // RGB identity matrix
            icc: None,
            exif: None,
            xmp: None,
        })
        .expect("encode 10-bit lossless HEIC");
        let dec_ll = decode(&ll).expect("decode 10-bit lossless");
        let HeifPixels::RgbU16(px_ll) = dec_ll.pixels else {
            panic!("expected RgbU16 for lossless 10-bit HEIC");
        };
        let ll_mean_err: f64 = src
            .iter()
            .zip(&px_ll)
            .map(|(a, b)| (*a as f64 - *b as f64).abs())
            .sum::<f64>()
            / src.len() as f64;
        assert!(ll_mean_err < 2.0, "10-bit lossless mean error too high: {ll_mean_err}");
    }
}
