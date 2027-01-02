//! The library glue: the open photograph's folder as a `negs_library::Library`
//! (its photographs, ratings, flags and per-photograph edits in `.negs`
//! sidecars), driven from the editor as `EditorModel`'s library half does
//! on the Mac. The library crate does the files; this decides when, and
//! keeps the editor in step: the open photograph's edits go to its sidecar a
//! second after the last change, on leaving it and at quit; the library's
//! undo steps share the editor's undo stack; another app's changes show when
//! the folder changes or the window is activated.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use negs_library::{selection, Config, EditGroup, Filter, Flag, Item, Library, Note, Order, Outcome, Selection};

use super::library_map::{self as map, LibraryKey, Step};
use super::{Model, dirty, file_name};
use crate::session::{EditorSession, same_path};
use crate::host;

/// A folder without photographs, chosen in the folder panel: the grid shows
/// it, empty, while the photograph and library behind stay open. Nothing of
/// theirs is shown or acted on meanwhile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Browsing {
    pub folder: PathBuf,
    /// The folders it holds.
    pub folders: usize,
}

/// The open folder's library, and what the editor keeps about it.
pub struct Shelf {
    pub library: Option<Library>,
    /// The strip's selection: what Paste Edits, Reset Edits and Duplicate act on.
    pub selection: Selection,
    watch: Option<crate::platform::FolderWatch>,
    /// Counts libraries, so a watcher's late news for an old folder is dropped.
    generation: u64,
    /// The library (its generation) whose photographs' dates are being read.
    dating: Option<u64>,
    /// The item `open_item` asked for, which `open_restoring` opens.
    opening: Option<Item>,
    /// A photograph opened before the catalog: the library opens it when the
    /// catalog arrives, as the Mac's `readoptSidecarEdits` does.
    pending: bool,
    /// Whether `pending` came from restoring the previous session at launch.
    pending_restore: bool,
    /// The edits a session from before the library kept, for `pending`.
    legacy: Option<crate::state::EditState>,
    /// The open item whose edits the editor couldn't show: never synced.
    blocked: Option<Item>,
    /// The newest defaults table's film and paper, read once.
    table_stocks: std::cell::OnceCell<(String, String)>,
    save_due: Option<Instant>,
    save_timer: bool,
    /// The note in the status line ("★★★", "Edits Pasted"), and its serial.
    pub note: Option<(Note, u64)>,
    serial: u64,
    /// Off in the Windows test suite, whose photographs are scratch files.
    pub enabled: bool,
    /// The grid shows: ratings, flags and edits act on its selection.
    pub in_grid: bool,
    /// While a context menu's command runs: the photographs it was opened
    /// on (`Model::acting_on`), which every command's targets become.
    acting_on: Option<Vec<Item>>,
    /// The empty folder the grid shows instead of the library's.
    browsing: Option<Browsing>,
    /// Moves and copies to other folders (`model/transfer.rs`).
    pub transfers: super::transfer::Transfers,
}

impl Default for Shelf {
    fn default() -> Self {
        Self {
            library: None,
            selection: Selection::default(),
            watch: None,
            generation: 0,
            dating: None,
            opening: None,
            pending: false,
            pending_restore: false,
            legacy: None,
            blocked: None,
            table_stocks: std::cell::OnceCell::new(),
            save_due: None,
            save_timer: false,
            note: None,
            serial: 0,
            enabled: !cfg!(test),
            in_grid: false,
            acting_on: None,
            browsing: None,
            transfers: Default::default(),
        }
    }
}

/// The edits of a photograph left alone a second are saved.
const SAVE_DELAY: Duration = Duration::from_secs(1);

impl Model {
    // MARK: What the strip and menus show

    /// The library's open item: the photograph on screen, or its duplicate.
    pub fn library_item(&self) -> Option<Item> {
        self.shelf.library.as_ref()?.open_item().cloned()
    }

    /// The open photograph's edits can't be shown here (from a newer Mac):
    /// it shows the defaults, never filed under its stored look.
    pub(super) fn library_blocked(&self) -> bool {
        self.shelf.blocked.is_some() && self.shelf.blocked == self.library_item()
    }

    pub fn browsed(&self) -> Option<&Browsing> {
        self.shelf.browsing.as_ref()
    }

    pub fn browsing(&self) -> bool {
        self.shelf.browsing.is_some()
    }

    /// Shows `folder`, which has no photographs, in the grid.
    pub fn browse(&mut self, folder: PathBuf, folders: usize) {
        if self.cropping() {
            return;
        }
        self.end_tray(true);
        self.library_save();
        self.shelf.browsing = Some(Browsing { folder, folders });
        self.shelf.selection = Selection::default();
        self.mark(dirty::STRIP | dirty::CHROME | dirty::STATUS);
    }

    /// Back to the library's photographs, the open one selected.
    pub fn stop_browsing(&mut self) {
        if self.shelf.browsing.take().is_none() {
            return;
        }
        if let Some(open) = self.library_item() {
            self.shelf.selection.select(&open);
        }
        self.mark(dirty::STRIP | dirty::CHROME | dirty::STATUS);
    }

    /// What the strip and the grid list: the filter's photographs, and the
    /// current one always: the open one in the edit view, the grid's
    /// current one in the grid (`shownPhotos`).
    pub fn shown_items(&self) -> Vec<Item> {
        let Some(library) = &self.shelf.library else { return vec![] };
        if self.browsing() {
            return vec![];
        }
        library.shown(if self.shelf.in_grid { self.shelf.selection.current() } else { library.open_item() })
    }

    /// The selected items that are currently shown, in library order, without
    /// cloning all `shown_items()` when the selection is small.
    pub fn ordered_selection(&self) -> Vec<Item> {
        let Some(library) = &self.shelf.library else { return vec![] };
        let selected = self.shelf.selection.selected();
        if selected.is_empty() || self.browsing() {
            return vec![];
        }
        let current = if self.shelf.in_grid { self.shelf.selection.current() } else { library.open_item() };
        if selected.len().saturating_mul(4) <= library.item_count() {
            let mut ordered: Vec<((usize, usize), &Item)> = selected
                .iter()
                .filter(|item| library.is_shown(item, current))
                .filter_map(|item| library.item_order_key(item).map(|k| (k, item)))
                .collect();
            ordered.sort_unstable_by_key(|(k, _)| *k);
            return ordered.into_iter().map(|(_, item)| item.clone()).collect();
        }
        self.shelf.selection.ordered(&self.shown_items())
    }

