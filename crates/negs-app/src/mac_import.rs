//! The SwiftUI Mac app's presets and settings, brought over once.
//!
//! Until 0.21 the Mac shipped a SwiftUI app under the same bundle identifier
//! (`dev.negs.app`). It kept its presets in `~/Library/Application
//! Support/dev.negs.app/Presets`, in the format `presets` reads, and its
//! settings in the `dev.negs.app` user defaults, mostly under the keys
//! [`Preferences`] serialises to. The first launch of this app on a Mac
//! without a profile of its own copies the presets and turns the settings
//! into `settings.json`, without asking: an update looks like nothing
//! changed. The editing session isn't carried over; each photograph's edits
//! are in its sidecar. Nothing of the old app's is changed or removed.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::session::{Preferences, write_atomic};

/// The user-defaults keys read, under their names here when they differ.
pub const MAC_KEYS: &[(&str, &str)] = &[
    ("advanceAfterRating", "advanceAfterRating"),
    ("appTheme", "appTheme"),
    ("autoPlaceNewImages", "autoPlaceNewImages"),
    ("batchCustomName", "batchCustomName"),
    ("batchExisting", "batchExisting"),
    ("batchNaming", "batchNaming"),
    ("bitDepth.png", "pngBitDepth"),
    ("bitDepth.tiff", "tiffBitDepth"),
    ("colorSpace", "colorSpace"),
    ("copyEditGroups", "copyEditGroups"),
    ("expandedAdjustments", "expandedAdjustments"),
    ("exportEdge", "exportEdge"),
    ("exportEdgePixels", "exportEdgePixels"),
    ("exportEngine", "exportEngine"),
    ("favoriteFilms", "favoriteFilms"),
    ("favoritePapers", "favoritePapers"),
    ("filmstripVisible", "filmstripVisible"),
    ("filterShiftLink", "filterShiftLink"),
    ("fotufilmFilms", "fotufilmFilms"),
    ("freshEditsForNewPhotos", "freshEditsForNewPhotos"),
    ("gridThumbnailSize", "gridSize"),
    ("imageSizeLongestSide", "imageSizeLongSide"),
    ("inspectorPane", "inspectorPane"),
    ("inspectorTab", "inspectorTab"),
    ("jpegQuality", "jpegQuality"),
    ("keep_paper", "keep_paper"),
    ("labAllControls", "labAllControls"),
    ("lastSaveFolder", "lastSaveFolder"),
    ("libraryFilter", "libraryFilter"),
    ("lightroom.classic", "lightroomClassic"),
    ("lightroom.cloud", "lightroomCloud"),
    ("limitPreview", "limitPreview"),
    ("lowMemoryExport", "lowMemoryExport"),
    ("moreAdjustments", "moreAdjustments"),
    ("newPhotoFilm", "newPhotoFilm"),
    ("newPhotoPaper", "newPhotoPaper"),
    ("originalMode", "originalMode"),
    ("originalReference", "originalReference"),
    ("outputFormat", "outputFormat"),
    ("previews", "previews"),
    ("recentFiles", "recentFiles"),
    ("scopeHeight", "scopeHeight"),
    ("scopeMode", "scopeMode"),
    ("separateCameraJPEGs", "separateCameraJPEGs"),
    ("settingsTab", "settingsTab"),
    ("showNegsBuiltFilms", "showNegsBuiltFilms"),
    ("sidecars", "sidecars"),
    // Sparkle's own, which Settings › Automatically check for updates set.
    ("SUEnableAutomaticChecks", "checkForUpdates"),
    ("toneGraphChannel", "toneGraphChannel"),
    ("viewerBackgroundColor", "viewerBackgroundColor"),
    ("viewerBackgroundCustom", "viewerBackgroundCustom"),
    ("viewerSheet", "viewerSheet"),
];

/// A path as user defaults keep a file URL: a path, `~/…` or `file://…`.
fn defaults_path(value: &Value, home: &Path) -> Option<Value> {
    let text = value.as_str()?;
    let path = if let Some(rest) = text.strip_prefix("file://") {
        PathBuf::from(percent_decode(rest.strip_prefix("localhost").unwrap_or(rest)))
    } else if let Some(rest) = text.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(text)
    };
    path.is_absolute().then(|| Value::String(path.to_string_lossy().into_owned()))
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1).copied().and_then(hex), bytes.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The old app's settings as preferences here. `defaults` holds the user
/// defaults under [`MAC_KEYS`]' first names (data already parsed as JSON).
/// A value that doesn't fit is left at its default, one key at a time.
pub fn preferences_from_mac(defaults: &Map<String, Value>, home: &Path) -> Preferences {
    let mut object = match serde_json::to_value(Preferences::default()) {
        Ok(Value::Object(object)) => object,
        _ => return Preferences::default(),
    };
    for (mac, ours) in MAC_KEYS {
        let Some(value) = defaults.get(*mac) else { continue };
        let value = match *ours {
            "lastSaveFolder" | "lightroomClassic" | "lightroomCloud" => defaults_path(value, home),
            "recentFiles" => value.as_array().map(|files| Value::Array(files.iter().filter_map(|f| defaults_path(f, home)).collect())),
            // "adjustments" or "presets" there.
            "inspectorPane" => value.as_str().map(|pane| Value::String(if pane.eq_ignore_ascii_case("presets") { "Presets" } else { "Adjustments" }.into())),
            _ => Some(value.clone()),
        };
        let Some(value) = value else { continue };
        // A whole number user defaults kept as a double fits an integer field.
        let integral = value.as_f64().filter(|n| n.fract() == 0.0 && n.abs() < 1e15).map(|n| Value::from(n as i64));
        for candidate in std::iter::once(value).chain(integral) {
            let mut trial = object.clone();
            trial.insert((*ours).to_string(), candidate.clone());
            if serde_json::from_value::<Preferences>(Value::Object(trial)).is_ok() {
                object.insert((*ours).to_string(), candidate);
                break;
            }
        }
    }
    let mut prefs: Preferences = serde_json::from_value(Value::Object(object)).unwrap_or_default();
    let (low, high) = crate::sheet_rules::GRID_SIZES;
    prefs.grid_size = prefs.grid_size.clamp(low, high);
    prefs
}

