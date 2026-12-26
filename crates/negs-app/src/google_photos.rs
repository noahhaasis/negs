//! Official Google Photos Picker API v1 model and helpers (PR #2).
//!
//! Google removed the legacy `photoslibrary.readonly` scope on March 31, 2025,
//! so third-party apps must use the interactive Photos Picker API
//! (`photospicker.googleapis.com/v1`, scope
//! `https://www.googleapis.com/auth/photospicker.mediaitems.readonly`).
//!
//! This module contains the transport-agnostic protocol types, strict JSON
//! parsers, URL builders, and safe local filename sanitization shared by the
//! desktop app without adding any HTTP dependency or embedding OAuth secrets.

use serde_json::Value;

pub const BASE_URL: &str = "https://photospicker.googleapis.com/v1";
pub const SCOPE: &str = "https://www.googleapis.com/auth/photospicker.mediaitems.readonly";
pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_PAGES: usize = 50;
pub const MAX_ITEMS: usize = 5_000;
const MAX_FILENAME_CHARS: usize = 180;
const RESERVED_WINDOWS_STEMS: &[&str] = &[
    "CON", "PRN", "AUX", "NUL",
    "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9",
    "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerSession {
    pub id: String,
    pub picker_uri: String,
    pub media_items_set: bool,
    pub poll_interval_ms: u64,
}

