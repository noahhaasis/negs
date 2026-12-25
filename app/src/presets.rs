//! Presets Sidebar (`PresetsState` + `render_presets`).
//!
//! The Presets pane as SwiftUI draws it (`PresetInspector.swift`): two columns
//! of square 3:2 pictures in the 22 pt gutters, the one applied last ringed in
//! pencil; inline rename underlined in pencil with live `name::problem`
//! validation, pointer drag-to-reorder, external `.json` file drag-and-drop,
//! right-click context menu, and empty state.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    Bounds, ClipboardItem, ContentMask, Context, Corners, DragMoveEvent, ExternalPaths, FocusHandle,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathPromptOptions, Pixels, Point, SharedString, Window, canvas, div, fill, prelude::*, px,
};
use negs_app::border::{BorderSettings, BorderStyle};
use negs_app::model::Model;
use negs_app::preset_sheet::{self, Holds};
use negs_app::presets::{Library, PresetFile, Status as PresetStatus, name as preset_name};
use negs_app::previews::{Bitmap, Target};
use negs_app::state::Stock;
use negs_app::thumb_compose;

use crate::NegsApp;
use crate::color_display::color_manage_srgb_to_bgra;
use crate::theme_gpui::{GpuiTheme, one_line};
use crate::tile_cache::{TileImageCache, cover_bounds};

/// Recommended width for the right-hand Presets sidebar in DIPs.
pub const PRESETS_SIDEBAR_WIDTH: f32 = 332.0;

const COLUMN_GAP: f32 = 14.0;
const ROW_GAP: f32 = 20.0;
const SIDE_GUTTER: f32 = 22.0;
/// The loose ring round the pane while files are over it (`presets.css`).
const DROP_RING: negs_marks::Radii = negs_marks::Radii { horizontal: [18.0, 26.0, 16.0, 24.0], vertical: [22.0, 14.0, 26.0, 16.0], relative: false };
const PRESETS_EMPTY_TEXT: &str = "Save this photograph’s look with New and choose what goes in it, or import presets made in Negs or spektrafilm. You can also drop them here.";
/// Where "New" is in it, upright in `label`.
const PRESETS_EMPTY_NEW: std::ops::Range<usize> = 35..38;
const FOOT_HEIGHT: f32 = 34.0;
/// The height of a tile's name, also while it's typed.
const NAME_LINE: f32 = 17.0;
const DRAG_THRESHOLD_PX: f32 = 6.0;

/// Formatted detail lines shown beneath a preset's name.
const KEEPS_FILM: &str = "keeps the photo’s film";
const KEEPS_PAPER: &str = "keeps the photo’s paper";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PresetDetail {
    Valid {
        film: String,
        paper_lead: &'static str,
        paper_name: String,
    },
    Invalid(String),
    Checking,
}

/// What a preset saved from a choice of settings says it holds; `None` for
/// one that holds everything.
pub fn holds(status: Option<&PresetStatus>) -> Option<Holds> {
    match status {
        Some(PresetStatus::Valid { includes: Some(includes), .. }) => Some(Holds::new(includes)),
        _ => None,
    }
}

/// The tag in a tile's corner: Prep and Border come with it.
pub fn tile_tag(status: Option<&PresetStatus>) -> Option<String> {
    match holds(status) {
        Some(holds) => preset_sheet::tag(&holds),
        None => matches!(status, Some(PresetStatus::Valid { prep: true, .. })).then(|| "Prep".into()),
    }
}

/// Formats a preset's film/paper or invalid status into its display lines.
pub fn format_preset_detail(status: Option<&PresetStatus>, stocks: &[Stock]) -> PresetDetail {
    let stock_name = |id: &str, paper: bool| -> String {
        stocks
            .iter()
            .find(|s| s.paper == paper && s.id == id)
            .map_or_else(|| id.to_owned(), |s| s.name.clone())
    };
    match status {
        Some(PresetStatus::Valid {
            film, paper, scan, ..
        }) => {
            let film_display = stock_name(film, false);
            let holds = holds(status);
            if let Some(holds) = holds.as_ref().filter(|h| !h.film) {
                PresetDetail::Valid { film: holds.summary(), paper_lead: KEEPS_FILM, paper_name: String::new() }
            } else if holds.is_some_and(|h| !h.paper) {
                PresetDetail::Valid { film: film_display, paper_lead: KEEPS_PAPER, paper_name: String::new() }
            } else if *scan {
                PresetDetail::Valid {
                    film: film_display,
                    paper_lead: "not printed · film scan",
                    paper_name: String::new(),
                }
            } else {
                PresetDetail::Valid {
                    film: film_display,
                    paper_lead: "printed on",
                    paper_name: stock_name(paper, true),
                }
            }
        }
        Some(PresetStatus::Invalid(reason)) => PresetDetail::Invalid(reason.clone()),
        Some(PresetStatus::Checking) | None => PresetDetail::Checking,
    }
}

/// A tile's picture: cut to fill it, or `whole` (a frame needs all of it).
#[derive(Clone)]
struct TilePicture {
    image: Arc<gpui::RenderImage>,
    width: u32,
    height: u32,
    dimmed: bool,
    whole: bool,
}

/// A thumbnail inside a border, and what it was made from.
struct Framed {
    bitmap: Arc<Bitmap>,
    border: BorderSettings,
    film: String,
    image: Option<(Arc<gpui::RenderImage>, u32, u32, bool)>,
    busy: bool,
}

/// `bitmap` inside `border`, as the exporter draws it; with a plain mat it's
/// first cut to the tile's 3:2, so the mat frames the whole tile. Says
/// whether the tile has to show all of it.
pub fn bordered_thumbnail(bgra: &[u8], width: u32, height: u32, finish: &thumb_compose::Finish) -> Option<(image::RgbaImage, bool)> {
    let mut photo = image::RgbaImage::from_raw(width, height, bgra.to_vec())?;
    photo.pixels_mut().for_each(|p| p.0.swap(0, 2));
    let border = finish.border?;
    let film_frame = matches!(border.style, BorderStyle::Film | BorderStyle::Film35);
    if !film_frame && !border.instagram {
        let (w, h) = if width * 2 > height * 3 { (height * 3 / 2, height) } else { (width, width * 2 / 3) };
        photo = image::imageops::crop_imm(&photo, (width - w) / 2, (height - h) / 2, w.max(1), h.max(1)).to_image();
    }
    let size = photo.dimensions();
    let bordered = thumb_compose::finish(photo, finish);
    let whole = bordered.dimensions() != size && (film_frame || border.instagram);
    Some((bordered, whole))
}

