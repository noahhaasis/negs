//! The GTK Linux app's presets and settings, brought over once.
//!
//! Until 0.21 Linux shipped a GTK4 app under the same application ID. It kept
//! its presets in `$XDG_DATA_HOME/negs/presets`, in the format `presets`
//! reads, and its settings in `~/.config/negs/session.json` under
//! `preferences`, beside the editing session. This app keeps its own session
//! in that same file, in another format. So the first launch, before anything
//! reads the profile, copies the presets into `Presets`, turns the old
//! preferences (and recent files) into `settings.json` and renames the old
//! file to `session-gtk.json`, without asking: an update looks like nothing
//! changed. The old app's edits lived only in that session, for the photo it
//! had open; that photo comes first in Open Recent. The presets folder is
//! left as it was.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::session::{Preferences, write_atomic};

/// The GTK app's session: an object with `preferences` and `schema`.
fn is_gtk_session(session: &Value) -> bool {
    session.get("preferences").is_some_and(Value::is_object) && session.get("schema").is_some()
}

fn pick<'a>(list: &[&'a str], index: Option<u64>) -> Option<&'a str> {
    index.and_then(|i| list.get(i as usize).copied())
}

/// The old app's settings as preferences here. A value that doesn't fit is
/// left at its default, one key at a time.
pub fn preferences_from_gtk(session: &Value) -> Preferences {
    let mut object = match serde_json::to_value(Preferences::default()) {
        Ok(Value::Object(object)) => object,
        _ => return Preferences::default(),
    };
    let old = session.get("preferences").and_then(Value::as_object).cloned().unwrap_or_default();
    let get = |key: &str| old.get(key).cloned();
    let index = |key: &str| old.get(key).and_then(Value::as_u64);
    let mut mapped: Vec<(&str, Option<Value>)> = vec![
        ("colorSpace", get("color_space")),
        ("favoriteFilms", get("favorite_films")),
        ("favoritePapers", get("favorite_papers")),
        ("freshEditsForNewPhotos", get("fresh_edits")),
        ("autoPlaceNewImages", get("match_new_photos")),
        ("jpegQuality", get("jpeg_quality")),
        ("pngBitDepth", get("png_bit_depth")),
        ("tiffBitDepth", get("tiff_bit_depth")),
        ("keep_paper", get("keep_paper")),
        ("labAllControls", get("lab_all_controls")),
        ("lowMemoryExport", get("low_memory_export")),
        ("previews", get("previews")),
        ("scopeHeight", get("scope_height")),
        ("scopeMode", get("scope_mode")),
        ("filmstripVisible", get("strip")),
        ("inspectorTabChosen", get("tab_chosen")),
        ("inspectorWidth", get("sidebar_width")),
        ("viewerBackgroundColor", get("viewer_background_color")),
        ("viewerBackgroundCustom", get("viewer_background_custom")),
        ("exportEdgePixels", get("export_pixels")),
        // The export card's lists, by position there.
        ("outputFormat", pick(&["png", "jpeg", "tiff"], index("output_format")).map(Value::from)),
        ("exportEngine", pick(&["fast", "reference"], index("export_engine")).map(Value::from)),
        ("exportEdge", pick(&["full", "long", "short"], index("export_edge")).map(Value::from)),
        // "prep", "lab"… there; "Prep", "Lab"… here.
        (
            "inspectorTab",
            old.get("tab").and_then(Value::as_str).map(|t| {
                let mut chars = t.chars();
                Value::from(chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default())
            }),
        ),
        ("inspectorPane", old.get("pane").and_then(Value::as_str).map(|p| Value::from(if p.eq_ignore_ascii_case("presets") { "Presets" } else { "Adjustments" }))),
        (
            "toneGraphChannel",
            old.get("tone_graph_channel").and_then(Value::as_str).map(str::to_lowercase).filter(|c| ["rgb", "r", "g", "b"].contains(&c.as_str())).map(Value::from),
        ),
        (
            "expandedAdjustments",
            old.get("expanded").and_then(Value::as_array).map(|titles| Value::from(titles.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(","))),
        ),
        ("lastSaveFolder", old.get("last_save_folder").and_then(Value::as_str).filter(|p| Path::new(p).is_absolute()).map(Value::from)),
    ];
    // The photo it had open, then its recent files.
    let mut recent: Vec<Value> = vec![];
    for path in session.get("photo").into_iter().chain(session.get("recent").and_then(Value::as_array).into_iter().flatten()) {
        if let Some(text) = path.as_str().filter(|p| Path::new(p).is_absolute())
            && !recent.iter().any(|r| r.as_str() == Some(text))
        {
            recent.push(Value::from(text));
        }
    }
    if !recent.is_empty() {
        mapped.push(("recentFiles", Some(Value::Array(recent))));
    }
    for (key, value) in mapped {
        let Some(value) = value else { continue };
        let mut trial = object.clone();
        trial.insert(key.to_string(), value.clone());
        if serde_json::from_value::<Preferences>(Value::Object(trial)).is_ok() {
            object.insert(key.to_string(), value);
        }
    }
    let mut prefs: Preferences = serde_json::from_value(Value::Object(object)).unwrap_or_default();
    let (low, high) = crate::sheet_rules::GRID_SIZES;
    prefs.grid_size = prefs.grid_size.clamp(low, high);
    prefs
}

