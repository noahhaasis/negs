//! The editing session saved at quit and the app's preferences. Small JSON
//! files in `%APPDATA%\Negs`; the catalog cache lives in `%LOCALAPPDATA%\Negs`.
//! `NEGS_PROFILE_DIR` moves all three, for tests and benchmarks.
//! Mirrors `Session.swift` and the macOS app's UserDefaults keys.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::crop::MAX_ANGLE;
use crate::state::EditState;

pub fn settings_dir() -> PathBuf {
    crate::platform::settings_dir()
}

pub fn cache_dir() -> PathBuf {
    crate::platform::cache_dir()
}

/// Settings › App data: removes the settings folder (preferences, presets,
/// the editing session) and the cache folder (thumbnails, kept develops,
/// the catalog). Photographs, their sidecars and exports are elsewhere and
/// stay. Call once nothing writes there any more. Returns what couldn't be
/// removed, so the caller can offer to try again.
pub fn remove_app_data() -> Vec<String> {
    let mut failures = remove_profile(&settings_dir(), &cache_dir());
    failures.extend(remove_bundle_data());
    failures
}

/// What macOS and Sparkle keep under the bundle identifier (Sparkle's
/// downloads, its HTTP storage, saved window state), and what the SwiftUI
/// app kept there before the GPUI app replaced it. Not with
/// `NEGS_PROFILE_DIR`, whose profile is all a test or scratch run owns.
#[cfg(target_os = "macos")]
fn remove_bundle_data() -> Vec<String> {
    if crate::platform::profile_override().is_some() {
        return vec![];
    }
    let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) else { return vec![] };
    let library = home.join("Library");
    let id = "dev.negs.app";
    let mut failures = vec![];
    for path in [
        library.join("Application Support").join(id),
        library.join("Caches").join(id),
        library.join("HTTPStorages").join(id),
        library.join("HTTPStorages").join(format!("{id}.binarycookies")),
        library.join("Saved Application State").join(format!("{id}.savedState")),
    ] {
        let removed = if path.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
        match removed {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => failures.push(format!("{}: {e}", path.display())),
        }
    }
    failures
}

#[cfg(not(target_os = "macos"))]
fn remove_bundle_data() -> Vec<String> {
    vec![]
}

fn remove_profile(settings: &Path, cache: &Path) -> Vec<String> {
    let mut failures = vec![];
    let mut folders = vec![settings.to_path_buf()];
    // With `NEGS_PROFILE_DIR` the cache is inside the settings folder.
    if !cache.starts_with(settings) {
        folders.push(cache.to_path_buf());
    }
    for folder in folders {
        match std::fs::remove_dir_all(&folder) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => failures.push(format!("{}: {e}", folder.display())),
        }
    }
    failures
}

/// Writes `data` to a sibling temporary file and renames it over `path`, so a
/// crash never leaves half a file.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let staging = path.with_extension("tmp");
    std::fs::write(&staging, data)?;
    crate::platform::replace_file(&staging, path)
}

/// Small, versioned editing state. Pixels, caches and undo history are not saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditorSession {
    pub schema: u32,
    /// The photograph's path. There is no bookmark on Windows.
    pub source: PathBuf,
    pub state: EditState,
    #[serde(default = "yes")]
    pub inspector_visible: bool,
    #[serde(default = "yes")]
    pub fit_image: bool,
    /// The photograph's sidecar keeps its edits, and `state` is only what
    /// was on screen. Sessions from before the library lack it: their state
    /// is the photograph's edits, which go to a sidecar without any.
    #[serde(default)]
    pub library: bool,
}

fn yes() -> bool {
    true
}

impl EditorSession {
    /// 2: the DIR gammas and halation baseline are null unless set, and a set
    /// value beats the film's preset. Schema 1 stored values for them that the
    /// engine ignored and nothing could set, so `migrate` drops them.
    pub const SCHEMA: u32 = 2;

    pub fn migrate(&mut self) {
        if self.schema != 1 {
            return;
        }
        for path in crate::state::DIR_HALATION_STOCK_PATHS {
            crate::json::set(&mut self.state.params, path, serde_json::Value::Null);
        }
        self.schema = Self::SCHEMA;
    }

    pub fn validate(&self) -> Result<()> {
        let crop = &self.state.crop;
        let values = [crop.rect.x, crop.rect.y, crop.rect.width, crop.rect.height, crop.custom.width, crop.custom.height, crop.angle];
        let rotation = self.state.value("io.rotate_cw").as_f64().unwrap_or(-1.0);
        let ok = self.schema == Self::SCHEMA
            && self.source.is_absolute()
            && values.iter().all(|v| v.is_finite())
            && crop.rect.x >= 0.0
            && crop.rect.y >= 0.0
            && crop.rect.width > 0.0
            && crop.rect.height > 0.0
            && crop.rect.max_x() <= 1.000001
            && crop.rect.max_y() <= 1.000001
            && crop.angle.abs() <= MAX_ANGLE
            && crop.custom.width > 0.0
            && crop.custom.height > 0.0
            && self.state.params.is_object()
            && (0.0..=3.0).contains(&rotation)
            && rotation.round() == rotation;
        ensure!(ok, "The previous editing session could not be restored.");
        Ok(())
    }
}