/// Copies the old app's presets (the preset files and `.order.json`) into
/// `to`, which mustn't exist yet. Through a staging folder, so a launch
/// that stops halfway leaves no partial folder behind.
pub(crate) fn copy_presets(from: &Path, to: &Path) -> std::io::Result<usize> {
    let staging = to.with_file_name("Presets.importing");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let mut copied = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let json = Path::new(&name).extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json"));
        if json {
            std::fs::copy(entry.path(), staging.join(&name))?;
            copied += 1;
        }
    }
    std::fs::rename(&staging, to)?;
    Ok(copied)
}

/// What [`import_into`] brought over.
#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    pub presets: usize,
    pub settings: bool,
}

/// Brings the old app's presets (from `legacy_support`, its Application
/// Support folder) and settings into `settings_dir`. Only for a profile that
/// doesn't exist yet: once this app has run, it never imports again.
/// `read_defaults` is only called when there is something to import into.
pub fn import_into(settings_dir: &Path, legacy_support: &Path, home: &Path, read_defaults: impl FnOnce() -> Option<Map<String, Value>>) -> Imported {
    let mut imported = Imported::default();
    if settings_dir.exists() {
        return imported;
    }
    let defaults = read_defaults().filter(|d| MAC_KEYS.iter().any(|(key, _)| d.contains_key(*key)));
    let presets = legacy_support.join("Presets");
    if defaults.is_none() && !presets.is_dir() {
        return imported;
    }
    if std::fs::create_dir_all(settings_dir).is_err() {
        return imported;
    }
    if presets.is_dir() {
        match copy_presets(&presets, &settings_dir.join("Presets")) {
            Ok(count) => imported.presets = count,
            Err(error) => eprintln!("Could not bring over the presets of the earlier Negs: {error}"),
        }
    }
    if let Some(defaults) = defaults {
        let prefs = preferences_from_mac(&defaults, home);
        if let Ok(data) = serde_json::to_vec_pretty(&prefs) {
            imported.settings = write_atomic(&settings_dir.join("settings.json"), &data).is_ok();
        }
    }
    imported
}