    pub fn library_filter(&self) -> Filter {
        self.shelf.library.as_ref().map(|l| l.filter().clone()).unwrap_or_else(|| self.prefs.library.filter())
    }

    /// Rating and flag commands act on the grid's selection in the grid, else
    /// the open photograph only: a forgotten strip selection never rates twenty
    /// photographs (`ratingTargets`).
    pub fn rating_targets(&self) -> Vec<Item> {
        if let Some(targets) = &self.shelf.acting_on {
            return targets.clone();
        }
        if self.shelf.in_grid {
            return self.ordered_selection();
        }
        self.library_item().into_iter().collect()
    }

    /// Paste Edits, Paste from Previous, Reset Edits and Duplicate act on the
    /// selection in the grid, or in the film strip while it shows; else the
    /// open photograph (`editTargets`).
    pub fn edit_targets(&self) -> Vec<Item> {
        if let Some(targets) = &self.shelf.acting_on {
            return targets.clone();
        }
        if self.shelf.in_grid {
            return self.ordered_selection();
        }
        let Some(open) = self.library_item() else { return vec![] };
        if !self.prefs.filmstrip_visible || self.shelf.selection.selected().is_empty() {
            return vec![open];
        }
        let targets = self.ordered_selection();
        if targets.is_empty() { vec![open] } else { targets }
    }

    /// What Copy Edits copies: the grid's current photograph, or the open one
    /// (`copySource`).
    pub fn copy_source(&self) -> Option<Item> {
        if self.browsing() {
            return None;
        }
        if self.shelf.in_grid { self.shelf.selection.current().cloned() } else { self.library_item() }
    }

    pub fn can_copy_edits(&self) -> bool {
        self.can_change_library() && self.copy_source().is_some()
    }

    /// What a context menu opened on `item` acts on: the selection when the
    /// item is in it, else the item alone; the selection stays as it was
    /// (`contextTargets`).
    pub fn context_targets(&self, item: &Item) -> Vec<Item> {
        if self.shelf.selection.contains(item) {
            let targets = self.ordered_selection();
            if !targets.is_empty() {
                return targets;
            }
        }
        vec![item.clone()]
    }

    /// A context menu's command acting on other photographs than the open
    /// one alone: Export is then a batch.
    pub fn acting_on_others(&self) -> bool {
        self.shelf.acting_on.as_ref().is_some_and(|t| self.library_item().is_none_or(|open| t.as_slice() != [open]))
    }

    /// Sets (None: clears) what every command's targets are, around a
    /// context menu's command (`acting_on`).
    pub fn set_acting_on(&mut self, targets: Option<Vec<Item>>) {
        self.shelf.acting_on = targets;
    }

    /// Runs `f` with every command's targets (rating, edits, export,
    /// Lightroom, delete) being `targets`: a context menu's command.
    pub fn acting_on<R>(&mut self, targets: Vec<Item>, f: impl FnOnce(&mut Self) -> R) -> R {
        let before = self.shelf.acting_on.replace(targets);
        let out = f(self);
        self.shelf.acting_on = before;
        out
    }

    /// Library commands wait for the library, and for a crop to be done.
    pub fn can_change_library(&self) -> bool {
        self.shelf.library.is_some() && self.library_item().is_some() && !self.cropping() && self.ready && !self.moving() && !self.browsing()
    }

    // MARK: Opening

    /// Opens a photograph or one of its duplicates.
    pub fn open_item(&mut self, item: Item) {
        let photo = item.photo.clone();
        if self.leaving(&photo) {
            return;
        }
        self.shelf.opening = Some(item);
        self.open(&photo);
    }

    /// A folder opens on its first photograph in the strip's order (Mac
    /// `open(_:)` with a folder); true if it opened it. Says so when the
    /// folder has none Negs can open.
    pub fn open_folder(&mut self, folder: &Path) -> bool {
        let pairing = !self.prefs.library.separate_camera_jpegs;
        let first = negs_library::folder::listing(folder, pairing).ok().and_then(|l| l.photos.into_iter().next()).map(|f| f.path);
        let Some(first) = first else {
            self.error = Some(format!("“{}” has no photographs Negs can open.", file_name(folder)));
            self.mark(dirty::ERROR | dirty::CHROME);
            return false;
        };
        self.open(&first);
        self.source.as_deref().is_some_and(|s| same_path(s, &first))
    }