pub struct SessionStore {
    pub file: PathBuf,
}

impl Default for SessionStore {
    fn default() -> Self {
        Self { file: settings_dir().join("session.json") }
    }
}

impl SessionStore {
    pub fn load(&self) -> Result<Option<EditorSession>> {
        let Ok(metadata) = std::fs::metadata(&self.file) else { return Ok(None) };
        if metadata.len() > 1_048_576 {
            bail!("The previous editing session is too large to restore.");
        }
        let data = std::fs::read(&self.file)?;
        let mut session: EditorSession =
            serde_json::from_slice(&data).context("The previous editing session could not be restored.")?;
        session.migrate();
        session.validate()?;
        if !session.source.is_file() {
            bail!("The previous photograph is unavailable. Open a photograph to continue.");
        }
        Ok(Some(session))
    }

    pub fn save(&self, session: &EditorSession) -> Result<()> {
        session.validate()?;
        write_atomic(&self.file, &serde_json::to_vec(session)?)
    }
}

/// What to put back after launch. None of this requires a developed image.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LibraryResume {
    pub grid: bool,
    pub folder: Option<PathBuf>,
    pub folders: std::collections::BTreeSet<PathBuf>,
    pub current: Option<PathBuf>,
    pub variant: Option<String>,
    pub last_import: bool,
}