/// What [`import_into`] brought over.
#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    pub presets: usize,
    pub settings: bool,
}

/// Brings the old app's presets (from `legacy_presets`) and settings (its
/// `session.json` in `settings_dir`, shared with this app) into
/// `settings_dir`. Each only once: not when this app's `settings.json` or
/// `Presets` already exists.
pub fn import_into(settings_dir: &Path, legacy_presets: &Path) -> Imported {
    let mut imported = Imported::default();
    let session_file = settings_dir.join("session.json");
    let session = std::fs::read(&session_file).ok().and_then(|data| serde_json::from_slice::<Value>(&data).ok()).filter(is_gtk_session);
    if let Some(session) = &session {
        if !settings_dir.join("settings.json").exists()
            && let Ok(data) = serde_json::to_vec_pretty(&preferences_from_gtk(session))
        {
            imported.settings = write_atomic(&settings_dir.join("settings.json"), &data).is_ok();
        }
        // This app's session goes there; the old one stays beside it.
        let _ = std::fs::rename(&session_file, settings_dir.join("session-gtk.json"));
    }
    let presets = settings_dir.join("Presets");
    let has_presets = std::fs::read_dir(legacy_presets).is_ok_and(|mut entries| entries.next().is_some());
    if has_presets && !presets.exists() && std::fs::create_dir_all(settings_dir).is_ok() {
        match crate::mac_import::copy_presets(legacy_presets, &presets) {
            Ok(count) => imported.presets = count,
            Err(error) => eprintln!("Could not bring over the presets of the earlier Negs: {error}"),
        }
    }
    imported
}