    /// `open_restoring`'s first step: the photograph's folder becomes the
    /// library and the photograph opens in it, saving the one before. Gives
    /// the file to open (a camera JPEG's RAW opens in its place) and the
    /// session to restore it with: the edits its sidecar keeps.
    pub(super) fn library_opening(&mut self, path: &Path, session: Option<EditorSession>) -> (PathBuf, Option<EditorSession>) {
        let wanted = self.shelf.opening.take().filter(|i| same_path(&i.photo, path));
        self.shelf.browsing = None;
        if !self.shelf.enabled {
            return (path.to_path_buf(), session);
        }
        if !self.has_catalog() || self.paths.is_none() {
            // Opened with the defaults; its edits come with the catalog. A
            // session from before the library is kept to hand on then.
            self.shelf.pending = true;
            self.shelf.pending_restore = session.is_some();
            self.shelf.legacy = session.as_ref().filter(|s| !s.library && same_path(&s.source, path)).map(|s| s.state.clone());
            return (path.to_path_buf(), session);
        }
        self.shelf.pending = false;
        self.shelf.pending_restore = false;
        self.shelf.legacy = None;
        let Some(folder) = path.parent().map(Path::to_path_buf) else { return (path.to_path_buf(), session) };
        if !self.library_for(&folder, session.is_some()) {
            return (path.to_path_buf(), session);
        }
        // The photograph before is saved, saying if it can't be.
        self.library_save();
        let library = self.shelf.library.as_mut().expect("library");
        // The listing's spelling of it; a camera JPEG goes with its RAW.
        let mut photo = library.files().iter().find(|f| same_path(&f.path, path)).map(|f| f.path.clone()).unwrap_or_else(|| path.to_path_buf());
        if !library.files().iter().any(|f| f.path == photo) {
            if let Some(raw) = library.files().iter().find(|f| library.companion(&f.path).is_some_and(|c| same_path(c, path))) {
                photo = raw.path.clone();
            }
        }
        let item = match wanted {
            Some(item) if item.variant.is_some() => Item::duplicate(&photo, item.variant.unwrap_or_default()),
            _ => Item::photo(&photo),
        };
        let opened = library.open(&item);
        let limit = self.prefs.limits_preview();
        self.shelf.blocked = None;
        let mut state = match map::from_library(&opened.state, limit) {
            Ok(state) => state,
            Err(error) => {
                // A crop or border this Negs can't read (from a newer Mac):
                // shown with the defaults, and its edits never written over.
                self.shelf.blocked = Some(item.clone());
                self.error = Some(format!("“{}” has edits this version of Negs can’t show ({error}). They are left as they are.", item.file_name()));
                self.mark(dirty::ERROR | dirty::STRIP);
                return (photo, None);
            }
        };
        if let Some(problem) = opened.problem.clone() {
            self.error = Some(problem);
            self.mark(dirty::ERROR);
        }
        // A session from before the library kept the edits itself: they come
        // to a photograph whose sidecar has none, and are saved there.
        // Never over a sidecar the library couldn't read.
        let legacy = session.as_ref().filter(|s| !s.library && same_path(&s.source, path)).map(|s| s.state.clone());
        if let Some(mut legacy) = legacy.filter(|_| opened.problem.is_none()) {
            legacy.limit_preview = state.limit_preview;
            let library = self.shelf.library.as_mut().expect("library");
            if !library.open_edited() && legacy != state {
                library.edit(map::to_library(&legacy));
                state = legacy;
                self.library_edited();
            }
        }
        if !self.shelf.selection.contains(&item) {
            self.shelf.selection.select(&item);
        }
        self.mark(dirty::STRIP);
        let restored = EditorSession {
            schema: EditorSession::SCHEMA,
            source: photo.clone(),
            state,
            inspector_visible: session.as_ref().map_or(self.inspector_visible, |s| s.inspector_visible),
            fit_image: session.as_ref().map_or(true, |s| s.fit_image),
            library: true,
        };
        (photo, Some(restored))
    }

    /// Makes `folder` the library's, closing the last one. False if it can't
    /// be (the defaults tables are missing): the photograph opens without.
    /// Only restoring the previous session keeps its filter; opening a new
    /// folder starts showing all photographs (issue #70).
    fn library_for(&mut self, folder: &Path, keep_filter: bool) -> bool {
        if self.shelf.library.as_ref().is_some_and(|l| l.folder() == folder) {
            return true;
        }
        self.library_close();
        let Some(paths) = self.paths.clone() else { return false };
        let config = Config {
            data: paths.data.clone(),
            app: env!("CARGO_PKG_VERSION").into(),
            bin: Box::new(super::recycle_bin::RecycleBin),
            // Settings › Show camera JPEGs separately and Save ratings and
            // edits next to photos.
            pairing: !self.prefs.library.separate_camera_jpegs,
            sidecars: self.prefs.library.sidecars(),
            id_seed: None,
        };
        let mut library = match Library::new(folder, config) {
            Ok(library) => library,
            Err(error) => {
                self.error = Some(error);
                self.mark(dirty::ERROR);
                return false;
            }
        };
        if keep_filter {
            library.set_filter(self.prefs.library.filter());
        } else if self.prefs.library.library_filter.take().is_some() {
            self.prefs.save();
        }
        library.set_order(self.prefs.library.order());
        library.set_defaults(self.library_defaults(&library));
        self.shelf.library = Some(library);
        self.load_saved_developer_catalogs();
        self.read_lens_names();
        self.shelf.selection = Selection::default();
        self.shelf.generation += 1;
        // The last folder's library steps went with it.
        self.undo.undo.retain(|(s, _)| !s.is_library());
        self.undo.redo.retain(|(s, _)| !s.is_library());
        let generation = self.shelf.generation;
        self.shelf.watch = crate::platform::FolderWatch::start(folder, move || {
            host::post(move |model: &mut Model| {
                if model.shelf.generation == generation {
                    model.library_refresh();
                }
            });
        })
        .ok();
        self.read_dates();
        self.mark(dirty::STRIP | dirty::CHROME);
        true
    }

    /// Batch names, sheet captions and cache keys also need the catalogs
    /// of saved edits that have never been opened in this session.
    fn load_saved_developer_catalogs(&mut self) {
        let Some(library) = &self.shelf.library else { return };
        let pending: Vec<_> = self.plugins.installed().iter().filter(|plugin| {
            let id = plugin.id();
            self.plugins.catalog(id).is_none() && !self.plugins.catalog_loading(id)
                && self.plugins.catalog_error(id).is_none()
                && library.stored_developers().any(|(item, saved)| saved == id && plugin.supports_path(&item.photo))
        }).map(|plugin| plugin.id().to_owned()).collect();
        for id in pending {
            self.ensure_plugin_catalog(&id);
        }
    }

    /// What the library measures edits from: the catalog's defaults, films
    /// and papers, and Settings › New photographs.
    pub(super) fn library_defaults(&self, library: &Library) -> negs_library::EditDefaults {
        let library_prefs = &self.prefs.library;
        let base = negs_library::EditDefaults {
            table_film: library.defaults().table_film.clone(),
            table_paper: library.defaults().table_paper.clone(),
            ..library.defaults().clone()
        };
        let defaults = map::edit_defaults(
            &base,
            &self.defaults,
            &self.nullable_paths,
            &self.stocks,
            (library_prefs.new_photo_film.as_deref(), library_prefs.new_photo_paper.as_deref()),
            library_prefs.new_photos_without_film,
            self.prefs.match_new_photos,
        );
        negs_library::EditDefaults { lenses: super::lens::for_library(&self.prefs.lenses), ..defaults }
    }