/// Preferences, like the macOS app's UserDefaults: one JSON object in
/// `settings.json`, read once at launch and written when a value changes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub recent_files: Vec<PathBuf>,
    pub filmstrip_visible: bool,
    /// The grid's row height (its Size).
    pub grid_size: f64,
    /// The folder panel beside the grid: whether it shows, its width, and
    /// the folders pinned at its top.
    pub folders_shown: bool,
    pub folders_width: f64,
    pub pinned_folders: Vec<PathBuf>,
    /// Comma-separated titles of the expanded groups.
    pub expanded_adjustments: String,
    pub inspector_tab: String,
    /// A tab was clicked. Before Prep every settings file saved "Lab" as the
    /// default, so without this a "Lab" opens on Prep, as on the Mac.
    pub inspector_tab_chosen: bool,
    /// What the adjustments column shows: "Adjustments", "Presets" or
    /// "Retouch" (which no launch starts on: `Model::new`).
    pub inspector_pane: String,
    /// Heal's brush: its radius as a fraction of the photograph's long side.
    pub heal_radius: f64,
    /// Dodge & Burn's brush: its radius, as Heal's, and its softness.
    pub burn_radius: f64,
    pub burn_softness: f64,
    pub export_engine: String,
    pub output_format: String,
    pub export_edge: String,
    pub export_edge_pixels: u32,
    /// The colour space chosen for saves, as colour names it.
    pub color_space: String,
    pub png_bit_depth: u32,
    pub tiff_bit_depth: u32,
    pub jpeg_quality: u32,
    pub last_save_folder: Option<PathBuf>,
    /// `WINDOWPLACEMENT` of the editor: show command and normal rectangle in
    /// workspace coordinates.
    pub window: Option<[i32; 5]>,
    /// The normal rectangle's size in pixels and the DPI it was saved at:
    /// at the same DPI the window reopens at exactly that size (the DIPs in
    /// `window` round a pixel off at 125 % and 150 %).
    pub window_pixels: Option<[i32; 3]>,
    /// The adjustments column's width, in DIPs.
    pub inspector_width: f64,
    pub check_for_updates: bool,
    /// The last Image Size Longest side chosen, offered when switching to it
    /// again. Never switches the mode by itself.
    pub image_size_long_side: Option<u32>,
    /// Settings › Film, paper and preset previews (the Mac's `previews`).
    /// Old settings files lack it: on.
    pub previews: bool,
    /// The New Preset sheet's groups ticked when a preset was last saved;
    /// `None` before the first.
    pub preset_groups: Option<Vec<String>>,
    /// The paper lock on "printed on", once Settings › Keep paper when changing film (the Mac's `keep_paper`).
    /// Old settings files lack it: off, the paper follows the film.
    #[serde(rename = "keep_paper")]
    pub keep_paper: bool,
    /// The tone graph's channel: "rgb", "r", "g" or "b".
    pub tone_graph_channel: String,
    /// Start fresh (true, the default) or keep the previous photograph's
    /// edits (false, as earlier versions did), for a photograph opened
    /// without a library. No longer in Settings: in a library the Mac's New
    /// photographs film and paper decide. Kept so old settings files parse.
    #[serde(rename = "freshEditsForNewPhotos")]
    pub fresh_edits: bool,
    /// Settings › Match new photographs to camera brightness: whether a new
    /// photograph starts with Prep › Match camera brightness on.
    #[serde(rename = "autoPlaceNewImages")]
    pub match_new_photos: bool,
    /// Settings › Limit preview to 12 MP. A preference, not an edit, so Undo
    /// and Reset Adjustments leave it. None until set: a session from before
    /// it was a preference then lends its own value.
    pub limit_preview: Option<bool>,
    /// Settings › Use less memory for export: grain channels one at a time.
    /// Only exports read it; previews always develop the channels together.
    pub low_memory_export: bool,
    /// Where Lightroom and Lightroom Classic were last found (ticket 48), so
    /// the menus are right before detection runs after launch.
    pub lightroom_cloud: Option<PathBuf>,
    pub lightroom_classic: Option<PathBuf>,
    /// View › Show All Controls (once the Lab's Advanced controls). Off, the
    /// Lab shows each module's basics and anything changed from its default.
    pub lab_all_controls: bool,
    /// The modules (by title) and sections ("section:Print") whose "N more"
    /// was clicked, comma-separated (`InspectorReveal`).
    pub more_adjustments: String,
    /// The scope above the tabs: "Histogram" or "Waveform".
    pub scope_mode: String,
    /// The scope's height in DIPs, dragged with the handle below it.
    pub scope_height: f64,
    /// Starred stock ids, in the order starred. Ids the catalog no longer has
    /// are kept, in case it brings them back.
    pub favorite_films: Vec<String>,
    pub favorite_papers: Vec<String>,
    /// Settings › Custom viewer background (the Mac's key). Off, the canvas
    /// follows the light or dark theme.
    #[serde(rename = "viewerBackgroundCustom")]
    pub viewer_background_custom: bool,
    /// The custom colour behind the photograph, "#rrggbb" in sRGB.
    #[serde(rename = "viewerBackgroundColor")]
    pub viewer_background: String,
    /// Settings › Look › Viewer › Sheet, as the Mac stores it ("theme",
    /// "grey22", …). Old settings files lack it: the sheet nearest the
    /// custom background when that was on, else the theme's own.
    pub viewer_sheet: String,
    /// View › Guides: the lines over the photograph ("thirds", …), "" none.
    pub guides: String,
    /// Settings › Look › Viewer › Display profile (`display_profile::Choice`):
    /// "" Automatic, "srgb", or a chosen profile's absolute path.
    pub display_profile: String,
    /// View › Theme, as the macOS app stores it ("darkroom", "plain", …).
    /// Old settings files lack it: Darkroom. Empty for a new user until
    /// launch picks Plain or Plain dark, as Windows is (`ui::theme`).
    #[serde(default = "darkroom")]
    pub app_theme: String,
    pub import_options: crate::transfer::Options,
    pub library_resume: Option<LibraryResume>,
    /// Settings › Use the Library. Off, Negs opens one folder at a time.
    pub use_library: bool,
    /// The library's: its filter, Copy Edits…'s groups, Advance After
    /// Rating, New photographs' film and paper, under the Mac's keys.
    #[serde(flatten)]
    pub library: crate::model::LibraryPreferences,
    /// Settings › Fotufilm films, as the Mac stores it: "all",
    /// "datasheets" or "off".
    pub fotufilm_films: String,
    /// Settings › Show Negs-built films (the Mac's `showNegsBuiltFilms`), off
    /// by default.
    pub show_negs_built_films: bool,
    /// Enlarger › Shifts move, as the Mac stores it: "separate",
    /// "together" or "opposite".
    pub filter_shift_link: String,
    /// Original ⌄, as the Mac stores them: "hold", "split" or
    /// "sideBySide"; "raw" or "cameraJPEG".
    pub original_mode: String,
    pub original_reference: String,
    /// Colour sampler readout format ("rgb", "rgbPercent", "lab", "lch", "hsl"),
    /// averaging patch side in pixels (5, 11, 25), and the skin-tone hue
    /// indicator and Ansel Adams zone toggles.
    pub sample_format: String,
    pub sample_patch: u32,
    pub sample_skin_indicator: bool,
    pub sample_zones: bool,
    /// The crop panel's saved ratios, in its order.
    pub crop_ratios: Vec<crate::crop::SavedRatio>,
    /// The lenses picked by hand, by the name files give the one they were
    /// made with, and the ones picked last.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub lenses: std::collections::BTreeMap<String, crate::model::lens::Picked>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_lenses: Vec<String>,
    /// The Settings tab last shown (the Mac's `settingsTab`).
    pub settings_tab: String,
    /// The batch dialog's File Name, its Custom text and If a File Exists,
    /// under the Mac's keys (`batch::Naming`, `batch::Existing`).
    pub batch_naming: String,
    pub batch_custom_name: String,
    pub batch_existing: String,
    /// File › Export Contact Sheet's choices (ticket 37).
    pub contact_sheet: negs_sheet::Options,
    /// The first-run welcome card (theme, sheet, films) was closed. Old
    /// settings files lack it, so people updating see the card once too.
    pub welcome_seen: bool,
}