/// On Linux, at launch, before anything reads the profile. Not with
/// `NEGS_PROFILE_DIR` (benches and test runs start from a clean profile)
/// unless `NEGS_IMPORT_GTK_APP_DATA` asks for it.
pub fn import_once() -> Imported {
    if crate::platform::profile_override().is_some() && std::env::var_os("NEGS_IMPORT_GTK_APP_DATA").is_none() {
        return Imported::default();
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let data = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    import_into(&crate::session::settings_dir(), &data.join("negs/presets"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn gtk_session() -> Value {
        json!({
            "schema": 3, "photo": "/home/me/Trip/a.NEF", "recent": ["/home/me/b.jpg", "/home/me/Trip/a.NEF", "rel.jpg"],
            "state": {"film": "kodak_portra_400"}, "view": {}, "ui_only": false,
            "preferences": {
                "appearance": 0, "color_space": "Display P3", "expanded": ["Enlarger", "Print Curves"],
                "export_edge": 1, "export_engine": 1, "export_pixels": 1920, "output_format": 2,
                "favorite_films": ["kodak_gold_200"], "favorite_papers": ["kodak_endura"], "fresh_edits": false,
                "jpeg_quality": 88, "keep_paper": true, "lab_all_controls": true, "last_save_folder": "/home/me/Downloads",
                "low_memory_export": true, "match_new_photos": false, "pane": "presets", "png_bit_depth": 16,
                "previews": false, "scope_height": 112.0, "scope_mode": "Waveform", "sidebar_width": 360.0,
                "strip": false, "tab": "lab", "tab_chosen": true, "tiff_bit_depth": 8, "tone_graph_channel": "RGB",
                "viewer_background_color": "#303030", "viewer_background_custom": true, "width": 1710, "maximized": true
            }
        })
    }

    // Linux paths aren't absolute on Windows, so they would be left out.
    #[cfg(not(windows))]
    #[test]
    fn the_gtk_settings_become_preferences() {
        let prefs = preferences_from_gtk(&gtk_session());
        assert_eq!(prefs.color_space, "Display P3");
        assert_eq!(prefs.expanded_adjustments, "Enlarger,Print Curves");
        assert_eq!((prefs.export_edge.as_str(), prefs.export_engine.as_str(), prefs.output_format.as_str()), ("long", "reference", "tiff"));
        assert_eq!(prefs.export_edge_pixels, 1920);
        assert_eq!(prefs.favorite_films, vec!["kodak_gold_200".to_string()]);
        assert_eq!(prefs.favorite_papers, vec!["kodak_endura".to_string()]);
        assert!(!prefs.fresh_edits && !prefs.match_new_photos && !prefs.previews && !prefs.filmstrip_visible);
        assert!(prefs.keep_paper && prefs.lab_all_controls && prefs.low_memory_export && prefs.inspector_tab_chosen);
        assert_eq!((prefs.jpeg_quality, prefs.png_bit_depth, prefs.tiff_bit_depth), (88, 16, 8));
        assert_eq!(prefs.last_save_folder, Some(PathBuf::from("/home/me/Downloads")));
        assert_eq!((prefs.inspector_pane.as_str(), prefs.inspector_tab.as_str()), ("Presets", "Lab"));
        assert_eq!((prefs.scope_mode.as_str(), prefs.scope_height, prefs.inspector_width), ("Waveform", 112.0, 360.0));
        assert_eq!(prefs.tone_graph_channel, "rgb");
        assert!(prefs.viewer_background_custom);
        assert_eq!(prefs.viewer_background, "#303030");
        assert_eq!(prefs.recent_files, vec![PathBuf::from("/home/me/Trip/a.NEF"), PathBuf::from("/home/me/b.jpg")]);
    }

    #[test]
    fn a_value_that_doesnt_fit_keeps_its_default() {
        let prefs = preferences_from_gtk(&json!({"schema": 1, "preferences": {"jpeg_quality": "high", "output_format": 9, "strip": false}}));
        let defaults = Preferences::default();
        assert_eq!((prefs.jpeg_quality, prefs.output_format), (defaults.jpeg_quality, defaults.output_format));
        assert!(!prefs.filmstrip_visible);
    }

    #[test]
    fn the_first_launch_brings_presets_and_settings_over_once() {
        let root = std::env::temp_dir().join(format!("negs-gtk-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (settings, legacy) = (root.join("config/negs"), root.join("data/negs/presets"));
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(settings.join("session.json"), serde_json::to_vec(&gtk_session()).unwrap()).unwrap();
        std::fs::write(legacy.join("Warm.json"), b"{\"film\": 1}").unwrap();
        std::fs::write(legacy.join(".order.json"), b"{\"order\": [\"Warm.json\"]}").unwrap();
        std::fs::write(legacy.join("notes.txt"), b"not a preset").unwrap();

        assert_eq!(import_into(&settings, &legacy), Imported { presets: 2, settings: true });
        assert!(settings.join("Presets/Warm.json").is_file() && settings.join("Presets/.order.json").is_file());
        assert!(!settings.join("Presets/notes.txt").exists() && legacy.join("Warm.json").is_file());
        assert!(!settings.join("session.json").exists() && settings.join("session-gtk.json").is_file());
        let written: Preferences = serde_json::from_slice(&std::fs::read(settings.join("settings.json")).unwrap()).unwrap();
        assert_eq!(written.output_format, "tiff");

        // This app's own session, and a second launch: nothing changes.
        std::fs::write(settings.join("session.json"), b"{\"photo\": null}").unwrap();
        assert_eq!(import_into(&settings, &legacy), Imported::default());
        assert_eq!(std::fs::read(settings.join("session.json")).unwrap(), b"{\"photo\": null}");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