    /// The catalog changed (it arrived, or the helper's differed from the
    /// cached one): the library measures from it, and the open photograph
    /// shows its saved edits under it, or opens in the library now.
    pub(super) fn library_catalog_changed(&mut self) {
        if !self.shelf.enabled || !self.has_catalog() {
            return;
        }
        if self.shelf.pending {
            self.shelf.pending = false;
            let restoring = std::mem::take(&mut self.shelf.pending_restore);
            let Some(source) = self.source.clone() else { return };
            let Some(folder) = source.parent().map(Path::to_path_buf) else { return };
            if !self.library_for(&folder, restoring) {
                return;
            }
        }
        let Some(library) = &self.shelf.library else { return };
        let defaults = self.library_defaults(library);
        let library = self.shelf.library.as_mut().expect("library");
        library.set_defaults(defaults);
        let item = match (library.open_item().cloned(), &self.source) {
            (Some(item), _) => item,
            (None, Some(source)) => Item::photo(library.files().iter().find(|f| same_path(&f.path, source)).map_or(source.clone(), |f| f.path.clone())),
            (None, None) => return,
        };
        let opened = library.open(&item);
        if let Some(problem) = opened.problem.clone() {
            self.error = Some(problem);
            self.mark(dirty::ERROR);
        }
        // A session from before the library: its edits go to a sidecar without any.
        if let Some(legacy) = self.shelf.legacy.take().filter(|_| opened.problem.is_none()) {
            let library = self.shelf.library.as_mut().expect("library");
            if !library.open_edited() && map::from_library(&opened.state, legacy.limit_preview).ok() != Some(legacy.clone()) {
                library.edit(map::to_library(&legacy));
            }
        }
        if !self.shelf.selection.contains(&item) {
            self.shelf.selection.select(&item);
        }
        // Opened as saved (the Mac's `adoptEdits`): a negative keeps its
        // stored base, balance and crop, never found again over them.
        self.negative.opening = true;
        self.show_library_state();
        self.negative.opening = false;
        if self.shelf.library.as_ref().is_some_and(Library::unsaved) {
            self.library_edited();
        }
        self.mark(dirty::STRIP);
    }

    /// The library replaced the open photograph's edits (Paste, Reset, Undo,
    /// another app's): the editor shows them, without its own history.
    fn show_library_state(&mut self) {
        let Some(edits) = self.shelf.library.as_ref().and_then(|l| l.state()).cloned() else { return };
        let Ok(next) = map::from_library(&edits, self.prefs.limits_preview()) else { return };
        self.cancel_brightness_match();
        self.brightness_failure = None;
        self.custom_film_format = false;
        self.replace_state(next);
        self.compare_lens_with_remembered();
        map::drop_editor_steps(&mut self.undo.undo);
        map::drop_editor_steps(&mut self.undo.redo);
        self.mark(dirty::CHROME | dirty::STRUCTURE | dirty::INSPECTOR);
    }

    // MARK: Saving the open photograph's edits

    /// The library has what the editor shows now, a crop being drawn included.
    pub(super) fn library_sync(&mut self) {
        let Some(library) = self.shelf.library.as_mut() else { return };
        let Some(open) = library.open_item() else { return };
        if !self.source.as_ref().is_some_and(|s| *s == open.photo) {
            return;
        }
        // Edits this editor can't show are never replaced by what it shows.
        if self.shelf.blocked.as_ref() == Some(open) {
            return;
        }
        // While the tray is open the stocks tried aren't edits yet: the
        // sidecar keeps the edit from before it until one is kept (`end_tray`).
        // So are the lenses tried.
        let before = self.previews.tray.as_ref().map(|t| &t.before).or(self.lens.list.as_ref().map(|l| &l.before));
        let mut state = before.unwrap_or(&self.state).clone();
        if let Some(session) = &self.crop_session {
            session.put(&mut state);
        }
        library.edit(map::to_library(&state));
    }

    /// An edit: saved a second after the last one.
    pub(super) fn library_edited(&mut self) {
        if self.shelf.library.as_ref().and_then(Library::open_item).is_none() {
            return;
        }
        self.shelf.save_due = Some(Instant::now() + SAVE_DELAY);
        if !self.shelf.save_timer {
            self.shelf.save_timer = true;
            host::after(SAVE_DELAY, |model: &mut Model| model.library_save_tick());
        }
    }

    fn library_save_tick(&mut self) {
        self.shelf.save_timer = false;
        let Some(due) = self.shelf.save_due else { return };
        let now = Instant::now();
        if due > now {
            self.shelf.save_timer = true;
            host::after(due - now, |model: &mut Model| model.library_save_tick());
            return;
        }
        self.library_save();
    }

    /// At quit: writes the open photograph's edits, saying why it couldn't.
    pub fn library_save_now(&mut self) -> Result<(), String> {
        self.shelf.save_due = None;
        self.library_sync();
        match self.shelf.library.as_mut() {
            Some(library) => library.save().map_err(|e| format!("Negs stayed open: the edits couldn’t be saved. {e}")),
            None => Ok(()),
        }
    }

    /// Writes the open photograph's edits now, if they changed.
    pub fn library_save(&mut self) {
        self.shelf.save_due = None;
        self.library_sync();
        let Some(library) = self.shelf.library.as_mut() else { return };
        let before = library.open_item().map(|i| (library.summary(i).edited, library.look(i).map(str::to_owned)));
        if let Err(error) = library.save() {
            self.error = Some(error);
            self.mark(dirty::ERROR);
        }
        let library = self.shelf.library.as_ref().expect("library");
        if library.open_item().map(|i| (library.summary(i).edited, library.look(i).map(str::to_owned))) != before {
            self.mark(dirty::STRIP);
        }
    }

    /// Saves and closes the library before another folder's.
    pub fn library_close(&mut self) {
        self.library_close_saying(true);
    }

    /// At quit: a sidecar that can't be written is left unsaid.
    pub fn library_close_quietly(&mut self) {
        self.library_close_saying(false);
    }

