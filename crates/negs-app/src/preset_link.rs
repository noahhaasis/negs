//! Preset links, as the web and Android apps make them (`web/presets.js`):
//! `https://getnegs.com/try/#preset=` then base64url of a version byte (1) and
//! the raw DEFLATE of the UTF-8 JSON `{"name": …, "preset": the file's text}`.
//! The file stays text, so Python's Infinity passes through untouched. This
//! only packs and unpacks: the importer validates the preset.

use std::io::{Read, Write};

use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use flate2::Compression;
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use serde_json::Value;

use crate::presets;

pub const BASE: &str = "https://getnegs.com/try/";
const KEY: &str = "preset";
pub const VERSION: u8 = 1;
/// Longest link offered and read, from the `#` on.
pub const MAX_CHARS: usize = 16_384;
/// Largest decompressed envelope accepted: a preset file and its name.
pub const MAX_ENVELOPE_BYTES: u64 = presets::MAX_FILE_SIZE + 4096;

/// Without padding; trailing bits are ignored, as `atob` and Android do.
const BASE64: GeneralPurpose =
    GeneralPurpose::new(&URL_SAFE, GeneralPurposeConfig::new().with_encode_padding(false).with_decode_padding_mode(DecodePaddingMode::RequireNone).with_decode_allow_trailing_bits(true));

const DAMAGED: &str = "This preset link is damaged or incomplete.";

/// The link for the preset file's `text` named `name`; an error if it would be
/// too long to share.
pub fn encode(name: &str, text: &str) -> Result<String> {
    let json = serde_json::to_vec(&serde_json::json!({"name": name, "preset": text}))?;
    let mut deflate = DeflateEncoder::new(vec![VERSION], Compression::default());
    deflate.write_all(&json)?;
    let value = BASE64.encode(deflate.finish()?);
    if value.len() + KEY.len() + 2 > MAX_CHARS {
        bail!("This preset is too large for a link. Download the preset to share it.");
    }
    Ok(format!("{BASE}#{KEY}={value}"))
}

/// The preset link's value in `text` (a link, or a message with one), or None
/// if it has none.
pub fn find(text: &str) -> Option<&str> {
    let start = text.match_indices(KEY).find_map(|(at, _)| {
        let marked = matches!(text[..at].chars().next_back(), Some('#' | '&'));
        (marked && text[at + KEY.len()..].starts_with('=')).then_some(at + KEY.len() + 1)
    })?;
    let value = &text[start..];
    let end = value.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).unwrap_or(value.len());
    Some(&value[..end])
}

