use std::{
    ffi::{CStr, CString, c_char},
    os::unix::ffi::OsStrExt,
    path::Path,
};

use anyhow::{Result, bail, ensure};
use rayon::prelude::*;
#[cfg(feature = "precision-f64")]
use spektrafilm_math::precision::from_f32;
use spektrafilm_math::{image::ImageBuf, precision::Scalar};

use crate::lens::Support;
use super::{RawDecodeOptions, RawDecoder, RawImage, UnsupportedRaw};

#[repr(C)]
struct NativeImage {
    pixels: *mut f32,
    width: u32,
    height: u32,
    monochrome: u32,
    lens_correction_supported: u32,
    orientation: u32,
    oriented: u32,
    full_width: u32,
    full_height: u32,
    major: i32,
    own_lens: u32,
    vignettes: u32,
    declined: [c_char; 768],
    version: [c_char; 32],
    error: [c_char; 768],
}

/// `SFLens` in apple_raw.m.
#[repr(C)]
struct NativeLens {
    entries: *const [f32; 4],
    count: u32,
    enabled: u32,
    over_apple: u32,
    any_size: u32,
    width: f64,
    height: f64,
    centre_x: f64,
    centre_y: f64,
    zoom: f64,
    reach: f64,
}

unsafe extern "C" {
    fn sf_apple_raw_decode(
        path: *const c_char,
        decoder_major: i32,
        orient: i32,
        as_shot: i32,
        lens_correction: i32,
        defer_orientation: i32,
        max_long_side: u32,
        own_lens_profile: i32,
        lens: *const NativeLens,
        first_view: i32,
        radial_share: f64,
        output: *mut NativeImage,
    ) -> i32;
    fn sf_apple_raw_free(pixels: *mut f32);
    fn sf_apple_raw_clear_cache();
}

/// Release any cached Apple `CIRAWFilter` (dropping its decoded sensor memory).
pub fn clear_cache() {
    unsafe { sf_apple_raw_clear_cache() };
}

impl Drop for NativeImage {
    fn drop(&mut self) {
        // The bridge always initializes this pointer to a malloc-owned buffer
        // or null; ownership never transfers to Rust's allocator.
        unsafe { sf_apple_raw_free(self.pixels) };
    }
}

pub struct AppleRawDecoder;

/// An exact generation for compatibility diagnostics. Normal imports use
/// AppleRawDecoder, which tries 9 and then 8 for every individual file.
pub(crate) struct AppleRawVersion(pub i32);

/// The generation a decode chose (0: none yet) and, when it chose 8 because
/// the file has no RAW 9, why 9 was declined.
#[derive(Default)]
pub(super) struct Attempt {
    used: i32,
    declined: Option<String>,
}

fn generation_name(major: i32) -> &'static str {
    if major == 9 { "Apple RAW 9" } else { "Apple RAW 8" }
}

/// Android's per-CFA GainMaps, which Apple's CIRAWFilter silently drops.
fn declined_gain_maps(path: &Path) -> Result<()> {
    if crate::gain_map::has_cfa_gain_maps(path) {
        return Err(UnsupportedRaw(
            "DNG carries CFA GainMap opcodes (OpcodeList2); deferring to rawler".into(),
        )
        .into());
    }
    Ok(())
}

/// See [`super::decode_first_view`].
pub(super) fn decode_first_view(path: &Path, options: RawDecodeOptions) -> Result<RawImage> {
    declined_gain_maps(path)?;
    decode_apple(8, path, options, &mut Attempt::default(), true)
}

impl RawDecoder for AppleRawDecoder {
    fn name(&self) -> &'static str {
        "apple"
    }

    /// RAW 9 where this file's filter offers it, else RAW 8, chosen from one
    /// filter: asking for 9 first opened the file twice whenever it had no
    /// RAW 9 (~50 ms warm, ~180 ms cold). Otherwise as
    /// `decode_compatible(&[9, 8])`: a RAW 9 decode that fails later is tried
    /// with 8, fatal errors stop, and the failures read the same.
    fn decode(&self, path: &Path, options: RawDecodeOptions) -> Result<RawImage> {
        options.white_balance.validate()?;
        // Apple's CIRAWFilter silently drops Android per-CFA GainMaps in
        // OpcodeList2 ("mismatch in green channels"), leaving phone DNGs with
        // dark, yellow-tinted corners. Defer those files to rawler, which
        // applies DNG GainMaps before demosaicing.
        declined_gain_maps(path)?;
        let mut attempt = Attempt::default();
        let first = decode_generation(0, path, options, &mut attempt);
        let mut failures = Vec::new();
        if let Some(declined) = attempt.declined {
            let error: anyhow::Error = UnsupportedRaw(declined).into();
            failures.push(format!("{}: {error:#}", generation_name(9)));
        }
        // Before a generation was chosen it failed as asking for 9 would.
        let tried = if attempt.used == 8 { 8 } else { 9 };
        match first {
            Ok(raw) => return Ok(raw),
            Err(error) if error.is::<UnsupportedRaw>() => failures.push(format!("{}: {error:#}", generation_name(tried))),
            Err(error) => return Err(error.context(format!("{} failed", generation_name(tried)))),
        }
        if tried == 9 {
            match AppleRawVersion(8).decode(path, options) {
                Ok(raw) => return Ok(raw),
                Err(error) if error.is::<UnsupportedRaw>() => failures.push(format!("{}: {error:#}", generation_name(8))),
                Err(error) => return Err(error.context(format!("{} failed", generation_name(8)))),
            }
        }
        Err(UnsupportedRaw(failures.join("; ")).into())
    }
}