    fn library_close_saying(&mut self, say: bool) {
        self.library_sync();
        self.shelf.save_due = None;
        self.shelf.watch = None;
        if let Some(mut library) = self.shelf.library.take() {
            if let Err(error) = library.close() {
                if say && !self.closing {
                    self.error = Some(error);
                    self.mark(dirty::ERROR);
                }
            }
        }
    }

    // MARK: Other apps' changes

    /// The folder changed, or the window was activated: the library lists it
    /// again and reads what other apps (another Mac over a share) wrote.
    pub fn library_refresh(&mut self) {
        if self.shelf.library.is_none() || self.closing {
            return;
        }
        self.library_sync();
        let interacting = self.interacting() || self.cropping();
        let library = self.shelf.library.as_mut().expect("library");
        let (_, outcome) = library.refresh(interacting);
        self.load_saved_developer_catalogs();
        self.read_dates();
        self.read_lens_names();
        self.library_outcome(outcome, None);
        self.prune_selection();
        self.mark(dirty::STRIP);
    }

    /// Settings › RAW + JPEG › Show camera JPEGs separately: the folder is
    /// listed again, a RAW and its camera JPEG as one photograph or two.
    pub fn set_separate_camera_jpegs(&mut self, on: bool) {
        if self.prefs.library.separate_camera_jpegs == on {
            return;
        }
        self.prefs.library.separate_camera_jpegs = on;
        self.prefs.save();
        if let Some(library) = self.shelf.library.as_mut() {
            library.set_pairing(!on);
            self.read_dates();
            self.prune_selection();
            self.mark(dirty::STRIP | dirty::CHROME);
        }
    }

    /// Settings › Edits › Save ratings and edits next to photos. Off, nothing
    /// is remembered per photograph (an edit waiting to be saved isn't) and
    /// sidecars already there are left alone; every photograph's thumbnail
    /// shows it as new. On, they're read again (`sidecarsEnabled`).
    pub fn set_sidecars(&mut self, on: bool) {
        if self.prefs.library.sidecars() == on {
            return;
        }
        self.prefs.library.sidecars = Some(on);
        self.prefs.save();
        self.shelf.save_due = None;
        if let Some(library) = self.shelf.library.as_mut() {
            library.set_sidecars(on);
            self.load_saved_developer_catalogs();
            self.mark(dirty::STRIP | dirty::CHROME);
        }
    }

    fn prune_selection(&mut self) {
        let shown: HashSet<Item> = self.shown_items().into_iter().collect();
        self.shelf.selection.prune(&shown);
    }

    /// Shows what a library action did: its note, an error, the open
    /// photograph's new edits, or another photograph where it went.
    /// `next` is where the edit view goes if the open one is gone.
    fn library_outcome(&mut self, outcome: Outcome, next: Option<Item>) {
        if let Some(note) = outcome.note {
            self.show_note(note);
        }
        if let Some(error) = outcome.error {
            self.error = Some(error);
            self.mark(dirty::ERROR);
        }
        if outcome.open_changed {
            self.show_library_state();
        }
        if !outcome.select.is_empty() {
            self.shelf.selection.select_all_of(&outcome.select);
        }
        if let Some(open) = outcome.open {
            self.open_item(open);
        } else if outcome.open_gone {
            match next {
                Some(next) => self.open_item(next),
                None => self.close_photograph(),
            }
        }
        self.leave_stale_compare();
        self.mark(dirty::STRIP | dirty::CHROME);
    }

    pub(super) fn show_note(&mut self, note: Note) {
        self.shelf.serial += 1;
        let serial = self.shelf.serial;
        let shown = map::note_duration(&note);
        self.shelf.note = Some((note, serial));
        self.mark(dirty::STATUS);
        host::after(shown, move |model: &mut Model| {
            if model.shelf.note.as_ref().is_some_and(|(_, s)| *s == serial) {
                model.shelf.note = None;
                model.mark(dirty::STATUS);
            }
        });
    }

    /// The open photograph went (deleted, or its duplicate) and nothing is
    /// left to show: the empty window, with the library kept for Undo.
    pub(super) fn close_photograph(&mut self) {
        self.cancel_brightness_match();
        self.drop_held("close");
        self.source = None;
        self.image = None;
        self.placeholder = None;
        self.camera_picture = None;
        self.original = None;
        self.original_cache = None;
        self.original_loading = false;
        self.holding_original = false;
        self.shown_frame = None;
        self.histogram = None;
        self.waveform = None;
        self.crop_session = None;
        self.interaction_start = None;
        self.render_failed = false;
        self.develop_error = None;
        self.next_generation();
        self.placeholder_exact = false;
        self.screen_key = None;
        self.develop_hold = None;
        self.late_placeholder = None;
        map::drop_editor_steps(&mut self.undo.undo);
        map::drop_editor_steps(&mut self.undo.redo);
        self.status.clear();
        self.mark(dirty::ALL & !dirty::ERROR);
    }

    // MARK: Library actions, each one undo step

    /// Runs `action` on the library and keeps its undo step in the editor's
    /// stack, with the photograph open before and after it.
    pub(super) fn library_action(&mut self, action: impl FnOnce(&mut Library) -> Outcome, next: Option<Item>) -> bool {
        if !self.can_change_library() {
            return false;
        }
        self.library_save();
        let before = self.library_item();
        let library = self.shelf.library.as_mut().expect("library");
        let (depth, _) = library.undo_depth();
        let outcome = action(library);
        let stepped = library.undo_depth().0 > depth;
        let name = library.undo_name().unwrap_or("Change").to_string();
        if stepped {
            self.undo.undo.push((Step::Library { before: before.clone(), after: before }, name.into()));
            self.undo.redo.clear();
        }
        self.library_outcome(outcome, next);
        self.update_library_step(stepped);
        stepped
    }

    /// The last library step ends where the edit view is now.
    fn update_library_step(&mut self, stepped: bool) {
        if !stepped {
            return;
        }
        let now = self.library_item();
        if let Some((Step::Library { after, .. }, _)) = self.undo.undo.iter_mut().rev().find(|(s, _)| s.is_library()) {
            *after = now;
        }
        self.mark(dirty::CHROME);
    }

