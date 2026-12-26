//! Fuji MakerNotes parser.
//!
//! Fuji MakerNotes are a self-contained little-endian TIFF-style IFD, prefixed
//! with the ASCII magic `"FUJIFILM"` followed by a 4-byte offset (from the
//! start of the magic) to the IFD itself.
//!
//! Tag IDs, formats, and value encodings follow ExifTool's `FujiFilm.pm`
//! (lib/Image/ExifTool/FujiFilm.pm), the de facto reference. Notable traps
//! encoded here so they are never "simplified" away again:
//! - ShadowTone/HighlightTone (0x1040/0x1041) are SIGNED LONGs whose stored
//!   value is the menu step times -16 (-64 = "+4 hardest").
//! - Clarity (0x100f) is a signed LONG scaled by 1000.
//! - NoiseReduction is 0x100e; 0x1050 is ShutterType.
//! - ColorChromeFXBlue is 0x104e; 0x104d is CropMode.
//! - GrainEffectRoughness 0x1047 signed (Off/Weak/Strong = 0/32/64);
//!   GrainEffectSize 0x104c unsigned (Off/Small/Large = 0/16/32).
//! - ColorTemperature is 0x1005. WhiteBalance 0x1002, 0xff0 = Kelvin.
//! - WhiteBalanceFineTune 0x100a packs two int32s; newer bodies divide by 20.
//! - ACROS/Monochrome variants have no FilmMode value; they ride Saturation.
//! - LensModulationOptimizer is 0x1045 (uint32 0/1). DigitalZoom is 0x1044
//!   (uint32; ExifTool divides by 8) and is NEVER an alias for it.
//!   PeripheralLighting is 0x3804 (uint16 0/1) in the Video group and is
//!   normally absent from still RAFs - absence, not a parse failure.

use std::collections::HashMap;

const MAGIC: &[u8; 8] = b"FUJIFILM";

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum TagValue {
    U16(u16),
    U32(u32),
    I16(i16),
    I32(i32),
    Str(String),
    Unknown,
}

/// Recipe fields recovered from Fuji MakerNotes, matching the roadmap's
/// target tag list.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct FujiRecipe {
    pub film_mode: Option<TagValue>,
    pub development_dynamic_range: Option<TagValue>,
    pub dynamic_range_setting: Option<TagValue>,
    /// Legacy 0x1400 DynamicRange tag (1=Standard, 3=Wide); some bodies,
    /// including the X-S10 on fw 3.11, write this instead of 0x1402.
    pub dynamic_range_legacy: Option<TagValue>,
    pub highlight_tone: Option<TagValue>,
    pub shadow_tone: Option<TagValue>,
    pub saturation: Option<TagValue>,
    pub sharpness: Option<TagValue>,
    pub noise_reduction: Option<TagValue>,
    pub color_chrome_effect: Option<TagValue>,
    pub color_chrome_fx_blue: Option<TagValue>,
    pub grain_effect_roughness: Option<TagValue>,
    pub grain_effect_size: Option<TagValue>,
    pub clarity: Option<TagValue>,
    pub white_balance: Option<TagValue>,
    pub white_balance_fine_tune: Option<TagValue>,
    /// Second component (blue) of the packed WhiteBalanceFineTune pair.
    pub white_balance_fine_tune_b: Option<TagValue>,
    pub color_temperature: Option<TagValue>,
    pub monochromatic_color: Option<TagValue>,
    /// 0x1045 LensModulationOptimizer (uint32 0/1). Raw register value is kept
    /// even when `decode()` cannot name the code.
    pub lens_modulation_optimizer: Option<TagValue>,
    /// 0x3804 PeripheralLighting (uint16 0/1, Video group). Absent on most
    /// still RAFs; absence is not an error.
    pub peripheral_lighting: Option<TagValue>,
    /// Any other recognized-but-unmapped tag, keyed by tag id, for debugging.
    pub raw_tags: HashMap<u16, TagValue>,
}