impl RawDecoder for AppleRawVersion {
    fn name(&self) -> &'static str {
        generation_name(self.0)
    }

    fn decode(&self, path: &Path, options: RawDecodeOptions) -> Result<RawImage> {
        decode_generation(self.0, path, options, &mut Attempt::default())
    }
}

/// The corrections Negs reads itself ([`crate::lens`]), as everywhere else, by
/// a Core Image kernel that is part of Apple's development; Apple's own for a
/// lens it alone knows. `major` 9 or 8, or 0 for 9 if the file offers it, else
/// 8 (`attempt` says which).
///
/// Edits from before the lens database (`database` off) have what they always
/// had: Apple's correction where it supports the file, which is of distortion
/// only, otherwise the recorded one applied to the developed pixels.
fn decode_generation(major: i32, path: &Path, options: RawDecodeOptions, attempt: &mut Attempt) -> Result<RawImage> {
    decode_apple(major, path, options, attempt, false)
}

fn decode_apple(major: i32, path: &Path, options: RawDecodeOptions, attempt: &mut Attempt, first_view: bool) -> Result<RawImage> {
    options.white_balance.validate()?;
    // Read before decoding, so Apple can leave such a file unoriented, and
    // so a reduced read stays whole for a file Negs corrects itself.
    let database = options.lens_correction.database;
    let profile_read = database || options.lens_correction.enabled || options.max_long_side > 0;
    let profile = if profile_read { crate::lens::read_profile_for_apple(path, options.lens_correction) } else { None };
    decode_with(major, path, options, attempt, profile_read, profile, first_view)
}