    /// A rating or flag key, or its menu item.
    pub fn library_key(&mut self, key: LibraryKey) {
        let targets = self.rating_targets();
        if targets.is_empty() || !self.can_change_library() {
            return;
        }
        let order = self.shown_items();
        let stepped = self.library_action(
            |library| match key {
                LibraryKey::Rate(stars) => library.set_rating(&targets, stars),
                LibraryKey::Raise => library.change_rating(&targets, 1),
                LibraryKey::Lower => library.change_rating(&targets, -1),
                LibraryKey::Pick => library.set_flag(&targets, Some(Flag::Pick)),
                LibraryKey::Reject => library.set_flag(&targets, Some(Flag::Reject)),
                LibraryKey::Unflag => library.set_flag(&targets, None),
            },
            None,
        );
        self.move_on(&targets, &order);
        self.update_library_step(stepped);
    }

    /// After rating or flagging: a photograph the filter now leaves out goes
    /// from the strip and the grid, and the next one shown opens (in the
    /// grid, becomes current), or the one before at the end. Advance After
    /// Rating opens the next one anyway (`moveOn`).
    fn move_on(&mut self, targets: &[Item], order: &[Item]) {
        let Some(library) = &self.shelf.library else { return };
        let filter = library.filter().clone();
        let dropped: HashSet<Item> = if filter.active() { targets.iter().filter(|i| !filter.includes(&library.summary(i))).cloned().collect() } else { HashSet::new() };
        if self.shelf.in_grid {
            if let Some(current) = self.shelf.selection.current().cloned().filter(|c| dropped.contains(c)) {
                // With none left the grid shows that nothing matches.
                match selection::next_after(&current, order, &dropped) {
                    Some(next) => self.shelf.selection.select(&next),
                    None => self.shelf.selection = Default::default(),
                }
                self.mark(dirty::STRIP | dirty::CHROME);
                return;
            }
        } else if let Some(current) = self.library_item() {
            if dropped.contains(&current) {
                // With none left the photograph stays, as the strip's only one.
                if let Some(next) = selection::next_after(&current, order, &dropped) {
                    self.open_item(next);
                }
                return;
            }
        }
        self.prune_selection();
        if self.prefs.library.advance_after_rating {
            self.step_photo(1);
        }
    }

    /// Opens the photograph `by` places along the strip.
    pub fn step_photo(&mut self, by: isize) {
        if self.cropping() {
            return;
        }
        let order = self.shown_items();
        let Some(current) = self.library_item() else { return };
        let Some(index) = order.iter().position(|i| *i == current) else { return };
        let next = index as isize + by;
        if next >= 0 && (next as usize) < order.len() {
            let item = order[next as usize].clone();
            self.shelf.selection.select(&item);
            self.ahead.direction = by.signum();
            self.open_item(item);
        }
    }

    /// Copy Edits, or Copy Edits… with the groups chosen (remembered): of
    /// `from` (the photograph right-clicked, as on the Mac), else the grid's
    /// current photograph or the open one (`copySource`).
    pub fn copy_edits(&mut self, from: Option<Item>, groups: Option<BTreeSet<EditGroup>>) {
        let Some(item) = from.or_else(|| self.copy_source()).filter(|_| self.can_change_library()) else { return };
        if let Some(groups) = &groups {
            self.prefs.library.set_copy_groups(groups);
            self.prefs.save();
        }
        self.library_save();
        let library = self.shelf.library.as_mut().expect("library");
        let outcome = library.copy_edits(&item, groups.unwrap_or_else(EditGroup::standard));
        self.library_outcome(outcome, None);
    }

    pub fn can_paste_edits(&self) -> bool {
        self.can_change_library() && !self.edit_targets().is_empty() && self.shelf.library.as_ref().is_some_and(|l| l.copied().is_some())
    }

    pub fn can_paste_from_previous(&self) -> bool {
        self.can_change_library() && !self.edit_targets().is_empty() && self.shelf.library.as_ref().is_some_and(|l| l.previous_edits().is_some())
    }

    pub fn paste_edits(&mut self) {
        self.paste_development(false);
    }

    pub fn paste_from_previous(&mut self) {
        self.paste_development(true);
    }

    /// Keep a mixed selection safe: a developer copied with Film and Paper
    /// can only be pasted onto files it actually accepts.
    fn paste_development(&mut self, previous: bool) {
        let Some(library) = &self.shelf.library else { return };
        let source = if previous {
            library.previous_edits()
        } else {
            library.copied().filter(|c| c.groups.contains(&EditGroup::FilmAndPaper)).map(|c| &c.state)
        };
        let mut targets = self.edit_targets();
        let count = targets.len();
        if let Some(dev) = source.and_then(|s| s.developer.as_ref()) {
            targets.retain(|item| self.plugins.resolve(&item.photo, &dev.plugin).is_ok());
        }
        let skipped = count - targets.len();
        self.library_action(|library| {
            let mut outcome = if previous { library.paste_from_previous(&targets) } else { library.paste_edits(&targets) };
            if skipped > 0 {
                let note = outcome.note.get_or_insert_with(|| Note { text: "No edits pasted".into(), detail: None, count: 0 });
                note.detail.get_or_insert_with(|| format!("Skipped {skipped} without a compatible developer"));
            }
            outcome
        }, None);
    }

    /// Photo › Reset Edits: as if never edited, crop and rotation included.
    pub fn reset_photo_edits(&mut self) {
        let targets = self.edit_targets();
        self.library_action(|library| library.reset_edits(&targets), None);
    }

    /// Duplicate: the edit view opens the first copy (the library selects them).
    pub fn duplicate_photos(&mut self) {
        let targets = self.edit_targets();
        if self.library_action(|library| library.duplicate(&targets), None) {
            let made = self.shelf.selection.ordered(&self.shown_items());
            if let Some(first) = made.into_iter().find(|i| i.variant.is_some() && !targets.contains(i)) {
                self.open_item(first);
                self.update_library_step(true);
            }
        }
    }