/// Recipe decoded into X-S10 menu-space values (the deliverable format).
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct DecodedRecipe {
    pub film_simulation: Option<String>,
    /// Menu steps, e.g. +2.0 / -1.0. None when off or unknown.
    pub highlight_tone: Option<f32>,
    pub shadow_tone: Option<f32>,
    pub color: Option<i8>,
    pub sharpness: Option<i8>,
    pub noise_reduction: Option<i8>,
    pub clarity: Option<i8>,
    pub dynamic_range: Option<String>,
    /// The level the camera actually used, when it recorded one.
    ///
    /// `dynamic_range` says what the dial was set to — `"Auto"` is a dial position, not a
    /// level — while `DevelopmentDynamicRange` records the level the body chose. On a
    /// DR-Auto frame at ISO ≥ 320 the body usually picks DR200 or DR400, which means the
    /// raw is one or two stops underexposed; rendering it as if no lift were needed is
    /// exactly the error that left 41 of 56 paired frames more than 30 code values dark
    /// in the camera-agreement run (2026-10-21).
    pub effective_dynamic_range: Option<String>,
    pub white_balance: Option<String>,
    pub kelvin: Option<u16>,
    /// (red shift, blue shift) after the /20 scaling.
    pub wb_shift: Option<(i16, i16)>,
    pub color_chrome: Option<String>,
    pub color_chrome_fx_blue: Option<String>,
    pub grain_roughness: Option<String>,
    pub grain_size: Option<String>,
    /// `"On"`/`"Off"` from LensModulationOptimizer (0x1045); `None` when the tag
    /// is absent or carries an unknown code (the raw value stays on
    /// [`FujiRecipe::lens_modulation_optimizer`]).
    pub lens_modulation_optimizer: Option<String>,
    /// `0`/`1` from PeripheralLighting (0x3804); `None` when absent or unknown.
    pub peripheral_lighting: Option<i32>,
}

fn tag_id_name(id: u16) -> Option<&'static str> {
    Some(match id {
        0x1401 => "FilmMode",
        0x1403 => "DevelopmentDynamicRange",
        0x1402 => "DynamicRangeSetting",
        0x1400 => "DynamicRange", // legacy: 1=Standard, 3=Wide (X-S10 fw 3.11 writes this)
        0x140b => "AutoDynamicRange",
        0x1041 => "HighlightTone",
        0x1040 => "ShadowTone",
        0x1003 => "Saturation",
        0x1001 => "Sharpness",
        0x100e => "NoiseReduction",
        0x1048 => "ColorChromeEffect",
        0x104e => "ColorChromeFXBlue",
        0x1047 => "GrainEffectRoughness",
        0x104c => "GrainEffectSize",
        0x100f => "Clarity",
        0x1002 => "WhiteBalance",
        0x100a => "WhiteBalanceFineTune",
        0x1005 => "ColorTemperature",
        // Toggles and lens modulation: distinct tags with distinct meanings.
        // 0x1044 DigitalZoom is a scaled uint32 (ExifTool ValueConv `/8`), not
        // an on/off toggle and never an alias for PeripheralLighting.
        0x1044 => "DigitalZoom",
        0x1045 => "LensModulationOptimizer",
        // 0x3804 PeripheralLighting is int16u in the Video group; still RAFs
        // normally do not carry it. Absence is not a parse failure.
        0x3804 => "PeripheralLighting",
        _ => return None,
    })
}