/// The thumbnail inside its border, composed off the UI thread; until it is,
/// the one composed before, if any.
fn framed_picture(
    app: &mut NegsApp,
    path: &Path,
    bitmap: &Arc<Bitmap>,
    mut border: BorderSettings,
    film: String,
    cx: &mut Context<NegsApp>,
) -> Option<(Arc<gpui::RenderImage>, u32, u32, bool)> {
    let data = app.model.engine_paths()?.data.clone();
    // The thumbnail is in the display's colours already; so must the mat be.
    let transform = app.canvas.display_profile.transform.clone();
    for color in [&mut border.color, &mut border.line_color] {
        let [b, g, r, _] = color_manage_srgb_to_bgra(color.0, transform.as_deref());
        color.0 = [r, g, b];
    }
    let entry = app.presets.framed.entry(path.to_path_buf()).or_insert_with(|| Framed {
        bitmap: bitmap.clone(),
        border,
        film: String::new(),
        image: None,
        busy: false,
    });
    let current = Arc::ptr_eq(&entry.bitmap, bitmap) && entry.border == border && entry.film == film;
    // A new entry's film is empty, so it isn't current yet.
    if !entry.busy && !current {
        (entry.bitmap, entry.border, entry.film, entry.busy) = (bitmap.clone(), border, film.clone(), true);
        let finish = thumb_compose::Finish { rotation: 0, flip: false, vignette: Default::default(), border: Some(border), film, data: Some(data) };
        let source = bitmap.clone();
        let job = cx.background_executor().spawn(async move {
            let (mut picture, whole) = bordered_thumbnail(&source.bgra, source.width, source.height, &finish)?;
            picture.pixels_mut().for_each(|p| p.0.swap(0, 2));
            let (w, h) = picture.dimensions();
            Some((crate::color_display::bgra_to_render_image(picture.into_raw(), w, h), w, h, whole))
        });
        let path = path.to_path_buf();
        cx.spawn(async move |this, cx| {
            let built = job.await;
            let _ = this.update(cx, |app, cx| {
                let Some(entry) = app.presets.framed.get_mut(&path) else { return };
                entry.busy = false;
                let old = std::mem::replace(&mut entry.image, built);
                app.presets.framed_drops.extend(old.map(|(image, ..)| image));
                cx.notify();
            });
        })
        .detach();
    }
    entry.image.clone()
}

/// The picture of `width` × `height` as large as fits in `bounds`, centred.
fn contain_bounds(bounds: Bounds<Pixels>, width: u32, height: u32) -> Bounds<Pixels> {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let scale = (w / width.max(1) as f32).min(h / height.max(1) as f32);
    let size = gpui::size(px(width as f32 * scale), px(height as f32 * scale));
    let origin = gpui::point(bounds.origin.x + px((w - f32::from(size.width)) / 2.0), bounds.origin.y + px((h - f32::from(size.height)) / 2.0));
    Bounds { origin, size }
}

/// Reorders a slice by moving the item at `from` to index `to` (clamped to bounds).
pub fn reorder_presets<T: Clone>(items: &[T], from: usize, to: usize) -> Vec<T> {
    if items.is_empty() || from >= items.len() {
        return items.to_vec();
    }
    let target = to.min(items.len() - 1);
    if from == target {
        return items.to_vec();
    }
    let mut out = items.to_vec();
    let moved = out.remove(from);
    out.insert(target, moved);
    out
}

/// Filters external dropped paths down to `.json` preset files (case-insensitive).
pub fn filter_json_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .filter(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        })
        .cloned()
        .collect()
}

/// Validates a draft preset name using `negs_app::presets::name::problem`.
pub fn validate_preset_name(draft: &str) -> Option<String> {
    preset_name::problem(draft.trim())
}

/// Footer bar copy: normal hint vs drop-target highlight.
pub fn footer_hint(drop_active: bool) -> &'static str {
    if drop_active {
        "drop to import"
    } else {
        "click to apply · drag to sort · drop files to import"
    }
}

/// Self-contained UTF-8-safe single-line text editor state used for inline rename.
#[derive(Clone, Debug)]
struct InlineRename {
    file: PresetFile,
    draft: String,
    /// Cursor position in Unicode scalar (`char`) indices.
    cursor: usize,
    select_all: bool,
    error: Option<String>,
    needs_focus: bool,
}

impl InlineRename {
    fn new(file: PresetFile) -> Self {
        let draft = file.name();
        let cursor = draft.chars().count();
        Self {
            file,
            draft,
            cursor,
            select_all: true,
            error: None,
            needs_focus: true,
        }
    }

    fn char_len(&self) -> usize {
        self.draft.chars().count()
    }

    fn byte_index(&self, char_idx: usize) -> usize {
        self.draft
            .char_indices()
            .nth(char_idx)
            .map_or(self.draft.len(), |(b, _)| b)
    }

    fn clear_if_selected_all(&mut self) {
        if self.select_all {
            self.draft.clear();
            self.cursor = 0;
            self.select_all = false;
        }
    }

    fn insert_str(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        self.clear_if_selected_all();
        let byte_pos = self.byte_index(self.cursor);
        self.draft.insert_str(byte_pos, &clean);
        self.cursor += clean.chars().count();
        self.revalidate();
    }

    fn backspace(&mut self) {
        if self.select_all {
            self.draft.clear();
            self.cursor = 0;
            self.select_all = false;
        } else if self.cursor > 0 {
            let start = self.byte_index(self.cursor - 1);
            let end = self.byte_index(self.cursor);
            self.draft.replace_range(start..end, "");
            self.cursor -= 1;
        }
        self.revalidate();
    }

    fn delete(&mut self) {
        if self.select_all {
            self.draft.clear();
            self.cursor = 0;
            self.select_all = false;
        } else if self.cursor < self.char_len() {
            let start = self.byte_index(self.cursor);
            let end = self.byte_index(self.cursor + 1);
            self.draft.replace_range(start..end, "");
        }
        self.revalidate();
    }

    fn move_left(&mut self) {
        if self.select_all {
            self.cursor = 0;
            self.select_all = false;
        } else {
            self.cursor = self.cursor.saturating_sub(1);
        }
    }

    fn move_right(&mut self) {
        if self.select_all {
            self.cursor = self.char_len();
            self.select_all = false;
        } else {
            self.cursor = (self.cursor + 1).min(self.char_len());
        }
    }