    /// What Delete acts on: the open photograph (or duplicate), as in the
    /// Mac's edit view.
    pub fn delete_targets(&self) -> Vec<Item> {
        self.rating_targets()
    }

    pub fn rejected(&self) -> Vec<Item> {
        self.shelf.library.as_ref().filter(|_| !self.browsing()).map(Library::rejected).unwrap_or_default()
    }

    /// The question before deleting `items`, and whether it must be asked
    /// (always for a volume without a Recycle Bin).
    pub fn delete_question(&self, items: &[Item]) -> Option<(negs_library::DeletePlan, negs_library::Question, bool)> {
        let library = self.shelf.library.as_ref()?;
        let plan = library.delete_plan(items);
        if plan.is_empty() {
            return None;
        }
        let question = library.delete_question(&plan);
        let permanent = library.delete_is_permanent(&plan);
        Some((plan, question, permanent))
    }

    /// Deletes `plan` as one undo step; the edit view goes to the next
    /// photograph, or to the duplicate that takes a deleted one's place.
    pub fn delete_photos(&mut self, plan: negs_library::DeletePlan) {
        let order = self.shown_items();
        let mut gone: HashSet<Item> = plan.items.iter().cloned().collect();
        if let Some(library) = &self.shelf.library {
            for file in &plan.files {
                gone.insert(Item::photo(file));
                for id in library.duplicates(file) {
                    gone.insert(Item::duplicate(file, id.as_str()));
                }
            }
        }
        // The next one shown, else the next in the folder (the filter hides the rest).
        let everything = self.shelf.library.as_ref().map(Library::items).unwrap_or_default();
        let next = self.library_item().and_then(|current| selection::next_after(&current, &order, &gone).or_else(|| selection::next_after(&current, &everything, &gone)));
        // A duplicate that takes its photograph's place is that photograph now.
        let next = next.map(|n| plan.after(&n));
        let renamed = plan.renamed.clone();
        if self.library_action(|library| library.delete(&plan), next) {
            for (from, to) in &renamed {
                self.shelf.selection.rename(from, to);
            }
        }
        self.prune_selection();
    }

    // MARK: Undo

    /// Undoes or redoes the library step on top of the stack. Undone at once,
    /// the files are as they were, and the edit view goes back to the
    /// photograph it was on.
    pub(super) fn library_undo(&mut self, before: Option<Item>, after: Option<Item>, action: std::borrow::Cow<'static, str>, undoing: bool) {
        self.library_save();
        let Some(library) = self.shelf.library.as_mut() else { return };
        let outcome = if undoing { library.undo() } else { library.redo() };
        // Both stacks hold the library's steps in the same order; one the
        // library no longer has goes.
        let Some(outcome) = outcome else { return };
        let step = Step::Library { before: before.clone(), after: after.clone() };
        if undoing { self.undo.redo.push((step, action)) } else { self.undo.undo.push((step, action)) }
        self.library_outcome(outcome, None);
        let (from, to) = if undoing { (after, before) } else { (before, after) };
        let current = self.library_item();
        if current == from && to != current {
            if let Some(to) = to.filter(|i| self.shown_items().contains(i) || i.photo.exists()) {
                self.open_item(to);
            }
        }
        self.prune_selection();
        self.mark(dirty::CHROME | dirty::STRIP);
    }

    // MARK: Filter, order and settings

    pub fn library_order(&self) -> Order {
        self.shelf.library.as_ref().map_or_else(|| self.prefs.library.order(), Library::order)
    }

    /// The strip's and grid's order, kept for every folder.
    pub fn set_library_order(&mut self, order: Order) {
        self.prefs.library.set_order(order);
        self.prefs.save();
        if let Some(library) = self.shelf.library.as_mut() {
            library.set_order(order);
        }
        self.read_dates();
        self.mark(dirty::STRIP | dirty::CHROME);
    }

    /// In an order by date: reads the dates the library lacks on a thread,
    /// then puts the photographs in place at once. Until then they go by
    /// their files' dates.
    fn read_dates(&mut self) {
        let generation = self.shelf.generation;
        let Some(library) = &self.shelf.library else { return };
        if self.shelf.dating == Some(generation) {
            // What came since is asked for when these are in.
            return;
        }
        let files = library.undated();
        if files.is_empty() {
            return;
        }
        let read = std::thread::Builder::new().name("photo-dates".into()).spawn(move || {
            let dates = crate::photo_date::read_all(files);
            host::post(move |model: &mut Model| {
                if model.shelf.generation != generation {
                    return;
                }
                model.shelf.dating = None;
                let Some(library) = model.shelf.library.as_mut() else { return };
                library.set_taken(dates);
                model.read_dates();
                model.mark(dirty::STRIP | dirty::CHROME);
            });
        });
        self.shelf.dating = read.is_ok().then_some(generation);
    }

    pub fn set_library_filter(&mut self, filter: Filter) {
        self.prefs.library.set_filter(&filter);
        self.prefs.save();
        if let Some(library) = self.shelf.library.as_mut() {
            library.set_filter(filter);
        }
        self.filter_changed();
        self.prune_selection();
        self.mark(dirty::STRIP | dirty::CHROME);
    }

    /// In the grid (`filterChanged`): one left empty by a rating finds the
    /// open photograph again once a filter shows it; a filter that leaves
    /// out the current photograph takes it away too: the nearest selected
    /// one still shown becomes current, or else the next one shown (the
    /// one before at the end).
    fn filter_changed(&mut self) {
        let Some(library) = &self.shelf.library else { return };
        if !self.shelf.in_grid || self.browsing() {
            return;
        }
        let filter = library.filter().clone();
        if self.shelf.selection.current().is_none()
            && let Some(open) = library.open_item().cloned()
            && library.shown(None).contains(&open)
        {
            self.shelf.selection.select(&open);
        }
        let Some(current) = self.shelf.selection.current().cloned() else { return };
        if filter.includes(&library.summary(&current)) {
            return;
        }
        let order = library.items();
        let gone: HashSet<Item> = order.iter().filter(|i| !filter.includes(&library.summary(i))).cloned().collect();
        if self.shelf.selection.selected().iter().any(|i| *i != current && !gone.contains(i)) {
            let kept: Vec<Item> = order.iter().filter(|i| !gone.contains(*i) || **i == current).cloned().collect();
            self.shelf.selection.toggle(&current, Some(&kept));
        } else if let Some(next) = selection::next_after(&current, &order, &gone) {
            self.shelf.selection.select(&next);
        } else {
            self.shelf.selection = Default::default();
        }
    }