impl PickerSession {
    /// Browser URL that closes automatically once the user confirms selection.
    #[must_use]
    pub fn autoclose_uri(&self) -> String {
        if self.picker_uri.ends_with("/autoclose") {
            self.picker_uri.clone()
        } else {
            format!("{}/autoclose", self.picker_uri.trim_end_matches('/'))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedMediaItem {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub base_url: String,
}

impl PickedMediaItem {
    /// Original un-recompressed download URL (`=d` per Picker API contract).
    #[must_use]
    pub fn original_download_url(&self) -> String {
        format!("{}=d", self.base_url)
    }

    /// Safe single-segment filename for staging into a local folder.
    #[must_use]
    pub fn safe_filename(&self) -> String {
        let cleaned: String = self
            .filename
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => '_',
                c if c.is_control() => '_',
                c => c,
            })
            .collect();
        let trimmed = cleaned
            .trim()
            .trim_start_matches('.')
            .trim_end_matches(|c: char| c == '.' || c.is_whitespace());
        let base = if trimmed.is_empty() || trimmed == ".." {
            format!("gphotos_{}.jpg", self.id)
        } else {
            trimmed.to_owned()
        };
        let (stem, ext) = match base.rfind('.') {
            Some(idx) if idx > 0 && idx < base.len() - 1 => (&base[..idx], &base[idx..]),
            _ => (base.as_str(), ""),
        };
        let safe_stem = if RESERVED_WINDOWS_STEMS
            .iter()
            .any(|r| r.eq_ignore_ascii_case(stem))
        {
            format!("_{stem}")
        } else {
            stem.to_owned()
        };
        let ext_chars = ext.chars().count();
        let max_stem = MAX_FILENAME_CHARS.saturating_sub(ext_chars).max(16);
        let bounded_stem: String = safe_stem.chars().take(max_stem).collect();
        format!("{bounded_stem}{ext}")
    }
}

/// Parse a protobuf duration string (e.g. `"5s"` or `"2.5s"`) into milliseconds.
#[must_use]
pub fn parse_duration_ms(text: Option<&str>) -> Option<u64> {
    let raw = text?.trim().strip_suffix('s')?;
    let seconds: f64 = raw.parse().ok()?;
    if seconds.is_finite() && seconds > 0.0 {
        Some((seconds * 1000.0).round() as u64)
    } else {
        None
    }
}

/// Parse a `POST /v1/sessions` or `GET /v1/sessions/{id}` JSON response.
#[must_use]
pub fn parse_session(value: &Value) -> Option<PickerSession> {
    let id = value.get("id")?.as_str()?.trim();
    let picker_uri = value.get("pickerUri")?.as_str()?.trim();
    if id.is_empty() || picker_uri.is_empty() {
        return None;
    }
    let media_items_set = value.get("mediaItemsSet").and_then(Value::as_bool).unwrap_or(false);
    let poll_raw = value
        .get("pollingConfig")
        .and_then(|c| c.get("pollInterval"))
        .and_then(Value::as_str);
    let poll_interval_ms = parse_duration_ms(poll_raw).unwrap_or(3_000).clamp(1_000, 15_000);
    Some(PickerSession {
        id: id.to_owned(),
        picker_uri: picker_uri.to_owned(),
        media_items_set,
        poll_interval_ms,
    })
}

/// Parse a `GET /v1/mediaItems` page, skipping video items and returning `(items, next_page_token)`.
#[must_use]
pub fn parse_media_items(value: &Value) -> (Vec<PickedMediaItem>, Option<String>) {
    let items = value
        .get("mediaItems")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|el| {
                    let id = el.get("id")?.as_str()?.trim();
                    let mf = el.get("mediaFile")?;
                    let base_url = mf.get("baseUrl")?.as_str()?.trim();
                    if id.is_empty() || base_url.is_empty() {
                        return None;
                    }
                    let mime_type = mf.get("mimeType").and_then(Value::as_str).unwrap_or("image/jpeg");
                    if mime_type.len() >= 6 && mime_type[..6].eq_ignore_ascii_case("video/") {
                        return None;
                    }
                    let filename = mf
                        .get("filename")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("gphotos_{id}.jpg"));
                    Some(PickedMediaItem {
                        id: id.to_owned(),
                        filename,
                        mime_type: mime_type.to_owned(),
                        base_url: base_url.to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let next = value
        .get("nextPageToken")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    (items, next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_session_and_clamps_poll_interval() {
        let v = json!({
            "id": "sess-123",
            "pickerUri": "https://photospicker.google.com/picker/abc",
            "mediaItemsSet": false,
            "pollingConfig": { "pollInterval": "0.2s" }
        });
        let s = parse_session(&v).expect("session");
        assert_eq!(s.id, "sess-123");
        assert!(!s.media_items_set);
        assert_eq!(s.poll_interval_ms, 1_000);
        assert_eq!(s.autoclose_uri(), "https://photospicker.google.com/picker/abc/autoclose");
    }

    #[test]
    fn filters_videos_and_sanitizes_filenames() {
        let v = json!({
            "mediaItems": [
                {
                    "id": "1",
                    "mediaFile": {
                        "baseUrl": "https://lh3.googleusercontent.com/a",
                        "mimeType": "image/x-nikon-nef",
                        "filename": "../DSC_0001:copy.NEF"
                    }
                },
                {
                    "id": "2",
                    "mediaFile": {
                        "baseUrl": "https://lh3.googleusercontent.com/b",
                        "mimeType": "video/mp4",
                        "filename": "clip.mp4"
                    }
                }
            ],
            "nextPageToken": "page2"
        });
        let (items, next) = parse_media_items(&v);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].original_download_url(), "https://lh3.googleusercontent.com/a=d");
        assert_eq!(items[0].safe_filename(), "_DSC_0001_copy.NEF");
        assert_eq!(next.as_deref(), Some("page2"));
    }

    #[test]
    fn rejects_invalid_sessions_and_durations() {
        assert!(parse_session(&json!({})).is_none());
        assert!(parse_session(&json!({"id": "", "pickerUri": "https://example.com"})).is_none());
        assert!(parse_session(&json!({"id": "abc", "pickerUri": "   "})).is_none());
        assert_eq!(parse_duration_ms(Some("2.5s")), Some(2_500));
        assert_eq!(parse_duration_ms(Some("-1s")), None);
        assert_eq!(parse_duration_ms(Some("0s")), None);
        assert_eq!(parse_duration_ms(Some("NaNs")), None);
        assert_eq!(parse_duration_ms(Some("infs")), None);
        assert_eq!(parse_duration_ms(Some("bad")), None);
        assert_eq!(parse_duration_ms(Some("")), None);
        assert_eq!(parse_duration_ms(None), None);
    }

    #[test]
    fn sanitizes_reserved_names_control_chars_rtl_and_long_names() {
        let make = |name: &str| PickedMediaItem {
            id: "x1".into(),
            filename: name.into(),
            mime_type: "image/jpeg".into(),
            base_url: "https://lh3.googleusercontent.com/z".into(),
        };
        assert_eq!(make("CON.JPG").safe_filename(), "_CON.JPG");
        assert_eq!(make("nul.dng").safe_filename(), "_nul.dng");
        assert_eq!(make("a\0b\u{202E}gpj.png").safe_filename(), "a_b_gpj.png");
        assert_eq!(make("...").safe_filename(), "gphotos_x1.jpg");
        assert_eq!(make("   ").safe_filename(), "gphotos_x1.jpg");
        assert_eq!(make("photo.jpg. . ").safe_filename(), "photo.jpg");
        let long_name = format!("{}.RAF", "a".repeat(500));
        let sanitized = make(&long_name).safe_filename();
        assert!(sanitized.chars().count() <= MAX_FILENAME_CHARS);
        assert!(sanitized.ends_with(".RAF"));
        let (empty_items, next) = parse_media_items(&json!({}));
        assert!(empty_items.is_empty());
        assert!(next.is_none());
    }
}