    fn move_home(&mut self) {
        self.cursor = 0;
        self.select_all = false;
    }

    fn move_end(&mut self) {
        self.cursor = self.char_len();
        self.select_all = false;
    }

    fn revalidate(&mut self) {
        self.error = validate_preset_name(&self.draft);
    }

    fn before_and_after_cursor(&self) -> (&str, &str) {
        let split = self.byte_index(self.cursor);
        (&self.draft[..split], &self.draft[split..])
    }
}

#[derive(Clone, Debug)]
struct DragReorder {
    from: usize,
    over: usize,
}


/// Interactive state for the Presets sidebar.
pub struct PresetsState {
    pub tile_cache: TileImageCache,
    rename_focus: FocusHandle,
    renaming: Option<InlineRename>,
    press: Option<(usize, Point<Pixels>)>,
    drag: Option<DragReorder>,
    pub(crate) selected_index: Option<usize>,
    drop_active: bool,
    last_pane_bounds: Bounds<Pixels>,
    /// The tile under the pointer (its name brightens to `paper`).
    hovered: Option<usize>,
    /// The tiles' scroll, to bring a tile the keyboard focused into view.
    pub scroll: gpui::ScrollHandle,
    /// Thumbnails inside their border, and the pictures they replaced.
    framed: HashMap<PathBuf, Framed>,
    framed_drops: Vec<Arc<gpui::RenderImage>>,
}

impl PresetsState {
    pub fn new(cx: &mut Context<NegsApp>) -> Self {
        Self {
            tile_cache: TileImageCache::new(),
            rename_focus: cx.focus_handle(),
            renaming: None,
            press: None,
            drag: None,
            selected_index: None,
            drop_active: false,
            last_pane_bounds: Bounds::default(),
            hovered: None,
            scroll: gpui::ScrollHandle::new(),
            framed: HashMap::new(),
            framed_drops: Vec::new(),
        }
    }

    pub fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }


    /// Releases all cached preset thumbnail `RenderImage`s from GPUI's atlas.
    pub fn clear_cache(&mut self, window: &mut Window) {
        self.tile_cache.clear(window);
        self.framed_drops.extend(self.framed.drain().filter_map(|(_, f)| f.image.map(|(image, ..)| image)));
        for image in self.framed_drops.drain(..) {
            let _ = window.drop_image(image);
        }
    }

    /// Begins inline renaming of `file` on its tile name line.
    pub fn begin_rename(
        &mut self,
        file: &PresetFile,
        window: &mut Window,
        cx: &mut Context<NegsApp>,
    ) {
        self.drag = None;
        self.press = None;
        self.renaming = Some(InlineRename::new(file.clone()));
        window.focus(&self.rename_focus);
        cx.notify();
    }

    /// Commits the current inline rename if valid; otherwise keeps editing with inline error.
    pub fn commit_rename(
        &mut self,
        model: &mut Model,
        window: &mut Window,
        cx: &mut Context<NegsApp>,
    ) {
        let Some(mut draft) = self.renaming.take() else {
            return;
        };
        draft.revalidate();
        if draft.error.is_some() {
            // Keep editing so the user sees the live validation warning.
            self.renaming = Some(draft);
            cx.notify();
            return;
        }
        let trimmed = draft.draft.trim().to_owned();
        model.rename_preset(&draft.file, &trimmed);
        window.blur();
        cx.notify();
    }

    /// Cancels the current inline rename: the old name stays.
    pub fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<NegsApp>) {
        if self.renaming.take().is_none() {
            return;
        }
        window.blur();
        cx.notify();
    }

    /// Gives a rename just begun the keys, and forgets a selection the list
    /// no longer has.
    pub fn sync_from_model(
        &mut self,
        model: &Model,
        window: &mut Window,
        cx: &mut Context<NegsApp>,
    ) {
        if let Some(rename) = self.renaming.as_mut() {
            if rename.needs_focus {
                rename.needs_focus = false;
                window.focus(&self.rename_focus);
            }
        }
        if let Some(sel) = self.selected_index {
            if sel >= model.presets.len() {
                self.selected_index = None;
            }
        }
        let _ = cx;
    }

    /// Handles keyboard shortcuts relevant to the Presets sidebar (`F2` to rename,
    /// `Escape` to dismiss context menu). Returns `true` if the key was handled.
    pub fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        model: &mut Model,
        window: &mut Window,
        cx: &mut Context<NegsApp>,
    ) -> bool {
        if self.renaming.is_some() {
            return false;
        }
        if event.keystroke.key == "f2" && model.can_change_presets() {
            let target = self
                .selected_index
                .and_then(|i| model.presets.get(i))
                .or_else(|| {
                    model
                        .applied_preset()
                        .and_then(|p| model.presets.iter().find(|f| &f.path == p))
                })
                .or_else(|| model.presets.first())
                .cloned();
            if let Some(file) = target {
                self.begin_rename(&file, window, cx);
                return true;
            }
        }
        false
    }

    /// Prompts the user to pick one or more `.json` preset files and imports them.
    /// Designed so `PaneHeader` ("Import…") and the empty state can share one entry point.
    pub fn prompt_import_presets(_window: &mut Window, cx: &mut Context<NegsApp>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(SharedString::from("Import Presets")),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                let json_paths = filter_json_paths(&paths);
                if !json_paths.is_empty() {
                    let _ = this.update(cx, |app, cx| {
                        app.model.import_presets(json_paths, None);
                        app.model.pump_previews();
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// Prompts the user for a destination `.json` path and exports `file` byte-for-byte.
    pub fn prompt_export_preset(
        file: PresetFile,
        _window: &mut Window,
        cx: &mut Context<NegsApp>,
    ) {
        let suggested = format!("{}.json", file.name());
        let dir = negs_app::platform::pictures_dir();
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(dest))) = receiver.await {
                let _ = this.update(cx, |app, cx| {
                    app.model.export_preset(&file, &dest);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Opens the Presets folder in the OS file manager (or reveals `target` if provided).
    pub fn show_presets_folder(target: Option<&Path>) {
        let folder = Library::default().folder;
        let _ = std::fs::create_dir_all(&folder);
        match target.filter(|p| p.exists()) {
            Some(file) => negs_app::platform::reveal_in_file_manager(&[file.to_path_buf()]),
            None => negs_app::platform::open_folder_in_file_manager(&folder),
        }
    }

    fn handle_rename_key(
        &mut self,
        event: &KeyDownEvent,
        model: &mut Model,
        window: &mut Window,
        cx: &mut Context<NegsApp>,
    ) {
        let key = event.keystroke.key.as_str();
        let cmd = if cfg!(target_os = "macos") {
            event.keystroke.modifiers.platform
        } else {
            event.keystroke.modifiers.control
        };

        if key == "enter" {
            self.commit_rename(model, window, cx);
            return;
        }
        if key == "escape" {
            self.cancel_rename(window, cx);
            return;
        }

        let Some(rename) = self.renaming.as_mut() else {
            return;
        };

        if cmd {
            match key {
                "a" => {
                    rename.select_all = true;
                    rename.cursor = rename.char_len();
                }
                "c" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(rename.draft.clone()));
                }
                "x" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(rename.draft.clone()));
                    rename.draft.clear();
                    rename.cursor = 0;
                    rename.select_all = false;
                    rename.revalidate();
                }
                "v" => {
                    if let Some(item) = cx.read_from_clipboard() {
                        if let Some(text) = item.text() {
                            rename.insert_str(&text);
                        }
                    }
                }
                _ => return,
            }
            cx.notify();
            return;
        }

        match key {
            "backspace" => rename.backspace(),
            "delete" => rename.delete(),
            "left" => rename.move_left(),
            "right" => rename.move_right(),
            "home" => rename.move_home(),
            "end" => rename.move_end(),
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                {
                    if let Some(ch) = event.keystroke.key_char.as_deref() {
                        rename.insert_str(ch);
                    } else if key.len() == 1 {
                        rename.insert_str(key);
                    } else if key == "space" {
                        rename.insert_str(" ");
                    } else {
                        return;
                    }
                } else {
                    return;
                }
            }
        }
        cx.notify();
    }
}