    pub fn toggle_advance_after_rating(&mut self) {
        self.prefs.library.advance_after_rating = !self.prefs.library.advance_after_rating;
        self.prefs.save();
    }

    // MARK: Settings › New photographs

    /// The film and paper a photograph without edits opens with.
    pub fn new_photo_stocks(&self) -> (String, String) {
        if let Some(library) = &self.shelf.library {
            let d = library.defaults();
            return (d.new_photo_film.clone(), d.new_photo_paper.clone());
        }
        // The newest defaults table's, read once.
        if self.shelf.table_stocks.get().is_none() {
            let table = self.paths.as_ref().and_then(|p| negs_library::DefaultsTable::load(&p.data, negs_library::sidecar::LATEST_DEFAULTS).ok());
            if let Some(table) = table {
                let d = negs_library::EditDefaults::for_table(&table);
                let _ = self.shelf.table_stocks.set((d.table_film, d.table_paper));
            }
        }
        let tabled = self.shelf.table_stocks.get().map_or(("", ""), |(f, p)| (f.as_str(), p.as_str()));
        let chosen = &self.prefs.library;
        map::new_photo_stocks((chosen.new_photo_film.as_deref(), chosen.new_photo_paper.as_deref()), tabled, &self.stocks)
    }

    /// Settings' Film list: the films listed (Settings › Fotufilm films), in
    /// the film menu's groups, the chosen one always among them.
    pub fn new_photo_film_choices(&self) -> Vec<(String, String)> {
        let (film, _) = self.new_photo_stocks();
        let films: Vec<&crate::state::Stock> = self.stocks.iter().filter(|s| !s.paper && (self.lists_film(s) || s.id == film)).collect();
        let papers = self.papers();
        crate::state::film_groups(&films, &papers).into_iter().flat_map(|g| g.stocks).map(|s| (s.id.clone(), s.name.clone())).collect()
    }

    /// Settings' Paper list, in the paper menu's groups.
    pub fn new_photo_paper_choices(&self) -> Vec<(String, String)> {
        let (_, paper) = self.new_photo_stocks();
        let papers: Vec<&crate::state::Stock> =
            self.stocks.iter().filter(|s| s.paper && (crate::state::lists_negs_built(s, self.prefs.show_negs_built_films) || s.id == paper)).collect();
        crate::state::paper_groups(&papers).into_iter().flat_map(|g| g.stocks).map(|s| (s.id.clone(), s.name.clone())).collect()
    }

    /// Whether the new photographs' film is a slide, scanned without a paper.
    pub fn new_photo_film_is_slide(&self) -> bool {
        let (film, _) = self.new_photo_stocks();
        self.stocks.iter().any(|s| !s.paper && s.id == film && s.positive)
    }

    /// Chooses the film new photographs open with; its own paper comes with
    /// it unless the paper lock is closed, as when choosing a photograph's
    /// film (`choose_film`).
    pub fn set_new_photo_film(&mut self, film: &str) {
        let (old_film, old_paper) = self.new_photo_stocks();
        let choice = crate::state::EditState { film: old_film, paper: old_paper, ..Default::default() };
        let chosen = crate::state::choosing(&choice, film, false, self.prefs.keep_paper, &self.stocks);
        self.set_new_photo_stocks(chosen.film, chosen.paper, false);
    }

    pub fn set_new_photo_paper(&mut self, paper: &str) {
        let (film, _) = self.new_photo_stocks();
        self.set_new_photo_stocks(film, paper.to_string(), self.new_photos_without_film());
    }

    /// Settings › New photographs › Film is None: a photograph has no film
    /// until one is chosen.
    pub fn new_photos_without_film(&self) -> bool {
        self.prefs.library.new_photos_without_film
    }

    /// Film: None, or back to the film it was before.
    pub fn set_new_photos_without_film(&mut self, without: bool) {
        let (film, paper) = self.new_photo_stocks();
        self.set_new_photo_stocks(film, paper, without);
    }

    /// `item` has a film: chosen, or a new photograph's. One without is
    /// neither developed nor exported.
    pub fn has_film(&self, item: &Item) -> bool {
        if self.library_item().as_ref() == Some(item) {
            return !self.state.undeveloped;
        }
        !self.new_photos_without_film() || self.shelf.library.as_ref().is_some_and(|l| l.look(item).is_some())
    }

    /// Keeps the choice under the Mac's keys. The library measures from it,
    /// and an open photograph without edits of its own follows it, without
    /// an undo step and without writing anything (`followNewPhotoStocks`).
    fn set_new_photo_stocks(&mut self, film: String, paper: String, without: bool) {
        let same = self.new_photo_stocks() == (film.clone(), paper.clone()) && without == self.new_photos_without_film();
        if same && self.prefs.library.new_photo_film.is_some() {
            return;
        }
        self.prefs.library.new_photo_film = Some(film);
        self.prefs.library.new_photo_paper = Some(paper);
        self.prefs.library.new_photos_without_film = without;
        self.prefs.save();
        if self.shelf.library.is_none() {
            return;
        }
        self.library_sync();
        let library = self.shelf.library.as_ref().expect("library");
        let defaults = self.library_defaults(library);
        let outcome = self.shelf.library.as_mut().expect("library").set_defaults(defaults);
        if outcome.open_changed {
            self.show_library_state();
        }
        self.mark(dirty::STRIP | dirty::INSPECTOR);
    }

    /// The rating an export carries (`xmp:Rating`), from the open photograph.
    pub fn export_rating(&self) -> Option<i32> {
        let library = self.shelf.library.as_ref()?;
        negs_library::xmp::export_rating(&library.summary(library.open_item()?))
    }
}