/// On a Mac, at launch, before anything reads the profile: the earlier
/// SwiftUI app's presets and settings, if this is the first launch since.
/// Not with `NEGS_PROFILE_DIR` (benches and test runs start from a clean
/// profile) unless `NEGS_IMPORT_MAC_APP_DATA` asks for it.
#[cfg(target_os = "macos")]
pub fn import_once(read_defaults: impl FnOnce() -> Option<Map<String, Value>>) -> Imported {
    if crate::platform::profile_override().is_some() && std::env::var_os("NEGS_IMPORT_MAC_APP_DATA").is_none() {
        return Imported::default();
    }
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Imported::default() };
    let legacy = home.join("Library/Application Support/dev.negs.app");
    import_into(&crate::session::settings_dir(), &legacy, &home, read_defaults)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[cfg(unix)]
    #[test]
    fn the_mac_settings_become_preferences() {
        let home = Path::new("/Users/me");
        let defaults = map(json!({
            "outputFormat": "jpeg", "jpegQuality": 88, "bitDepth.png": 16, "bitDepth.tiff": 8,
            "colorSpace": "Display P3", "exportEdgePixels": 3000.0, "gridThumbnailSize": 252.0,
            "imageSizeLongestSide": 4000, "inspectorPane": "presets", "filmstripVisible": false,
            "keep_paper": true, "lastSaveFolder": "~/Pictures/out", "lightroom.cloud": "file:///Applications/Adobe%20Lightroom.app",
            "recentFiles": ["/Users/me/a.NEF", "file:///Users/me/b%20c.jpg", "relative.jpg"],
            "favoriteFilms": ["kodak_portra_400"], "SUEnableAutomaticChecks": false,
            "separateCameraJPEGs": true, "sidecars": false, "libraryFilter": {"rating": 3},
            "viewerSheet": "grey22", "appTheme": "plain", "freshEditsForNewPhotos": false,
            "catalogCache": "not ours", "NSWindow Frame editor": "355 93 981 856",
        }));
        let prefs = preferences_from_mac(&defaults, home);
        assert_eq!(prefs.output_format, "jpeg");
        assert_eq!((prefs.jpeg_quality, prefs.png_bit_depth, prefs.tiff_bit_depth), (88, 16, 8));
        assert_eq!(prefs.color_space, "Display P3");
        assert_eq!(prefs.export_edge_pixels, 3000);
        assert_eq!(prefs.grid_size, 252.0);
        assert_eq!(prefs.image_size_long_side, Some(4000));
        assert_eq!(prefs.inspector_pane, "Presets");
        assert!(!prefs.filmstrip_visible && prefs.keep_paper && !prefs.check_for_updates && !prefs.fresh_edits);
        assert_eq!(prefs.last_save_folder, Some(PathBuf::from("/Users/me/Pictures/out")));
        assert_eq!(prefs.lightroom_cloud, Some(PathBuf::from("/Applications/Adobe Lightroom.app")));
        assert_eq!(prefs.recent_files, vec![PathBuf::from("/Users/me/a.NEF"), PathBuf::from("/Users/me/b c.jpg")]);
        assert_eq!(prefs.favorite_films, vec!["kodak_portra_400".to_string()]);
        assert!(prefs.library.separate_camera_jpegs);
        assert_eq!(prefs.library.sidecars, Some(false));
        assert_eq!(prefs.library.library_filter, Some(json!({"rating": 3})));
        assert_eq!((prefs.viewer_sheet.as_str(), prefs.app_theme.as_str()), ("grey22", "plain"));
    }

    #[test]
    fn a_value_that_does_not_fit_keeps_the_default() {
        let defaults = map(json!({"jpegQuality": "high", "outputFormat": "tiff", "gridThumbnailSize": 9000, "recentFiles": "nope"}));
        let prefs = preferences_from_mac(&defaults, Path::new("/Users/me"));
        assert_eq!(prefs.jpeg_quality, Preferences::default().jpeg_quality);
        assert_eq!(prefs.output_format, "tiff");
        assert_eq!(prefs.grid_size, crate::sheet_rules::GRID_SIZES.1);
        assert!(prefs.recent_files.is_empty());
        // Nothing set: exactly a new user's.
        let fresh = preferences_from_mac(&Map::new(), Path::new("/Users/me"));
        assert_eq!(serde_json::to_value(fresh).unwrap(), serde_json::to_value(Preferences::default()).unwrap());
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("negs-mac-import-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn presets_and_settings_come_over_once() {
        let root = scratch("once");
        let legacy = root.join("dev.negs.app");
        std::fs::create_dir_all(legacy.join("Presets/sub")).unwrap();
        std::fs::write(legacy.join("Presets/01 Warm.json"), b"{\"name\":\"Warm\"}").unwrap();
        std::fs::write(legacy.join("Presets/.order.json"), b"{\"order\":[\"01 Warm.json\"]}").unwrap();
        std::fs::write(legacy.join("Presets/notes.txt"), b"not a preset").unwrap();
        std::fs::write(legacy.join("session.json"), b"{}").unwrap();
        let settings = root.join("Negs");
        let imported = import_into(&settings, &legacy, &root, || Some(map(json!({"outputFormat": "tiff"}))));
        assert_eq!(imported, Imported { presets: 2, settings: true });
        assert_eq!(std::fs::read(settings.join("Presets/01 Warm.json")).unwrap(), b"{\"name\":\"Warm\"}");
        assert!(settings.join("Presets/.order.json").is_file());
        assert!(!settings.join("Presets/notes.txt").exists() && !settings.join("Presets/sub").exists());
        assert!(!settings.join("session.json").exists(), "the session isn't carried over");
        assert!(!root.join("Presets.importing").exists() && !settings.join("Presets.importing").exists());
        let prefs: Preferences = serde_json::from_slice(&std::fs::read(settings.join("settings.json")).unwrap()).unwrap();
        assert_eq!(prefs.output_format, "tiff");
        // The old app's files are left as they were.
        assert!(legacy.join("Presets/01 Warm.json").is_file() && legacy.join("session.json").is_file());
        // A profile that exists is never imported into again, nor are the defaults read.
        let again = import_into(&settings, &legacy, &root, || panic!("read the defaults again"));
        assert_eq!(again, Imported::default());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn nothing_to_import_leaves_no_profile() {
        let root = scratch("nothing");
        let settings = root.join("Negs");
        assert_eq!(import_into(&settings, &root.join("dev.negs.app"), &root, || None), Imported::default());
        assert_eq!(import_into(&settings, &root.join("dev.negs.app"), &root, || Some(map(json!({"NSWindow Frame editor": "1 2 3 4"})))), Imported::default());
        assert!(!settings.exists());
        // Only defaults: settings, no presets folder.
        assert_eq!(import_into(&settings, &root.join("dev.negs.app"), &root, || Some(map(json!({"previews": false})))), Imported { presets: 0, settings: true });
        assert!(!settings.join("Presets").exists());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