/// Renders the Presets sidebar contents (tiles grid or empty state, footer bar,
/// and floating right-click context menu).
pub fn render_presets(
    app: &mut NegsApp,
    window: &mut Window,
    cx: &mut Context<NegsApp>,
) -> impl IntoElement {
    // Sync rename requests from Model and report visible range so `pump_previews` develops tiles.
    app.presets.sync_from_model(&app.model, window, cx);
    // A preset just saved is at the end of the list.
    if app.model.preset_added.take().is_some() {
        app.presets.scroll.scroll_to_item(app.model.presets.len().saturating_sub(1) / 2);
    }
    let count = app.model.presets.len();
    app.model.set_visible_presets(0..count);
    let _ = app.model.pump_previews();

    let theme = app.theme.clone();
    let enabled = app.model.can_change_presets();
    let show_previews = app.model.prefs.previews;
    let applied_path = app.model.applied_preset().cloned();
    let files = app.model.presets.clone();
    let drag_state = app.presets.drag.clone();
    let drop_active = app.presets.drop_active;
    let pane_bounds = app.presets.last_pane_bounds;

    // Resolve thumbnails through the shared VRAM-safe TileImageCache.
    app.presets.tile_cache.begin_frame();
    let mut tile_images: Vec<Option<TilePicture>> = Vec::with_capacity(files.len());
    for file in &files {
        let is_invalid = matches!(
            app.model.preset_status.get(file),
            Some(PresetStatus::Invalid(_))
        );
        let entry = if show_previews && !is_invalid {
            app.model
                .previews
                .thumb(&Target::Preset(file.path.clone()))
                .and_then(|thumb| {
                    thumb.image.as_ref().map(|bmp| (bmp.clone(), thumb.dimmed))
                })
        } else {
            None
        };
        let picture = entry.map(|(bitmap, dimmed)| {
            // The border the preset brings, or the photograph's, which stays.
            let status = app.model.preset_status.get(file);
            let border = match status {
                Some(PresetStatus::Valid { border: Some(border), .. }) => *border,
                _ => app.model.state.border,
            };
            let film = match status {
                Some(PresetStatus::Valid { film, .. }) if holds(status).is_none_or(|h| h.film) => film.clone(),
                _ => app.model.state.film.clone(),
            };
            match border.enabled.then(|| framed_picture(app, &file.path, &bitmap, border, film, cx)).flatten() {
                Some((image, width, height, whole)) => TilePicture { image, width, height, dimmed, whole },
                None => TilePicture { image: app.presets.tile_cache.get_or_insert(&bitmap), width: bitmap.width, height: bitmap.height, dimmed, whole: false },
            }
        });
        tile_images.push(picture);
    }
    app.presets.tile_cache.retain_used(window);
    app.presets.framed.retain(|path, framed| {
        let listed = files.iter().any(|f| &f.path == path);
        if !listed {
            app.presets.framed_drops.extend(framed.image.take().map(|(image, ..)| image));
        }
        listed
    });
    for image in app.presets.framed_drops.drain(..) {
        let _ = window.drop_image(image);
    }

    let details: Vec<PresetDetail> = files
        .iter()
        .map(|f| format_preset_detail(app.model.preset_status.get(f), &app.model.stocks))
        .collect();

    let entity = cx.entity().clone();
    let bounds_tracker = canvas(
        {
            let entity = entity.clone();
            move |bounds, _window, cx| {
                entity.update(cx, |this, _cx| {
                    this.presets.last_pane_bounds = bounds;
                });
            }
        },
        |_bounds, (), _window, _cx| {},
    )
    .absolute()
    .inset_0();

    // The tiles' width: two columns in the gutters, 14 apart; pictures 3:2.
    let pane_w = f32::from(pane_bounds.size.width);
    let pane_w = if pane_w > 1.0 { pane_w } else { PRESETS_SIDEBAR_WIDTH };
    let tile_w = ((pane_w - 2.0 * SIDE_GUTTER - COLUMN_GAP) / 2.0).max(40.0);
    let picture_h = (tile_w * 2.0 / 3.0).round();

    // While a tile is dragged the others make room as it goes (SwiftUI's
    // drag order): shown in the order it would land in.
    let order: Vec<usize> = match &drag_state {
        Some(d) if d.from != d.over && d.from < files.len() && d.over < files.len() => {
            let ids: Vec<usize> = (0..files.len()).collect();
            reorder_presets(&ids, d.from, d.over)
        }
        _ => (0..files.len()).collect(),
    };

    let body = if files.is_empty() {
        render_empty_state(&theme, enabled, cx).into_any_element()
    } else {
        let mut rows = Vec::new();
        for row in order.chunks(2) {
            let mut cells = vec![];
            for (slot, &i) in row.iter().enumerate() {
                let position = rows.len() * 2 + slot;
                let look = enabled.then(|| {
                    app.inspector.focus.look(crate::focus::Stop::Preset(i), None, theme.paper, window, cx)
                });
                let tile = render_preset_tile(
                        app,
                        i,
                        position,
                        &files[i],
                        &details[i],
                        tile_images[i].clone(),
                        applied_path.as_ref() == Some(&files[i].path),
                        show_previews,
                        enabled,
                        drag_state.as_ref(),
                        (tile_w, picture_h),
                        &theme,
                        cx,
                    );
                cells.push(match look {
                    Some(look) => look.wrap(tile),
                    None => tile.into_any_element(),
                });
            }
            if cells.len() == 1 {
                cells.push(div().w(px(tile_w)).into_any_element());
            }
            rows.push(div().flex().flex_row().items_start().gap(px(COLUMN_GAP)).children(cells));
        }

        div()
            .id("presets-scroll-grid")
            .flex_1()
            .w_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&app.presets.scroll)
            .px(px(SIDE_GUTTER))
            .pt(px(18.0))
            .pb(px(22.0))
            .flex()
            .flex_col()
            .gap(px(ROW_GAP))
            .children(rows)
            .into_any_element()
    };

    // "click to apply · drag to sort · drop files to import", 34 tall under a rule.
    let (foot_font, foot_size) = theme.serif_spec(13.0, 400.0, true);
    let footer = div()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .h(px(FOOT_HEIGHT))
        .flex_shrink_0()
        .border_t_1()
        .border_color(theme.line)
        .font(foot_font)
        .text_size(px(foot_size))
        .text_color(if drop_active { theme.paper } else { theme.dim })
        .overflow_hidden()
        .whitespace_nowrap()
        .child(footer_hint(drop_active));

    // The loose ring round the pane while files are over it, 9 in.
    let drop_ring = {
        let theme = theme.clone();
        canvas(|_b, _w, _cx| {}, move |bounds: Bounds<Pixels>, (), window, _cx| {
            let r = Bounds {
                origin: gpui::point(bounds.origin.x + px(9.0), bounds.origin.y + px(9.0)),
                size: gpui::size(bounds.size.width - px(18.0), bounds.size.height - px(18.0)),
            };
            crate::marks_gpui::paint_ink_ring(window, r, DROP_RING, 0.0, &theme);
        })
        .absolute()
        .inset_0()
    };

    div()
        .id("presets-sidebar-root")
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .w_full()
        .min_h_0()
        .bg(theme.panel)
        // `InkRule` under the pane's header.
        .border_t_1()
        .border_color(theme.line)
        .on_drag_move::<ExternalPaths>(cx.listener(|this, event: &DragMoveEvent<ExternalPaths>, _window, cx| {
            let inside = event.bounds.contains(&event.event.position) && this.model.can_change_presets();
            if this.presets.drop_active != inside {
                this.presets.drop_active = inside;
                cx.notify();
            }
        }))
        .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
            this.presets.drop_active = false;
            let json_paths = filter_json_paths(paths.paths());
            if !json_paths.is_empty() {
                this.model.import_presets(json_paths, None);
                let _ = this.model.pump_previews();
            }
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _event: &MouseDownEvent, window, cx| {
                if this.presets.is_renaming() {
                    this.presets.commit_rename(&mut this.model, window, cx);
                }
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                this.presets.press = None;
                if let Some(drag) = this.presets.drag.take() {
                    if drag.from != drag.over {
                        let reordered = reorder_presets(&this.model.presets, drag.from, drag.over);
                        this.model.move_presets(reordered);
                    }
                    cx.notify();
                }
            }),
        )
        .child(bounds_tracker)
        .child(body)
        .when(!files.is_empty(), |el| el.child(footer))
        .when(drop_active, |el| el.child(drop_ring))

}