/// `Preferences::welcome_wanted` without the environment.
pub fn welcome_wanted(seen: bool, profile_dir: bool, forced: bool) -> bool {
    forced || !(seen || profile_dir)
}

fn darkroom() -> String {
    "darkroom".into()
}

/// Starred for new users, as on the web and the Mac; once they change the
/// list, theirs is kept, even when empty.
pub const DEFAULT_FAVORITE_FILMS: [&str; 4] = ["kodak_gold_200", "kodak_portra_400", "kodak_ektar_100", "fujifilm_c200"];

/// The scope's heights in DIPs; it starts at the smallest, leaving the room
/// to the controls.
pub const SCOPE_HEIGHTS: (f64, f64) = (88.0, 420.0);

impl Default for Preferences {
    fn default() -> Self {
        Self {
            recent_files: vec![],
            filmstrip_visible: true,
            grid_size: crate::sheet_rules::GRID_DEFAULT,
            folders_shown: false,
            folders_width: crate::sheet_rules::PANEL_DEFAULT,
            pinned_folders: vec![],
            expanded_adjustments: "Enlarger".into(),
            inspector_tab: "Prep".into(),
            inspector_tab_chosen: false,
            inspector_pane: "Adjustments".into(),
            heal_radius: crate::repair::DEFAULT_RADIUS,
            burn_radius: crate::dodge_burn::DEFAULT_RADIUS,
            burn_softness: crate::dodge_burn::DEFAULT_SOFTNESS,
            export_engine: "fast".into(),
            output_format: "png".into(),
            export_edge: "full".into(),
            export_edge_pixels: 2048,
            color_space: "sRGB".into(),
            png_bit_depth: 8,
            tiff_bit_depth: 16,
            jpeg_quality: 95,
            last_save_folder: None,
            window: None,
            window_pixels: None,
            // The Mac's column starts at its narrowest (`EditorWindowController`).
            inspector_width: 340.0,
            check_for_updates: true,
            image_size_long_side: None,
            previews: true,
            preset_groups: None,
            keep_paper: false,
            tone_graph_channel: "rgb".into(),
            fresh_edits: true,
            match_new_photos: true,
            limit_preview: None,
            low_memory_export: false,
            lightroom_cloud: None,
            lightroom_classic: None,
            lab_all_controls: false,
            more_adjustments: String::new(),
            scope_mode: "Histogram".into(),
            scope_height: SCOPE_HEIGHTS.0,
            favorite_films: DEFAULT_FAVORITE_FILMS.iter().map(|s| s.to_string()).collect(),
            favorite_papers: vec![],
            viewer_background_custom: false,
            // A neutral dark grey, near the dark theme's.
            viewer_background: "#242424".into(),
            viewer_sheet: String::new(),
            guides: String::new(),
            display_profile: String::new(),
            app_theme: String::new(),
            import_options: Default::default(),
            library_resume: None,
            use_library: true,
            library: Default::default(),
            fotufilm_films: "all".into(),
            show_negs_built_films: false,
            filter_shift_link: "separate".into(),
            original_mode: "hold".into(),
            original_reference: "raw".into(),
            sample_format: crate::sampler::SampleFormat::default().key().into(),
            sample_patch: crate::sampler::PatchSize::default().key(),
            sample_skin_indicator: true,
            sample_zones: false,
            crop_ratios: vec![],
            lenses: Default::default(),
            recent_lenses: vec![],
            batch_naming: "nameFilm".into(),
            batch_custom_name: "{name}_{film}".into(),
            batch_existing: "number".into(),
            contact_sheet: negs_sheet::Options::default(),
            settings_tab: "Photographs".into(),
            welcome_seen: false,
        }
    }
}

impl Preferences {
    /// The colour behind the photograph when Custom viewer background is on
    /// and its colour reads.
    pub fn custom_viewer_background(&self) -> Option<[u8; 3]> {
        self.viewer_background_custom.then(|| crate::border::BorderColor::from_hex(&self.viewer_background)).flatten().map(|c| c.0)
    }

    fn path() -> PathBuf {
        settings_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read(Self::path()).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(data) = serde_json::to_vec_pretty(self) {
            let _ = write_atomic(&Self::path(), &data);
        }
    }

    #[cfg(test)]
    pub fn expanded(&self, title: &str) -> bool {
        self.expanded_adjustments.split(',').any(|t| t == title)
    }

    pub fn set_expanded(&mut self, title: &str, open: bool) {
        let mut titles: Vec<&str> = self.expanded_adjustments.split(',').filter(|t| !t.is_empty() && *t != title).collect();
        if open {
            titles.push(title);
        }
        self.expanded_adjustments = titles.join(",");
    }