/// [`decode_generation`] with the file's lens corrections, if they were read.
pub(super) fn decode_with(
    major: i32,
    path: &Path,
    options: RawDecodeOptions,
    attempt: &mut Attempt,
    profile_read: bool,
    profile: Option<crate::lens::Profile>,
    first_view: bool,
) -> Result<RawImage> {
    let database = options.lens_correction.database;
    let chosen = profile.as_ref().is_some_and(|p| p.chosen());
    let own_lens = profile.as_ref().is_some_and(|p| options.lens_correction.applies(p));
    // The database's corrections fit a reduced read as they do a whole one.
    let needs_whole = profile.as_ref().is_some_and(|p| p.source != crate::lens::Source::Lensfun);
    let file = path;
    let placed = profile.as_ref().filter(|_| database).and_then(|profile| {
        let (size, area) = crate::lens_frame(path, profile)?;
        Some((profile.table(size, area)?, profile.clone()))
    });
    let native_lens = placed.as_ref().map(|(table, profile)| NativeLens {
        entries: table.entries.as_ptr(),
        count: table.entries.len() as u32,
        enabled: options.lens_correction.enabled.into(),
        over_apple: profile.corrects_distortion().into(),
        any_size: (profile.source == crate::lens::Source::Lensfun).into(),
        width: table.size.0 as f64,
        height: table.size.1 as f64,
        centre_x: table.centre.0,
        centre_y: table.centre.1,
        zoom: table.zoom,
        reach: table.reach,
    });
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut native = NativeImage {
        pixels: std::ptr::null_mut(),
        width: 0,
        height: 0,
        monochrome: 0,
        lens_correction_supported: 0,
        orientation: 1,
        oriented: 0,
        full_width: 0,
        full_height: 0,
        major: 0,
        own_lens: 0,
        vignettes: 0,
        declined: [0; 768],
        version: [0; 32],
        error: [0; 768],
    };
    let status = unsafe {
        sf_apple_raw_decode(
            path.as_ptr(),
            major,
            options.apply_orientation.into(),
            (options.white_balance.mode == crate::RawWhiteBalanceMode::AsShot).into(),
            options.lens_correction.enabled.into(),
            own_lens.into(),
            options.max_long_side,
            needs_whole.into(),
            native_lens.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
            first_view.into(),
            crate::lens::Profile::apples_share(profile.as_ref(), options.lens_correction),
            &mut native,
        )
    };
    // The native strings are bounded and snprintf-terminated.
    attempt.used = native.major;
    if native.declined[0] != 0 {
        attempt.declined = Some(unsafe { CStr::from_ptr(native.declined.as_ptr()) }.to_string_lossy().into_owned());
    }
    if status != 0 {
        let error = unsafe { CStr::from_ptr(native.error.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        if status == 1 {
            return Err(UnsupportedRaw(error).into());
        }
        bail!("Apple RAW decode failed: {error}");
    }
    let count = (native.width as usize)
        .checked_mul(native.height as usize)
        .filter(|&n| n > 0 && n <= 200_000_000)
        .ok_or_else(|| anyhow::anyhow!("Invalid Apple RAW dimensions"))?;
    ensure!(!native.pixels.is_null(), "Apple RAW returned no pixels");
    // Successful native rendering owns exactly width*height*4 float32
    // components. Drop releases the buffer on every Rust error path.
    let rgba = unsafe { std::slice::from_raw_parts(native.pixels, count * 4) };
    if !rgba.par_chunks_exact(4).all(|p| p[..3].iter().all(|v| v.is_finite())) {
        return Err(UnsupportedRaw("Apple RAW returned non-finite RGB values".into()).into());
    }
    let mut rgb = vec![0.0f32; count * 3];
    rgb.par_chunks_exact_mut(3)
        .zip(rgba.par_chunks_exact(4))
        .for_each(|(out, pixel)| out.copy_from_slice(&pixel[..3]));
    let (width, height, monochrome) = (native.width, native.height, native.monochrome != 0);
    let own_lens_done = native.own_lens != 0;
    let vignettes = database && native.vignettes != 0;
    let mut lens_support = match &placed {
        Some((_, profile)) if own_lens_done => Support::of(Some(profile)),
        _ if native.lens_correction_supported != 0 => Support::Recorded(crate::lens::Parts::default()),
        _ => Support::None,
    };
    // Orientation still to apply: Apple left it to us (deferred) or the
    // caller asked for none.
    let pending = if options.apply_orientation && native.oriented == 0 { native.orientation as u16 } else { 1 };
    // Apple rotated the pixels by a quarter turn, so its unoriented extent
    // is transposed.
    let transposed = native.oriented != 0 && native.orientation >= 5;
    // Upright, as the image will be once `pending` is applied.
    let full = if pending >= 5 { (native.full_height, native.full_width) } else { (native.full_width, native.full_height) };
    let reduced_from = ((native.full_width, native.full_height) != (native.width, native.height)).then_some(full);
    let decoder_version = Some(unsafe { CStr::from_ptr(native.version.as_ptr()) }
        .to_string_lossy().into_owned());
    drop(native);
    // Decide before `finish_rgb` whether Negs will run a recorded lens warp
    // after WB: when it does, the warp mixes R/G/B across shifted coordinates
    // so WB cannot be deferred past it without changing pixels. The
    // database's goes before WB.
    let negs_lens = if !lens_support.any() {
        let profile = if profile_read { profile } else { crate::lens::read_profile_for_apple(file, options.lens_correction) };
        profile.and_then(|profile| {
            let (w, h) = (width as usize, height as usize);
            let size = if transposed { (h, w) } else { (w, h) };
            crate::lens_placement(file, &profile, size).map(|area| {
                lens_support = Support::of(Some(&profile));
                (profile, area)
            })
        })
    } else {
        None
    };
    let negs_lens = negs_lens.filter(|(profile, _)| options.lens_correction.applies(profile))
        .map(|(profile, area)| (if monochrome { profile.monochrome() } else { profile }, area));
    let early = negs_lens.as_ref().is_some_and(|(profile, _)| profile.precedes_white_balance());
    let wb_base = if monochrome {
        crate::RawWbBase::Monochrome
    } else if options.defer_wb_adjustment
        && options.white_balance.mode != crate::RawWhiteBalanceMode::AsShot
        && (early || negs_lens.is_none())
    {
        crate::RawWbBase::D65Unadjusted
    } else {
        crate::RawWbBase::Fixed
    };
    // Unclamped: colours outside sRGB arrive as negative coordinates and
    // the spectral model takes them; only non-finite values are refused.
    let finish = wb_base != crate::RawWbBase::D65Unadjusted;
    if finish && !early {
        crate::white_balance::finish_rgb(&mut rgb, options.white_balance, monochrome)?;
    }
    #[cfg(not(feature = "precision-f64"))]
    let data: Vec<Scalar> = rgb;
    #[cfg(feature = "precision-f64")]
    let data: Vec<Scalar> = rgb.into_par_iter().map(from_f32).collect();
    let mut image = ImageBuf::from_data(width, height, data);
    if let Some((profile, area)) = negs_lens {
        // Enabled with a profile means Apple left the image unoriented.
        crate::lens::apply(&mut image, &profile, area);
        if finish && early && !monochrome
            && let Some(matrix) = crate::wb_adjustment_matrix(options.white_balance)
        {
            crate::white_balance::apply_image(&mut image, &matrix);
        }
    }
    // What Apple corrects unasked comes in the amount set too, beside any lens
    // but one picked by hand.
    if vignettes && !chosen
        && let Support::Recorded(parts) | Support::Database(_, parts) = &mut lens_support
    {
        parts.vignetting = true;
    }
    Ok(RawImage {
        image: image.oriented(pending),
        reduced_from,
        lens_support,
        decoder_version,
        wb_base,
    })
}