/// A link value's preset name and file text; an error saying why it can't be
/// read.
pub fn decode(value: &str) -> Result<(String, String)> {
    if value.is_empty() {
        bail!("This preset link is empty.");
    }
    if value.len() + KEY.len() + 2 > MAX_CHARS {
        bail!("This preset link is too long.");
    }
    let damaged = || anyhow!(DAMAGED);
    let bytes = BASE64.decode(value).map_err(|_| damaged())?;
    let Some((&version, packed)) = bytes.split_first() else { bail!(DAMAGED) };
    if version != VERSION {
        bail!("This preset link is from a newer Negs. Update the app, then open it again.");
    }
    let mut json = Vec::new();
    DeflateDecoder::new(packed).take(MAX_ENVELOPE_BYTES + 1).read_to_end(&mut json).map_err(|_| damaged())?;
    if json.len() as u64 > MAX_ENVELOPE_BYTES {
        bail!("The preset in this link is too large.");
    }
    let envelope: Value = presets::text(&json).ok().and_then(|json| serde_json::from_str(&json).ok()).ok_or_else(damaged)?;
    let (Some(name), Some(preset)) = (envelope["name"].as_str(), envelope["preset"].as_str()) else { bail!(DAMAGED) };
    Ok((presets::name::from_file_name(name), preset.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `encodeLink("Warm ∞ test", WEB_TEXT)` of web/presets.js, run with node.
    const WEB_VALUE: &str = "AatWykvMTVWyUgpPLMpVeNQxT6EktbhESUepoCi1OLUEKFEdk6egEKOUlpmTG19ckp-cHaNkBeRn56ckZscX5BeVFCXGmxgYxCjpQBSmJ-bmJoLURHvmpWXmZZZU6ijoIpiGeqaxUJV5-SWpEMMO71F40bzteWd7jFJMXm1MnlItAA";
    const WEB_NAME: &str = "Warm ∞ test";
    const WEB_TEXT: &str = "{\n  \"film_stock\": \"kodak_portra_400\",\n  \"gamma\": [Infinity, -Infinity, 1.5],\n  \"note\": \"ü 胶片\"\n}\n";

    fn value(link: &str) -> &str {
        find(link).unwrap()
    }

    fn pack(version: u8, envelope: &[u8]) -> String {
        let mut deflate = DeflateEncoder::new(vec![version], Compression::default());
        deflate.write_all(envelope).unwrap();
        BASE64.encode(deflate.finish().unwrap())
    }

    fn error(value: &str) -> String {
        decode(value).unwrap_err().to_string()
    }

    #[test]
    fn a_link_keeps_the_name_and_the_text_with_python_s_infinity() {
        let link = encode(WEB_NAME, WEB_TEXT).unwrap();
        assert!(link.starts_with("https://getnegs.com/try/#preset="), "{link}");
        assert_eq!(decode(value(&link)).unwrap(), (WEB_NAME.to_owned(), WEB_TEXT.to_owned()));
    }

    #[test]
    fn a_link_the_web_app_made_opens() {
        assert_eq!(decode(WEB_VALUE).unwrap(), (WEB_NAME.to_owned(), WEB_TEXT.to_owned()));
    }

    #[test]
    fn a_link_is_found_in_a_message() {
        assert_eq!(find("Try this: https://getnegs.com/try/#preset=AbC-_9. Nice"), Some("AbC-_9"));
        assert_eq!(find("https://getnegs.com/try/#debug=1&preset=xyz\n"), Some("xyz"));
        assert_eq!(find("#preset="), Some(""));
        assert_eq!(find("preset=abc https://getnegs.com/try/"), None);
        assert_eq!(find("#presets=abc ?preset=abc"), None);
        assert_eq!(find("胶片 #mypreset=a #preset=b"), Some("b"));
    }

    #[test]
    fn a_bad_link_says_why() {
        let link = encode("a", "{}").unwrap();
        let good = value(&link);
        assert_eq!(error(""), "This preset link is empty.");
        assert_eq!(error(&"A".repeat(MAX_CHARS)), "This preset link is too long.");
        // Cut short, not base64, a length no encoding has, and only a version.
        for damaged in [&good[..good.len() / 2], "A!B", "AAAAA", "AQ"] {
            assert_eq!(error(damaged), DAMAGED, "{damaged}");
        }
        assert_eq!(error(&pack(2, b"{}")), "This preset link is from a newer Negs. Update the app, then open it again.");
        for envelope in [&b"not json"[..], b"[]", b"{\"name\": \"a\"}", b"{\"name\": 1, \"preset\": \"{}\"}", b"\xff\xfe"] {
            assert_eq!(error(&pack(VERSION, envelope)), DAMAGED);
        }
    }

    #[test]
    fn a_small_link_that_inflates_without_end_stops_at_the_limit() {
        let bomb = pack(VERSION, &vec![b' '; 12 * 1024 * 1024]);
        assert!(bomb.len() + KEY.len() + 2 <= MAX_CHARS, "{}", bomb.len());
        assert_eq!(error(&bomb), "The preset in this link is too large.");
    }

    #[test]
    fn a_preset_too_large_for_a_link_is_refused() {
        // Text that doesn't compress: a xorshift's hex.
        let mut x = 0x2545_f491_4f6c_dd1du64;
        let noise: String = (0..3000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                format!("{x:016x}")
            })
            .collect();
        assert_eq!(encode("a", &noise).unwrap_err().to_string(), "This preset is too large for a link. Download the preset to share it.");
    }
}