fn read_u16(buf: &[u8], off: usize) -> Option<u16> {
    buf.get(off..off + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32(buf: &[u8], off: usize) -> Option<u32> {
    buf.get(off..off + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_i16(buf: &[u8], off: usize) -> Option<i16> {
    read_u16(buf, off).map(|v| v as i16)
}

fn read_i32(buf: &[u8], off: usize) -> Option<i32> {
    read_u32(buf, off).map(|v| v as i32)
}

/// Parse a raw Fuji MakerNote block (the bytes of the MakerNote EXIF field,
/// starting at the `"FUJIFILM"` magic) into a [`FujiRecipe`].
pub fn parse_fuji_makernote(block: &[u8]) -> anyhow::Result<FujiRecipe> {
    if block.len() < 12 || &block[0..8] != MAGIC {
        anyhow::bail!("not a Fuji MakerNote block (missing FUJIFILM magic)");
    }
    let ifd_offset =
        read_u32(block, 8).ok_or_else(|| anyhow::anyhow!("truncated header"))? as usize;
    let ifd_start = ifd_offset; // offset is relative to the start of the MakerNote block
    let count = read_u16(block, ifd_start)
        .ok_or_else(|| anyhow::anyhow!("truncated IFD entry count"))? as usize;

    let mut recipe = FujiRecipe::default();

    for i in 0..count {
        let entry_off = ifd_start + 2 + i * 12;
        let Some(tag_id) = read_u16(block, entry_off) else {
            break;
        };
        let Some(format) = read_u16(block, entry_off + 2) else {
            break;
        };
        // TIFF format codes: 3 SHORT(u16), 4 LONG(u32), 8 SSHORT(i16),
        // 9 SLONG(i32). Values <= 4 bytes store inline; larger ones point
        // into an overflow area relative to the block start.
        let ncomp = read_u32(block, entry_off + 4).unwrap_or(0) as usize;
        let value_off = entry_off + 8;

        // WhiteBalanceFineTune is a packed pair of int32s (red, blue); split
        // it here so decode() sees both components.
        if tag_id == 0x100a && format == 9 && ncomp >= 2 {
            let base = if ncomp * 4 <= 4 {
                value_off
            } else {
                match read_u32(block, value_off) {
                    Some(off) => off as usize,
                    None => break,
                }
            };
            recipe.white_balance_fine_tune = read_i32(block, base).map(TagValue::I32);
            recipe.white_balance_fine_tune_b = read_i32(block, base + 4).map(TagValue::I32);
            continue;
        }

        let inline = |rd: &dyn Fn(usize) -> Option<TagValue>| {
            if ncomp * size_of_tag(format) <= 4 {
                rd(value_off)
            } else {
                read_u32(block, value_off).and_then(|off| rd(off as usize))
            }
        };

        let value = match format {
            3 => inline(&|o| read_u16(block, o).map(TagValue::U16)),
            4 => inline(&|o| read_u32(block, o).map(TagValue::U32)),
            8 => inline(&|o| read_i16(block, o).map(TagValue::I16)),
            9 => inline(&|o| read_i32(block, o).map(TagValue::I32)),
            _ => Some(TagValue::Unknown),
        }
        .unwrap_or(TagValue::Unknown);

        match tag_id_name(tag_id) {
            Some("FilmMode") => recipe.film_mode = Some(value),
            Some("DevelopmentDynamicRange") => recipe.development_dynamic_range = Some(value),
            Some("DynamicRangeSetting") => recipe.dynamic_range_setting = Some(value),
            Some("DynamicRange") => recipe.dynamic_range_legacy = Some(value),
            Some("HighlightTone") => recipe.highlight_tone = Some(value),
            Some("ShadowTone") => recipe.shadow_tone = Some(value),
            Some("Saturation") => recipe.saturation = Some(value),
            Some("Sharpness") => recipe.sharpness = Some(value),
            Some("NoiseReduction") => recipe.noise_reduction = Some(value),
            Some("ColorChromeEffect") => recipe.color_chrome_effect = Some(value),
            Some("ColorChromeFXBlue") => recipe.color_chrome_fx_blue = Some(value),
            Some("GrainEffectRoughness") => recipe.grain_effect_roughness = Some(value),
            Some("GrainEffectSize") => recipe.grain_effect_size = Some(value),
            Some("Clarity") => recipe.clarity = Some(value),
            Some("WhiteBalance") => recipe.white_balance = Some(value),
            Some("WhiteBalanceFineTune") => recipe.white_balance_fine_tune = Some(value),
            Some("ColorTemperature") => recipe.color_temperature = Some(value),
            Some("LensModulationOptimizer") => recipe.lens_modulation_optimizer = Some(value),
            Some("PeripheralLighting") => recipe.peripheral_lighting = Some(value),
            // DigitalZoom is recognized (so it is never aliased to the
            // PeripheralLighting toggle) but retained only in `raw_tags`.
            Some("DigitalZoom") => {
                recipe.raw_tags.insert(tag_id, value);
            }
            _ => {
                recipe.raw_tags.insert(tag_id, value);
            }
        }
    }

    Ok(recipe)
}

fn size_of_tag(format: u16) -> usize {
    match format {
        3 => 2,     // SHORT
        4 | 9 => 4, // LONG / SLONG
        8 => 2,     // SSHORT
        7 => 1,     // UNDEFINED bytes
        2 => 1,     // ASCII
        _ => 1,
    }
}

impl FujiRecipe {
    /// Decode into X-S10 menu-space values. Encodings per ExifTool
    /// `FujiFilm.pm`; unknown combos stay `None` rather than guessing.
    pub fn decode(&self) -> DecodedRecipe {
        let mut d = DecodedRecipe {
            film_simulation: self.decode_film_simulation(),
            highlight_tone: self.tone_steps(&self.highlight_tone),
            shadow_tone: self.tone_steps(&self.shadow_tone),
            ..Default::default()
        };

        if let Some(TagValue::U16(v)) = self.saturation {
            if let Some(c) = saturation_to_color(v) {
                d.color = Some(c);
            }
        }
        if let Some(TagValue::U16(v)) = self.sharpness {
            d.sharpness = match v {
                0x00 => Some(-4),
                0x01 => Some(-3),
                0x02 => Some(-2),
                0x03 => Some(0),
                0x04 => Some(2),
                0x05 => Some(3),
                0x06 => Some(4),
                0x82 => Some(-1),
                0x84 => Some(1),
                _ => None,
            };
        }
        if let Some(TagValue::U16(v)) = self.noise_reduction {
            d.noise_reduction = match v {
                0x000 => Some(0),
                0x100 => Some(2),
                0x180 => Some(1),
                0x1c0 => Some(3),
                0x1e0 => Some(4),
                0x200 => Some(-2),
                0x280 => Some(-1),
                0x2c0 => Some(-3),
                0x2e0 => Some(-4),
                _ => None,
            };
        }
        if let Some(TagValue::I32(v)) = self.clarity {
            d.clarity = Some((v as f32 / 1000.0).round() as i8);
        }

        d.dynamic_range = match self.dynamic_range_setting.as_ref() {
            Some(TagValue::U16(0x000)) => Some("Auto".into()),
            Some(TagValue::U16(0x100)) => Some("DR100".into()),
            Some(TagValue::U16(0x200)) => Some("DR200".into()),
            Some(TagValue::U16(0x201)) => Some("DR400".into()),
            Some(TagValue::U16(0x001)) => {
                // Manual: trust DevelopmentDynamicRange when present.
                //
                // DR100 was the case that used to fall through to the string "Manual",
                // which no preset can express — so every frame shot with the DR dial set
                // by hand to 100 was un-recoverable. On the owner's card that was 44 of
                // 52 paired frames in one folder, which is how it surfaced: the camera
                // agreement run could not render them at all.
                match self.development_dynamic_range.as_ref() {
                    Some(TagValue::U16(100)) => Some("DR100".into()),
                    Some(TagValue::U16(200)) => Some("DR200".into()),
                    Some(TagValue::U16(400)) => Some("DR400".into()),
                    _ => Some("Manual".into()),
                }
            }
            _ => match self.dynamic_range_legacy.as_ref() {
                // Fallback for bodies that only populate the legacy tag.
                Some(TagValue::U16(1)) => Some("DR100".into()),
                Some(TagValue::U16(3)) => Some("DR200".into()),
                _ => None,
            },
        };
        // The dial position is not the level. `DevelopmentDynamicRange` is the level the
        // body chose, and it is recorded for Auto as well as Manual — keep it instead of
        // rendering an Auto frame as if the raw had been exposed for DR100.
        d.effective_dynamic_range = match self.development_dynamic_range.as_ref() {
            Some(TagValue::U16(100)) => Some("DR100".into()),
            Some(TagValue::U16(200)) => Some("DR200".into()),
            Some(TagValue::U16(400)) => Some("DR400".into()),
            _ => None,
        };

        if let Some(TagValue::U16(mode)) = self.white_balance {
            d.white_balance = Some(
                match mode {
                    0x000..=0x002 => "Auto",
                    0x100 => "Daylight",
                    0x200 => "Cloudy",
                    0x300..=0x304 => "Fluorescent",
                    0x400 => "Incandescent",
                    0x500 => "Flash",
                    0x600 => "Underwater",
                    0xf00..=0xf04 => "Custom",
                    0xff0 => "Kelvin",
                    _ => "Unknown",
                }
                .into(),
            );
        }
        if let Some(TagValue::U16(k)) = self.color_temperature {
            d.kelvin = Some(k);
        }
        if let Some(TagValue::I32(red)) = self.white_balance_fine_tune.as_ref() {
            d.wb_shift = match self.white_balance_fine_tune_b.as_ref() {
                Some(TagValue::I32(blue)) => Some(((red / 20) as i16, (blue / 20) as i16)),
                _ => Some(((red / 20) as i16, 0)),
            };
        }

        let off_weak_strong = |v: Option<&TagValue>| match v {
            Some(TagValue::I32(0)) | Some(TagValue::U16(0)) => Some("Off".to_string()),
            Some(TagValue::I32(32)) | Some(TagValue::U16(32)) => Some("Weak".to_string()),
            Some(TagValue::I32(64)) | Some(TagValue::U16(64)) => Some("Strong".to_string()),
            _ => None,
        };
        d.color_chrome = off_weak_strong(self.color_chrome_effect.as_ref());
        d.color_chrome_fx_blue = off_weak_strong(self.color_chrome_fx_blue.as_ref());
        d.grain_roughness = off_weak_strong(self.grain_effect_roughness.as_ref());
        d.grain_size = match self.grain_effect_size.as_ref() {
            Some(TagValue::U16(0)) => Some("Off".into()),
            Some(TagValue::U16(16)) => Some("Small".into()),
            Some(TagValue::U16(32)) => Some("Large".into()),
            _ => None,
        };

        // Toggles decode only on the exact 0/1 codes; anything else stays
        // `None` here while the raw value remains on `FujiRecipe`.
        d.lens_modulation_optimizer = match self.lens_modulation_optimizer.as_ref() {
            Some(TagValue::U32(0)) | Some(TagValue::U16(0)) => Some("Off".to_string()),
            Some(TagValue::U32(1)) | Some(TagValue::U16(1)) => Some("On".to_string()),
            _ => None,
        };
        d.peripheral_lighting = match self.peripheral_lighting.as_ref() {
            Some(TagValue::U32(0)) | Some(TagValue::U16(0)) => Some(0),
            Some(TagValue::U32(1)) | Some(TagValue::U16(1)) => Some(1),
            _ => None,
        };

        d
    }

    /// Tone tags store step * -16 (signed); -64 = "+4 hardest".
    fn tone_steps(&self, v: &Option<TagValue>) -> Option<f32> {
        match v {
            Some(TagValue::I32(raw)) => Some(-(*raw) as f32 / 16.0),
            _ => None,
        }
    }

    /// Film sim identity. ACROS/Monochrome variants ride Saturation (they
    /// have no FilmMode value of their own - bodies report FilmMode 0x000
    /// "Standard" even when shooting ACROS), so the mono table wins when it
    /// matches; otherwise FilmMode names the sim.
    fn decode_film_simulation(&self) -> Option<String> {
        const FILM_MODES: &[(u16, &str)] = &[
            (0x000, "Provia"),
            (0x100, "F1/Studio Portrait"),
            (0x110, "F1a/Studio Portrait Enhanced Saturation"),
            (0x120, "Astia"),
            (0x130, "F1c/Studio Portrait Increased Sharpness"),
            (0x200, "Velvia"),
            (0x300, "F3/Studio Portrait Ex"),
            (0x400, "F4/Velvia"),
            (0x500, "PRO Neg. Std"),
            (0x501, "PRO Neg. Hi"),
            (0x600, "Classic Chrome"),
            (0x700, "Eterna"),
            (0x800, "Classic Negative"),
            (0x900, "Bleach Bypass"),
            (0xa00, "Nostalgic Neg."),
            (0xb00, "Reala Ace"),
        ];
        const SAT_MONO: &[(u16, &str)] = &[
            (0x300, "Monochrome"),
            (0x301, "Monochrome Red Filter"),
            (0x302, "Monochrome Yellow Filter"),
            (0x303, "Monochrome Green Filter"),
            (0x310, "Sepia"),
            (0x500, "ACROS"),
            (0x501, "ACROS Red Filter"),
            (0x502, "ACROS Yellow Filter"),
            (0x503, "ACROS Green Filter"),
        ];

        let sat_mono = match self.saturation.as_ref() {
            Some(TagValue::U16(v)) => SAT_MONO.iter().find(|(k, _)| k == v).map(|(_, n)| n),
            _ => None,
        };

        if let Some(name) = sat_mono {
            return Some(name.to_string());
        }
        match self.film_mode.as_ref() {
            Some(TagValue::U16(v)) => FILM_MODES
                .iter()
                .find(|(k, _)| k == v)
                .map(|(_, n)| (*n).to_string()),
            _ => None,
        }
    }
}

/// Map a Saturation tag value to the Color menu step, when the value is a
/// colour-step encoding rather than a B&W/sepia/film-sim marker.
fn saturation_to_color(v: u16) -> Option<i8> {
    Some(match v {
        0x000 => 0,
        0x080 => 1,
        0x100 => 2,
        0x0c0 => 3,
        0x0e0 => 4,
        0x180 => -1,
        0x400 => -2,
        0x4c0 => -3,
        0x4e0 => -4,
        _ => return None,
    })
}

/// Locate and extract the raw MakerNote byte block from a full EXIF blob by
/// scanning for the `"FUJIFILM"` magic. This is a pragmatic fallback for
/// files where the EXIF crate doesn't expose the MakerNote IFD directly.
pub fn find_makernote_block(exif_bytes: &[u8]) -> Option<&[u8]> {
    exif_bytes
        .windows(MAGIC.len())
        .position(|w| w == MAGIC)
        .map(|pos| &exif_bytes[pos..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_film_mode_inline_value() {
        let mut buf = Vec::new();
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&12u32.to_le_bytes());
        while buf.len() < 12 {
            buf.push(0);
        }
        buf.extend_from_slice(&1u16.to_le_bytes()); // entry count
        buf.extend_from_slice(&0x1401u16.to_le_bytes()); // FilmMode
        buf.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        buf.extend_from_slice(&1u32.to_le_bytes()); // components
        buf.extend_from_slice(&2u16.to_le_bytes()); // Velvia
        buf.extend_from_slice(&0u16.to_le_bytes());

        let recipe = parse_fuji_makernote(&buf).unwrap();
        assert_eq!(recipe.film_mode, Some(TagValue::U16(2)));
    }

    #[test]
    fn rejects_bad_magic() {
        let bad = vec![0u8; 20];
        assert!(parse_fuji_makernote(&bad).is_err());
    }

    /// Build a little-endian FUJIFILM MakerNote from raw entries
    /// `(tag, tiff_format, count, 4 inline value bytes)`.
    fn makernote(entries: &[(u16, u16, u32, [u8; 4])]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&12u32.to_le_bytes()); // IFD starts after the 12-byte header
        while b.len() < 12 {
            b.push(0);
        }
        b.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, format, count, value) in entries {
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&format.to_le_bytes());
            b.extend_from_slice(&count.to_le_bytes());
            b.extend_from_slice(value);
        }
        b.extend_from_slice(&0u32.to_le_bytes()); // next IFD offset
        b
    }

    #[test]
    fn lens_modulation_optimizer_is_a_uint32_toggle() {
        for (raw, expected) in [(0u32, "Off"), (1u32, "On")] {
            let mn = makernote(&[(0x1045, 4, 1, raw.to_le_bytes())]);
            let recipe = parse_fuji_makernote(&mn).unwrap();
            assert_eq!(recipe.lens_modulation_optimizer, Some(TagValue::U32(raw)));
            assert_eq!(
                recipe.decode().lens_modulation_optimizer.as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn peripheral_lighting_is_a_uint16_toggle() {
        for (raw, expected) in [(0u16, 0), (1u16, 1)] {
            let mut v = [0u8; 4];
            v[..2].copy_from_slice(&raw.to_le_bytes());
            let mn = makernote(&[(0x3804, 3, 1, v)]);
            let recipe = parse_fuji_makernote(&mn).unwrap();
            assert_eq!(recipe.peripheral_lighting, Some(TagValue::U16(raw)));
            assert_eq!(recipe.decode().peripheral_lighting, Some(expected));
        }
    }

    #[test]
    fn digital_zoom_never_populates_peripheral_lighting() {
        // 0x1044 is DigitalZoom (a scaled uint32), not the Video-group toggle.
        let mn = makernote(&[(0x1044, 4, 1, 8u32.to_le_bytes())]);
        let recipe = parse_fuji_makernote(&mn).unwrap();
        assert_eq!(recipe.peripheral_lighting, None);
        assert_eq!(recipe.decode().peripheral_lighting, None);
        // It is still retained, by tag id, rather than dropped.
        assert_eq!(recipe.raw_tags.get(&0x1044), Some(&TagValue::U32(8)));
    }

    #[test]
    fn absent_toggles_decode_to_none() {
        let mut wb = [0u8; 4];
        wb[..2].copy_from_slice(&0x0100u16.to_le_bytes());
        let mn = makernote(&[(0x1002, 3, 1, wb)]); // WhiteBalance only
        let recipe = parse_fuji_makernote(&mn).unwrap();
        let d = recipe.decode();
        assert_eq!(d.lens_modulation_optimizer, None);
        assert_eq!(d.peripheral_lighting, None);
    }

    #[test]
    fn unknown_toggle_codes_stay_none_with_the_raw_value_retained() {
        let mn = makernote(&[
            (0x1045, 4, 1, 2u32.to_le_bytes()),
            (0x3804, 3, 1, [7, 0, 0, 0]),
        ]);
        let recipe = parse_fuji_makernote(&mn).unwrap();
        assert_eq!(recipe.lens_modulation_optimizer, Some(TagValue::U32(2)));
        assert_eq!(recipe.peripheral_lighting, Some(TagValue::U16(7)));
        let d = recipe.decode();
        assert_eq!(d.lens_modulation_optimizer, None);
        assert_eq!(d.peripheral_lighting, None);
    }

    #[test]
    fn a_truncated_entry_count_does_not_panic() {
        // Claim two entries but supply only one; the walk must stop, not panic.
        let mut b = makernote(&[(0x1045, 4, 1, 1u32.to_le_bytes())]);
        b[12..14].copy_from_slice(&2u16.to_le_bytes());
        let recipe = parse_fuji_makernote(&b).unwrap();
        assert_eq!(recipe.lens_modulation_optimizer, Some(TagValue::U32(1)));
    }
}