    /// Shows or folds back `key`'s extra controls; kept sorted, as on the Mac.
    pub fn set_revealed(&mut self, key: &str, shown: bool) {
        let mut keys: Vec<&str> = self.more_adjustments.split(',').filter(|t| !t.is_empty() && *t != key).collect();
        if shown {
            keys.push(key);
        }
        keys.sort_unstable();
        self.more_adjustments = keys.join(",");
    }

    /// The tab the inspector shows. Post became Output; settings files from
    /// before Prep that never chose a tab open on Prep.
    pub fn tab(&self) -> &str {
        match self.inspector_tab.as_str() {
            "Post" | "Output" => "Output",
            "Lab" if self.inspector_tab_chosen => "Lab",
            // The GPUI app's; the Win32 app shows it on the Lab (`Tab::shows_on`).
            "Scan" if self.inspector_tab_chosen => "Scan",
            _ => "Prep",
        }
    }

    pub fn choose_tab(&mut self, tab: &str) {
        self.inspector_tab = tab.into();
        self.inspector_tab_chosen = true;
    }

    /// The welcome card opens at launch: once, until closed. Never with
    /// `NEGS_PROFILE_DIR` (tests, benchmarks and screenshot instances start
    /// from fresh settings every time), unless `NEGS_WELCOME=1` forces it.
    pub fn welcome_wanted(&self) -> bool {
        let forced = std::env::var("NEGS_WELCOME").is_ok_and(|v| v == "1");
        welcome_wanted(self.welcome_seen, std::env::var_os("NEGS_PROFILE_DIR").is_some(), forced)
    }

    pub fn limits_preview(&self) -> bool {
        self.limit_preview.unwrap_or(false)
    }

    pub fn favorites(&self, paper: bool) -> &[String] {
        if paper { &self.favorite_papers } else { &self.favorite_films }
    }

    pub fn is_favorite(&self, id: &str, paper: bool) -> bool {
        self.favorites(paper).iter().any(|f| f == id)
    }

    /// Stars `id` (last among the favourites) or unstars it.
    pub fn toggle_favorite(&mut self, id: &str, paper: bool) {
        let ids = if paper { &mut self.favorite_papers } else { &mut self.favorite_films };
        match ids.iter().position(|f| f == id) {
            Some(index) => {
                ids.remove(index);
            }
            None => ids.push(id.to_string()),
        }
    }

    /// Adds a photograph to the top of Recent (at most 10, no duplicates).
    pub fn note_recent(&mut self, path: &Path) {
        self.recent_files.retain(|p| !same_path(p, path));
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(10);
    }

    /// The folder of the last save or export, if it still exists.
    pub fn save_folder(&self) -> Option<&Path> {
        self.last_save_folder.as_deref().filter(|p| p.is_dir())
    }
}