/// One preset (`PresetTile`): the photograph developed through it at 3:2,
/// square and borderless, ringed in pencil when applied last; its name in
/// serif 15 (600 applied) and its film and paper on two serif 12.5 lines,
/// each cut rather than wrapped.
#[allow(clippy::too_many_arguments)]
fn render_preset_tile(
    app: &NegsApp,
    index: usize,
    position: usize,
    file: &PresetFile,
    detail: &PresetDetail,
    thumb: Option<TilePicture>,
    applied: bool,
    show_previews: bool,
    enabled: bool,
    drag_state: Option<&DragReorder>,
    (tile_w, picture_h): (f32, f32),
    theme: &GpuiTheme,
    cx: &mut Context<NegsApp>,
) -> impl IntoElement + use<> {
    let is_invalid = matches!(detail, PresetDetail::Invalid(_));
    let is_valid = matches!(detail, PresetDetail::Valid { .. });
    let is_renaming = app
        .presets
        .renaming
        .as_ref()
        .is_some_and(|r| r.file.path == file.path);
    let is_drag_source = drag_state.is_some_and(|d| d.from == index);
    let hovering = app.presets.hovered == Some(index);

    let blank = theme.blank;
    let dim = theme.dim;
    let paper = theme.paper;
    let label = theme.label;
    let warn = theme.warn;

    let file_click = file.clone();
    let file_ctx = file.clone();

    let thumb_well = show_previews.then(|| {
        let thumb_canvas = thumb.map(|TilePicture { image: render_img, width: img_w, height: img_h, dimmed, whole }| {
            canvas(
                |_bounds, _window, _cx| {},
                move |bounds: Bounds<Pixels>, (), window, _cx| {
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        let draw_bounds = if whole { contain_bounds(bounds, img_w, img_h) } else { cover_bounds(bounds, img_w, img_h) };
                        let _ = window.paint_image(
                            draw_bounds,
                            Corners::default(),
                            render_img.clone(),
                            0,
                            false,
                        );
                        if dimmed {
                            window.paint_quad(fill(bounds, blank.opacity(0.45)));
                        }
                    });
                },
            )
            .size_full()
        });
        let (cant_font, cant_size) = theme.serif_spec(13.0, 400.0, true);

        div()
            .relative()
            .w(px(tile_w))
            .h(px(picture_h))
            .overflow_hidden()
            .bg(blank)
            .when_some(thumb_canvas.filter(|_| !is_invalid), |el, c| el.child(c))
            .when(is_invalid, |el| {
                el.flex()
                    .items_center()
                    .justify_center()
                    .child(div().font(cant_font).text_size(px(cant_size)).text_color(dim).child("can’t be read"))
            })
    });

    // The ring round the picture (6 out above and below, 7 at the sides,
    // tilted −1°), over the clip.
    let ring = (applied && show_previews).then(|| {
        let theme = theme.clone();
        canvas(|_b, _w, _cx| {}, move |bounds: Bounds<Pixels>, (), window, _cx| {
            let r = Bounds {
                origin: gpui::point(bounds.origin.x - px(7.0), bounds.origin.y - px(6.0)),
                size: gpui::size(px(tile_w + 14.0), px(picture_h + 12.0)),
            };
            crate::marks_gpui::paint_ink_ring(window, r, negs_marks::Radii::BOX, -1.0, &theme);
        })
        .absolute()
        .left_0()
        .top_0()
        .w(px(tile_w))
        .h(px(picture_h))
    });

    // Prep and Border come with it: a tag in the picture's corner, or
    // without previews after the film.
    let status = app.model.preset_status.get(file);
    let tag = tile_tag(status);
    let thumb_well = thumb_well.map(|well| {
        well.when_some(tag.clone(), |el, tag| {
            let (font, size) = theme.serif_spec(11.5, 400.0, true);
            el.child(
                div()
                    .absolute()
                    .right(px(4.0))
                    .bottom(px(4.0))
                    .max_w(px(tile_w - 8.0))
                    .px(px(5.0))
                    .rounded(px(3.0))
                    .bg(gpui::black().opacity(0.66))
                    .font(font)
                    .text_size(px(size))
                    .line_height(px(15.0))
                    .text_color(crate::theme_gpui::hex(0xf2ebdd))
                    .map(one_line)
                    .child(tag),
            )
        })
    });

    let (name_font, name_size) = theme.serif_spec(15.0, if applied { 600.0 } else { 400.0 }, false);
    let name_block = if is_renaming {
        let rename = app.presets.renaming.as_ref().unwrap();
        let (before, after) = rename.before_and_after_cursor();
        let before = before.to_string();
        let after = after.to_string();
        let select_all = rename.select_all;
        let error = rename.error.clone();
        let focus = app.presets.rename_focus.clone();
        let (field_font, field_size) = theme.serif_spec(15.0, 400.0, false);
        let (warn_font, warn_size) = theme.serif_spec(12.5, 400.0, true);
        let pencil = {
            let theme = theme.clone();
            canvas(|_b, _w, _cx| {}, move |bounds: Bounds<Pixels>, (), window, _cx| {
                if theme.tokens.highlighter {
                    crate::marks_gpui::paint_highlighter(window, bounds, theme.tokens.plain, 2.0, theme.highlighter_ink);
                } else {
                    crate::marks_gpui::paint_pencil(window, bounds, theme.tokens.plain, negs_marks::PENCIL_WIDTH as f32, theme.accent);
                }
            })
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(-1.5))
            .h(px(5.0))
        };

        // A borderless field as wide as the name, underlined in pencil,
        // with a `paper` caret (`NameField` + `namingUnderline`).
        div()
            .id("preset-rename-input")
            .track_focus(&focus)
            .key_context("TextInput")
            .w_full()
            .flex()
            .flex_col()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, _event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                cx.stop_propagation();
                this.presets
                    .handle_rename_key(event, &mut this.model, window, cx);
            }))
            // As tall as the name it replaces, so nothing moves: the
            // underline hangs below.
            .child(
                div()
                    .relative()
                    .w_full()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .max_w_full()
                            .h(px(NAME_LINE))
                            .pr(px(8.0))
                            .font(field_font)
                            .text_size(px(field_size))
                            .line_height(px(NAME_LINE))
                            .text_color(paper)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .when(select_all, |el| el.bg(paper.opacity(0.22)))
                                    .child(before)
                                    .when(!select_all, |el| {
                                        el.child(div().w(px(1.0)).h(px(field_size + 1.0)).bg(paper))
                                    })
                                    .child(after),
                            ),
                    )
                    .child(pencil),
            )
            .when_some(error, |el, msg| {
                el.child(
                    div()
                        .mt(px(4.0))
                        .font(warn_font)
                        .text_size(px(warn_size))
                        .text_color(warn)
                        .child(msg),
                )
            })
            .into_any_element()
    } else {
        let name_color = if is_invalid {
            dim
        } else if applied || hovering {
            paper
        } else {
            label
        };
        div()
            .w_full()
            .font(name_font)
            .text_size(px(name_size))
            // SwiftUI's caption is tight: baselines 14.7 then 13.4 apart.
            .line_height(px(NAME_LINE))
            .text_color(name_color)
            .map(one_line)
            .child(file.name())
            .into_any_element()
    };

    let (line_font, line_size) = theme.serif_spec(12.5, 400.0, false);
    let (lead_font, _) = theme.serif_spec(12.5, 400.0, true);
    let line_h = 13.5;
    let detail_block = match detail {
        PresetDetail::Valid {
            film,
            paper_lead,
            paper_name,
        } => div()
            .flex()
            .flex_col()
            .w_full()
            .font(line_font.clone())
            .text_size(px(line_size))
            .line_height(px(line_h))
            .text_color(dim)
            .child(match tag.filter(|_| !show_previews) {
                Some(tag) => div()
                    .flex()
                    .gap(px(6.0))
                    .child(div().min_w_0().map(one_line).child(film.clone()))
                    .child(div().flex_shrink_0().font(lead_font.clone()).text_color(label).child(tag)),
                None => div().map(one_line).child(film.clone()),
            })
            .child({
                // The lead in italic, the paper upright, cut as one line.
                let text = if paper_name.is_empty() { paper_lead.to_string() } else { format!("{paper_lead} {paper_name}") };
                let lead = 0..paper_lead.len();
                let italic = lead_font.style;
                div().map(one_line).child(gpui::StyledText::new(text).with_highlights([(
                    lead,
                    gpui::HighlightStyle { font_style: Some(italic), ..Default::default() },
                )]))
            })
            .into_any_element(),
        PresetDetail::Invalid(reason) => div()
            .w_full()
            .font(line_font)
            .text_size(px(line_size))
            .line_height(px(line_h))
            .text_color(dim)
            .child(reason.clone())
            .into_any_element(),
        // Not checked yet: the two lines keep their place.
        PresetDetail::Checking => div().w_full().h(px(line_h * 2.0)).into_any_element(),
    };

    let tip = match detail {
        PresetDetail::Invalid(reason) => reason.clone(),
        _ => holds(status).map_or_else(|| file.name().to_string(), |h| h.tooltip()),
    };

    div()
        .id(SharedString::from(format!("preset-tile-{index}")))
        .relative()
        .w(px(tile_w))
        .flex()
        .flex_col()
        .when(is_drag_source, |el| el.opacity(0.45))
        .when(!enabled, |el| el.opacity(negs_app::theme::DISABLED_OPACITY as f32))
        .tooltip(crate::tooltip::tip(tip, theme))
        .on_hover(cx.listener(move |this, inside: &bool, _w, cx| {
            let now = if *inside { Some(index) } else if this.presets.hovered == Some(index) { None } else { this.presets.hovered };
            if now != this.presets.hovered {
                this.presets.hovered = now;
                cx.notify();
            }
        }))
        .on_drop(cx.listener(move |this, paths: &ExternalPaths, _window, cx| {
            cx.stop_propagation();
            this.presets.drop_active = false;
            let json_paths = filter_json_paths(paths.paths());
            if !json_paths.is_empty() {
                this.model.import_presets(json_paths, Some(index));
                let _ = this.model.pump_previews();
            }
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if this.presets.is_renaming() {
                    this.presets.commit_rename(&mut this.model, window, cx);
                    return;
                }
                this.presets.selected_index = Some(index);
                if this.model.can_change_presets() {
                    this.presets.press = Some((index, event.position));
                }
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _window, cx| {
            if let Some(drag) = this.presets.drag.as_mut() {
                // Where it's held: the place it would land in.
                if drag.over != position {
                    drag.over = position;
                    cx.notify();
                }
                return;
            }
            if let Some((from, start)) = this.presets.press {
                let dx = f32::from(event.position.x - start.x).abs();
                let dy = f32::from(event.position.y - start.y).abs();
                if dx >= DRAG_THRESHOLD_PX || dy >= DRAG_THRESHOLD_PX {
                    this.presets.drag = Some(DragReorder { from, over: position });
                    cx.notify();
                }
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, _event: &MouseUpEvent, _window, cx| {
                cx.stop_propagation();
                // A click is a press and a release on the tile: the name
                // field takes its presses, so clicking in it doesn't apply.
                let pressed = this.presets.press.take().is_some_and(|(from, _)| from == index);
                if let Some(drag) = this.presets.drag.take() {
                    if drag.from != drag.over {
                        let reordered = reorder_presets(&this.model.presets, drag.from, drag.over);
                        this.model.move_presets(reordered);
                    }
                    cx.notify();
                    return;
                }
                if pressed && is_valid && this.model.can_change_presets() {
                    this.model.apply_preset(&file_click);
                    cx.notify();
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                cx.stop_propagation();
                this.presets.selected_index = Some(index);
                let valid = matches!(this.model.preset_status.get(&file_ctx), Some(PresetStatus::Valid { .. }));
                this.open_preset_menu(file_ctx.clone(), valid, event.position, cx);
            }),
        )
        .when_some(thumb_well, |el, well| el.child(well))
        // Over the picture, under the words (Light Table's highlighter
        // multiplies in SwiftUI: the name stays dark on it).
        .when_some(ring, |el, ring| el.child(ring))
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .when(show_previews, |el| el.pt(px(6.0)))
                .child(name_block)
                .child(detail_block),
        )
}

/// No presets (`PresetsEmpty`): what they are and how to make some, and
/// Import Presets….
fn render_empty_state(
    theme: &GpuiTheme,
    enabled: bool,
    cx: &mut Context<NegsApp>,
) -> impl IntoElement {
    let (title_font, title_size) = theme.serif_spec(21.0, 500.0, false);
    let (body_font, body_size) = theme.serif_spec(14.0, 400.0, true);
    let (new_font, _) = theme.serif_spec(14.0, 400.0, false);
    let shortcut = if cfg!(target_os = "macos") { "⇧⌘O" } else { "Ctrl+Shift+O" };
    div()
        .flex_1()
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .pl(px(44.0))
        .pr(px(44.0))
        .pb(px(40.0))
        .gap(px(10.0))
        .child(
            div()
                .font(title_font)
                .text_size(px(title_size))
                .text_color(theme.paper)
                .child("No presets yet"),
        )
        .child(
            // Italic but for "New", the word of the button it names.
            div()
                .w_full()
                .font(body_font)
                .text_size(px(body_size))
                // Measured on SwiftUI: 17.5 apart (its lineSpacing doesn't add here).
                .line_height(px(body_size * 1.25))
                .text_color(theme.dim)
                .text_center()
                .child(gpui::StyledText::new(PRESETS_EMPTY_TEXT).with_highlights([(
                    PRESETS_EMPTY_NEW,
                    gpui::HighlightStyle { color: Some(theme.label), font_style: Some(new_font.style), font_weight: Some(new_font.weight), ..Default::default() },
                )])),
        )
        .child(div().mt(px(6.0)).child(crate::widgets::controls::render_outlined_button(
            "presets-empty-import",
            "Import Presets…",
            enabled,
            Some(format!("Import presets ({shortcut})").into()),
            theme,
            cx,
            |_this, window, cx| PresetsState::prompt_import_presets(window, cx),
        )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn stock(id: &str, name: &str, paper: bool) -> Stock {
        Stock {
            id: id.into(),
            name: name.into(),
            paper,
            positive: false,
            bw: false,
            target: String::new(),
            times: vec![],
            grain: Value::Null,
            fotufilm: false,
            manufacturer_data: true,
            negs_built: false,
            cine_print: false,
        }
    }

    #[test]
    fn reorder_presets_moves_forward_backward_and_handles_edges() {
        let list = vec!["a", "b", "c", "d"];
        assert_eq!(reorder_presets(&list, 0, 2), vec!["b", "c", "a", "d"]);
        assert_eq!(reorder_presets(&list, 3, 1), vec!["a", "d", "b", "c"]);
        assert_eq!(reorder_presets(&list, 2, 2), vec!["a", "b", "c", "d"]);
        assert_eq!(reorder_presets(&list, 1, 99), vec!["a", "c", "d", "b"]);
        assert_eq!(reorder_presets(&list, 10, 0), vec!["a", "b", "c", "d"]);
        let empty: Vec<&str> = vec![];
        assert!(reorder_presets(&empty, 0, 0).is_empty());
    }

    #[test]
    fn filter_json_paths_keeps_only_json_case_insensitively() {
        let paths = vec![
            PathBuf::from("/tmp/portra.json"),
            PathBuf::from("/tmp/WARM.JSON"),
            PathBuf::from("/tmp/photo.nef"),
            PathBuf::from("/tmp/notes.txt"),
            PathBuf::from("/tmp/no_ext"),
        ];
        assert_eq!(
            filter_json_paths(&paths),
            vec![
                PathBuf::from("/tmp/portra.json"),
                PathBuf::from("/tmp/WARM.JSON"),
            ]
        );
    }

    #[test]
    fn validate_preset_name_matches_negs_app_rules() {
        assert_eq!(validate_preset_name("Portra 400 Warm"), None);
        assert_eq!(validate_preset_name("  Portra 400  "), None);
        assert!(validate_preset_name("").is_some());
        assert!(validate_preset_name("   ").is_some());
        assert!(validate_preset_name("bad/name").is_some());
        assert!(validate_preset_name("CON").is_some());
        assert!(validate_preset_name(".hidden").is_some());
        assert!(validate_preset_name("trailing.").is_some());
    }

    #[test]
    fn format_preset_detail_covers_printed_scan_invalid_and_checking() {
        let stocks = vec![
            stock("portra400", "Kodak Portra 400", false),
            stock("endura", "Kodak Endura", true),
            stock("velvia50", "Fujichrome Velvia 50", false),
        ];

        let printed = PresetStatus::Valid {
            film: "portra400".into(),
            paper: "endura".into(),
            scan: false,
            prep: false,
            includes: None,
            border: None,
            takes: vec![],
            text: "{}".into(),
            white_balance: Value::Null,
        };
        assert_eq!(
            format_preset_detail(Some(&printed), &stocks),
            PresetDetail::Valid {
                film: "Kodak Portra 400".into(),
                paper_lead: "printed on",
                paper_name: "Kodak Endura".into(),
            }
        );

        let scan = PresetStatus::Valid {
            film: "velvia50".into(),
            paper: "endura".into(),
            scan: true,
            prep: false,
            includes: None,
            border: None,
            takes: vec![],
            text: "{}".into(),
            white_balance: Value::Null,
        };
        assert_eq!(
            format_preset_detail(Some(&scan), &stocks),
            PresetDetail::Valid {
                film: "Fujichrome Velvia 50".into(),
                paper_lead: "not printed · film scan",
                paper_name: String::new(),
            }
        );

        let invalid = PresetStatus::Invalid("Corrupt JSON".into());
        assert_eq!(
            format_preset_detail(Some(&invalid), &stocks),
            PresetDetail::Invalid("Corrupt JSON".into())
        );

        assert_eq!(
            format_preset_detail(Some(&PresetStatus::Checking), &stocks),
            PresetDetail::Checking
        );
        assert_eq!(format_preset_detail(None, &stocks), PresetDetail::Checking);
    }

    #[test]
    fn a_partial_preset_s_tile_says_what_it_holds_and_keeps() {
        let stocks = vec![stock("portra400", "Kodak Portra 400", false)];
        let status = |includes: Value| PresetStatus::Valid {
            film: "portra400".into(),
            paper: "endura".into(),
            scan: false,
            prep: includes["prep"].is_object(),
            includes: Some(includes),
            border: None,
            takes: vec![],
            text: "{}".into(),
            white_balance: Value::Null,
        };
        let lines = |status: &PresetStatus| match format_preset_detail(Some(status), &stocks) {
            PresetDetail::Valid { film, paper_lead, .. } => (film, paper_lead),
            _ => unreachable!(),
        };
        let grain = status(serde_json::json!({"film": false, "paper": false, "lab": {"only": ["film_render.grain.amount"]}}));
        assert_eq!(lines(&grain), ("Grain only".into(), "keeps the photo’s film"));
        assert_eq!(tile_tag(Some(&grain)), None);
        let film = status(serde_json::json!({"film": true, "paper": false, "prep": {"except": []}, "border": {"enabled": true}}));
        assert_eq!(lines(&film), ("Kodak Portra 400".into(), "keeps the photo’s paper"));
        assert_eq!(tile_tag(Some(&film)).as_deref(), Some("Prep · Border"));
    }

    #[test]
    fn a_tile_picture_wears_its_border() {
        let photo = vec![128; 300 * 200 * 4];
        let finish = |border: BorderSettings| thumb_compose::Finish { rotation: 0, flip: false, vignette: Default::default(), border: Some(border), film: String::new(), data: Some(".".into()) };
        let mat = BorderSettings { enabled: true, color: negs_app::border::BorderColor([255, 0, 0]), ..Default::default() };
        let (picture, whole) = bordered_thumbnail(&photo, 300, 200, &finish(mat)).unwrap();
        // 3 % of the long edge round the 3:2 photograph, which fills the tile.
        assert_eq!((picture.dimensions(), whole), ((318, 218), false));
        assert_eq!(picture.get_pixel(0, 0).0, [255, 0, 0, 255]);
        // A portrait is cut to the tile's shape first, so the mat frames the tile.
        let (picture, _) = bordered_thumbnail(&vec![128; 200 * 300 * 4], 200, 300, &finish(mat)).unwrap();
        assert!(picture.width() > picture.height());
        // Extended for Instagram, all of it shows.
        let instagram = BorderSettings { instagram: true, ..mat };
        assert!(bordered_thumbnail(&photo, 300, 200, &finish(instagram)).unwrap().1);
    }

    #[test]
    fn inline_rename_editing_is_utf8_safe() {
        let file = PresetFile {
            path: PathBuf::from("/tmp/Café.json"),
            size: 10,
            modified: std::time::SystemTime::UNIX_EPOCH,
        };
        let mut edit = InlineRename::new(file);
        assert!(edit.select_all);
        assert_eq!(edit.draft, "Café");

        // Typing while select_all replaces entire draft.
        edit.insert_str("Gold");
        assert!(!edit.select_all);
        assert_eq!(edit.draft, "Gold");
        assert_eq!(edit.cursor, 4);

        edit.move_left();
        edit.insert_str(" 200 ");
        assert_eq!(edit.draft, "Gol 200 d");

        edit.move_end();
        edit.backspace();
        assert_eq!(edit.draft, "Gol 200 ");
        assert!(edit.error.is_none()); // trimmed "Gol 200" is valid!

        edit.insert_str("/bad");
        assert!(edit.error.is_some());
    }

    #[test]
    fn footer_hint_changes_on_drop_active() {
        assert_ne!(footer_hint(false), footer_hint(true));
        assert!(footer_hint(true).contains("drop"));
        assert_eq!(&PRESETS_EMPTY_TEXT[PRESETS_EMPTY_NEW], "New");
    }
}