/// Paths compare case-insensitively and by component (so `/` and `\` match on
/// Windows).
pub fn same_path(a: &Path, b: &Path) -> bool {
    let mut ac = a.components();
    let mut bc = b.components();
    loop {
        match (ac.next(), bc.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) => {
                if x == y {
                    continue;
                }
                let (xs, ys) = (x.as_os_str().to_string_lossy(), y.as_os_str().to_string_lossy());
                let norm = |c: char| if cfg!(windows) && c == '/' { '\\' } else { c };
                if !xs.chars().flat_map(char::to_lowercase).map(norm).eq(ys.chars().flat_map(char::to_lowercase).map(norm)) {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// Whether two spellings name one file or folder. Windows and most Mac volumes
/// ignore case; on Linux `A.jpg` and `a.jpg` are two files.
pub fn same_file(a: &Path, b: &Path) -> bool {
    a == b || same_path(a, b) && matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The helper's last catalog, keyed by the helper binary and data folder, so a
/// launch can show the stocks before the helper answers. The helper's own
/// answer always replaces it.
pub struct CatalogCache;

impl CatalogCache {
    fn path() -> PathBuf {
        cache_dir().join("catalog.json")
    }

    fn key(helper: &Path, data: &Path) -> Option<String> {
        let modified = std::fs::metadata(helper).ok()?.modified().ok()?;
        let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
        Some(format!("{}|{since}|{}", helper.display(), data.display()))
    }

    pub fn load(helper: &Path, data: &Path) -> Option<Value> {
        let key = Self::key(helper, data)?;
        let entry: Value = serde_json::from_slice(&std::fs::read(Self::path()).ok()?).ok()?;
        (entry["key"] == Value::from(key) && entry["catalog"]["protocol"].as_f64() == Some(1.0)).then(|| entry["catalog"].clone())
    }

    pub fn save(catalog: &Value, helper: &Path, data: &Path) {
        if let Some(key) = Self::key(helper, data) {
            let entry = serde_json::json!({"key": key, "catalog": catalog});
            let _ = write_atomic(&Self::path(), entry.to_string().as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crop::Rect;
    use serde_json::json;

    #[test]
    fn removing_app_data_takes_both_folders_and_nothing_beside_them() {
        let root = std::env::temp_dir().join(format!("negs-remove-app-data-{}", std::process::id()));
        let (settings, cache, photos) = (root.join("Support/Negs"), root.join("Caches/Negs"), root.join("Photos"));
        for dir in [settings.join("Presets"), cache.join("Thumbnails"), photos.clone()] {
            std::fs::create_dir_all(&dir).unwrap();
        }
        std::fs::write(settings.join("settings.json"), b"{}").unwrap();
        std::fs::write(cache.join("Thumbnails/a.jpg"), b"jpeg").unwrap();
        std::fs::write(photos.join("DSC_1.NEF"), b"raw").unwrap();
        assert!(remove_profile(&settings, &cache).is_empty());
        assert!(!settings.exists() && !cache.exists());
        assert!(photos.join("DSC_1.NEF").exists(), "photographs stay");
        // Again, with nothing left: not a failure.
        assert!(remove_profile(&settings, &cache).is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    fn session() -> EditorSession {
        #[cfg(windows)]
        let source = PathBuf::from(r"C:\photos\DSC_1.NEF");
        #[cfg(not(windows))]
        let source = PathBuf::from("/photos/DSC_1.NEF");
        EditorSession {
            schema: EditorSession::SCHEMA,
            source,
            state: EditState { params: json!({"io": {"rotate_cw": 1}}), ..Default::default() },
            inspector_visible: true,
            fit_image: true,
            library: false,
        }
    }

    #[test]
    fn validation_rejects_bad_crops_and_rotations() {
        assert!(session().validate().is_ok());
        let mut s = session();
        s.state.crop.rect = Rect::new(0.5, 0.0, 0.6, 1.0);
        assert!(s.validate().is_err());
        let mut s = session();
        s.state.crop.angle = 46.0;
        assert!(s.validate().is_err());
        let mut s = session();
        s.state.params = json!({"io": {"rotate_cw": 1.5}});
        assert!(s.validate().is_err());
        let mut s = session();
        s.source = PathBuf::from("relative.png");
        assert!(s.validate().is_err());
    }

    #[test]
    fn sessions_round_trip_and_reject_missing_photographs() {
        let dir = std::env::temp_dir().join(format!("negs-session-{}", std::process::id()));
        let store = SessionStore { file: dir.join("session.json") };
        assert!(store.load().unwrap().is_none());
        store.save(&session()).unwrap();
        let text = std::fs::read_to_string(&store.file).unwrap();
        assert!(text.contains(r#""inspectorVisible":true"#) && text.contains(r#""limitPreview":false"#));
        assert!(store.load().unwrap_err().to_string().contains("unavailable"));
        let photo = dir.join("photo.png");
        std::fs::write(&photo, b"x").unwrap();
        let mut s = session();
        s.source = photo;
        store.save(&s).unwrap();
        assert_eq!(store.load().unwrap(), Some(s));
        std::fs::write(&store.file, vec![b' '; 1_048_577]).unwrap();
        assert!(store.load().unwrap_err().to_string().contains("too large"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn schema_1_drops_dir_and_halation_values_that_never_applied() {
        let mut s = session();
        s.schema = 1;
        s.state.params = json!({"io": {"rotate_cw": 1}, "film_render": {
            "dir_couplers": {"gamma_samelayer_rgb": [0.341, 0.324, 0.273], "amount": 0.8},
            "halation": {"halation_strength": [0.05, 0.015, 0.0]},
            "grain": {"rms_granularity": [12, 13, 12]}}});
        s.migrate();
        assert_eq!(s.schema, EditorSession::SCHEMA);
        assert!(s.validate().is_ok());
        let render = &s.state.params["film_render"];
        assert!(render["dir_couplers"]["gamma_samelayer_rgb"].is_null());
        assert!(render["halation"]["halation_strength"].is_null());
        // Values that applied in schema 1 stay.
        assert_eq!(render["dir_couplers"]["amount"], json!(0.8));
        assert_eq!(render["grain"]["rms_granularity"], json!([12, 13, 12]));
        // A current session keeps set values.
        let mut current = session();
        current.state.params["film_render"] = json!({"dir_couplers": {"gamma_samelayer_rgb": [0.52, 0.51, 0.26]}});
        let before = current.clone();
        current.migrate();
        assert_eq!(current, before);
    }

    #[test]
    fn recent_files_and_groups() {
        let mut prefs = Preferences::default();
        for i in 0..12 {
            prefs.note_recent(Path::new(&format!(r"C:\p\{i}.png")));
        }
        prefs.note_recent(Path::new(r"C:\P\5.PNG"));
        assert_eq!(prefs.recent_files.len(), 10);
        assert_eq!(prefs.recent_files[0], PathBuf::from(r"C:\P\5.PNG"));
        assert!(prefs.expanded("Enlarger") && !prefs.expanded("Grain"));
        prefs.set_expanded("Grain", true);
        prefs.set_expanded("Enlarger", false);
        assert_eq!(prefs.expanded_adjustments, "Grain");
    }

    #[test]
    fn settings_from_before_previews_turn_them_on() {
        let old: Preferences = serde_json::from_str(r#"{"recentFiles": [], "checkForUpdates": false}"#).unwrap();
        assert!(old.previews && !old.check_for_updates);
        let off: Preferences = serde_json::from_str(r#"{"previews": false}"#).unwrap();
        assert!(!off.previews);
        assert!(serde_json::to_string(&off).unwrap().contains(r#""previews":false"#));
        // Keep paper: off unless saved on, under the Mac's key.
        assert!(!old.keep_paper);
        let kept: Preferences = serde_json::from_str(r#"{"keep_paper": true}"#).unwrap();
        assert!(kept.keep_paper);
        assert!(serde_json::to_string(&kept).unwrap().contains(r#""keep_paper":true"#));
    }

    /// Settings files from before Prep: start fresh, match new photographs,
    /// open on Prep (or Output where Post was chosen), and lend no preview limit.
    #[test]
    fn settings_from_before_prep_take_the_new_defaults() {
        let old: Preferences = serde_json::from_str(r#"{"inspectorTab": "Post"}"#).unwrap();
        assert!(old.fresh_edits && old.match_new_photos && !old.low_memory_export && !old.lab_all_controls);
        assert_eq!((old.tab(), old.limit_preview, old.scope_height), ("Output", None, 88.0));
        let lab: Preferences = serde_json::from_str(r#"{"inspectorTab": "Lab"}"#).unwrap();
        assert_eq!(lab.tab(), "Prep", "Every file saved Lab as the default");
        let mut chosen = lab.clone();
        chosen.choose_tab("Lab");
        assert_eq!(chosen.tab(), "Lab");
        assert_eq!(Preferences::default().tab(), "Prep");
        let kept: Preferences = serde_json::from_str(r#"{"freshEditsForNewPhotos": false, "autoPlaceNewImages": false, "limitPreview": true}"#).unwrap();
        assert!(!kept.fresh_edits && !kept.match_new_photos && kept.limits_preview());
        let text = serde_json::to_string(&kept).unwrap();
        assert!(text.contains(r#""freshEditsForNewPhotos":false"#) && text.contains(r#""autoPlaceNewImages":false"#));
    }

    /// The welcome card's flag: off for new users and for settings files
    /// from before it, stored as `welcomeSeen`.
    #[test]
    fn welcome_seen_defaults_off_and_round_trips() {
        assert!(!Preferences::default().welcome_seen);
        let older: Preferences = serde_json::from_str(r#"{"appTheme": "contactSheet", "showNegsBuiltFilms": false}"#).unwrap();
        assert!(!older.welcome_seen, "people updating see the card too");
        let seen = Preferences { welcome_seen: true, ..Preferences::default() };
        let text = serde_json::to_string(&seen).unwrap();
        assert!(text.contains(r#""welcomeSeen":true"#), "{text}");
        assert!(serde_json::from_str::<Preferences>(&text).unwrap().welcome_seen);
    }

    #[test]
    fn the_welcome_shows_once_and_never_under_a_profile_dir() {
        assert!(welcome_wanted(false, false, false), "first launch");
        assert!(!welcome_wanted(true, false, false), "closed once");
        assert!(!welcome_wanted(false, true, false), "tests and benchmarks");
        assert!(welcome_wanted(true, true, true), "NEGS_WELCOME=1");
    }

    #[test]
    fn favourites_keep_the_order_starred() {
        // A user who cleared the defaults; new users start with four (below).
        let mut prefs = Preferences { favorite_films: vec![], ..Preferences::default() };
        prefs.toggle_favorite("portra", false);
        prefs.toggle_favorite("gold", false);
        prefs.toggle_favorite("endura", true);
        assert_eq!(prefs.favorites(false), ["portra", "gold"]);
        assert!(prefs.is_favorite("endura", true) && !prefs.is_favorite("endura", false));
        prefs.toggle_favorite("portra", false);
        prefs.toggle_favorite("portra", false);
        assert_eq!(prefs.favorites(false), ["gold", "portra"]);
    }

    /// New users start with the four films, and papers with none (`f182c00`).
    #[test]
    fn new_users_start_with_four_favourite_films() {
        let fresh = Preferences::default();
        assert_eq!(fresh.favorites(false), ["kodak_gold_200", "kodak_portra_400", "kodak_ektar_100", "fujifilm_c200"]);
        assert!(fresh.favorites(true).is_empty());
    }

    /// The saved list is the user's, as on the Mac and Linux: a file without
    /// it (from before favourites) gets the four, an empty one stays empty,
    /// and a custom one is kept in its order, with ids the catalog lacks.
    #[test]
    fn saved_favourites_are_kept_as_saved() {
        let defaults: Vec<String> = DEFAULT_FAVORITE_FILMS.iter().map(|s| s.to_string()).collect();
        let empty_file: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(empty_file.favorite_films, defaults);
        let older: Preferences = serde_json::from_str(r#"{"recentFiles": [], "previews": true}"#).unwrap();
        assert_eq!((older.favorite_films, older.favorite_papers), (defaults, vec![]));
        let cleared: Preferences = serde_json::from_str(r#"{"favoriteFilms": [], "favoritePapers": []}"#).unwrap();
        assert!(cleared.favorite_films.is_empty() && cleared.favorite_papers.is_empty(), "an emptied list stays empty");
        let custom: Preferences = serde_json::from_str(r#"{"favoriteFilms": ["kodak_vision3_250d", "a_film_from_a_later_catalog"], "favoritePapers": ["kodak_endura_premier"]}"#).unwrap();
        assert_eq!(custom.favorite_films, ["kodak_vision3_250d", "a_film_from_a_later_catalog"]);
        assert_eq!(custom.favorite_papers, ["kodak_endura_premier"]);
        // Saved again, all of it comes back, including the empty list.
        for prefs in [cleared, custom] {
            let again: Preferences = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
            assert_eq!((again.favorite_films, again.favorite_papers), (prefs.favorite_films, prefs.favorite_papers));
        }
    }

    #[test]
    fn library_resume_and_copy_options_round_trip_beside_flat_library_keys() {
        let mut prefs = Preferences::default();
        prefs.library.separate_camera_jpegs = true;
        prefs.import_options.copy = true;
        prefs.import_options.template = "{date}-{seq}".to_owned();
        prefs.library_resume = Some(LibraryResume { grid: true, folders: ["/one".into(), "/two".into()].into(), ..Default::default() });
        let encoded = serde_json::to_value(prefs).unwrap();
        assert_eq!(encoded["separateCameraJPEGs"], true);
        let back: Preferences = serde_json::from_value(encoded).unwrap();
        assert_eq!(back.import_options.template, "{date}-{seq}");
        assert!(back.import_options.copy);
        assert_eq!(back.library_resume.unwrap().folders.len(), 2);
        assert!(serde_json::from_str::<Preferences>("{}").unwrap().use_library, "on until it's turned off");
    }

    #[test]
    fn saved_crop_ratios_round_trip() {
        assert!(serde_json::from_str::<Preferences>("{}").unwrap().crop_ratios.is_empty());
        let gate = crate::crop::SavedRatio { name: "Hasselblad 500C/M".into(), width: 55.75, height: 55.5 };
        let text = serde_json::to_string(&Preferences { crop_ratios: vec![gate.clone()], ..Preferences::default() }).unwrap();
        assert!(text.contains(r#""cropRatios":[{"name":"Hasselblad 500C/M","width":55.75,"height":55.5}]"#), "{text}");
        assert_eq!(serde_json::from_str::<Preferences>(&text).unwrap().crop_ratios, [gate]);
    }

    #[test]
    fn sampler_preferences_default_and_round_trip() {
        let fresh = Preferences::default();
        assert_eq!(fresh.sample_format, "rgb");
        assert_eq!(fresh.sample_patch, 11);
        assert!(fresh.sample_skin_indicator);
        assert!(!fresh.sample_zones);
        let older: Preferences = serde_json::from_str("{}").unwrap();
        assert_eq!(
            (older.sample_format, older.sample_patch, older.sample_skin_indicator, older.sample_zones),
            ("rgb".to_string(), 11, true, false)
        );
        let custom = Preferences {
            sample_format: "lab".into(),
            sample_patch: 25,
            sample_skin_indicator: false,
            sample_zones: true,
            ..Preferences::default()
        };
        let text = serde_json::to_string(&custom).unwrap();
        assert!(
            text.contains(r#""sampleFormat":"lab""#)
                && text.contains(r#""samplePatch":25"#)
                && text.contains(r#""sampleSkinIndicator":false"#)
                && text.contains(r#""sampleZones":true"#),
            "{text}"
        );
        let back: Preferences = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (back.sample_format, back.sample_patch, back.sample_skin_indicator, back.sample_zones),
            ("lab".to_string(), 25, false, true)
        );
    }

    #[test]
    fn same_path_compares_by_component_and_case_insensitively() {
        assert!(same_path(Path::new("/u/Pictures/2026"), Path::new("/u/pictures/2026/")));
        assert!(same_path(&Path::new("/u/Pictures").join("2026"), Path::new("/u/Pictures/2026")));
        assert!(same_path(&Path::new("/u/Pictures").join("2026"), Path::new("/u/pictures/2026")));
        assert!(!same_path(Path::new("/u/Pictures/2025"), Path::new("/u/Pictures/2026")));
    }
}
