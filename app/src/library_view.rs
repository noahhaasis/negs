//! Home and the left edge of the contact sheet. The grid owns selection,
//! navigation and thumbnails, including when a folder is selected here.
use std::collections::{BTreeSet, HashSet};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::sync::atomic::Ordering;

use gpui::{
    AnyElement, Bounds, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Pixels, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    px,
};
use negs_app::imports::{self, Change, Folder, Imports};
use negs_app::model::LibraryKey;
use negs_app::session::{LibraryResume, Preferences, SessionStore};
use negs_app::transfer::{self, Moves, Progress, Rename};
use negs_library::{EditsFilter, Filter, Flag, FlagFilter, RatingFilter, Version};

use crate::NegsApp;
use crate::alert::Alert;
use crate::marks_raster::{Icon, paint_icon};
use crate::theme_gpui::{GpuiTheme, scale};
use crate::widgets::controls::{GUTTER, ROW_HEIGHT, primary_button, render_row_value, render_word_button, tracked_section_title};
use crate::widgets::text_input::{InlineTextState, TextInputOutcome, TextInputStyle, render_text_input};

// Keep the disclosure in the gutter. Each nested level advances one mark.
const FOLDER_INDENT: f32 = scale::ROW_LABEL;
const MAX_INDENTS: usize = 6;
const ROW_GAP: f32 = 8.;
const SECTION_PAD: f32 = 6.;
const BUTTON_RADIUS: f32 = 3.;
const RATING_WIDTH: f32 = 20.;
const RATING_HEIGHT: f32 = 24.;
const NAV_MARGIN: f32 = 10.;
const SECTION_TOP: f32 = 15.;
/// The stars and flags at the end of the grid's sentence.
const RATING_BAR: f32 = GUTTER + 7. * RATING_WIDTH + 1. + 3. * ROW_GAP;
/// Before them, which of a RAW and its camera JPEG is kept.
const VERSIONS: [(&str, &str, Version, f32); 3] = [
    ("RAW", "Keep the RAW, developed", Version::Raw, 34.),
    ("JPEG", "Keep the camera’s JPEG", Version::Jpeg, 38.),
    ("Both", "Keep both", Version::Both, 36.),
];

/// The versions show only while a selected photograph has both.
pub fn rating_bar_width(model: &negs_app::model::Model) -> f32 {
    let versions = if model.chosen_version().is_some() { VERSIONS.iter().map(|v| v.3).sum::<f32>() + 1. + 2. * ROW_GAP } else { 0. };
    RATING_BAR + versions
}

/// The tabs at the top of the column.
pub const TABS: f32 = 46.;

/// What the column beside the grid lists: the Library's folders, or the
/// disks' (`folders.rs`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Library,
    Folders,
}

/// What the column shows, if anything. The Library always has its list; a
/// folder opened on its own has a column if one was asked for.
pub fn side(app: &NegsApp) -> Option<Side> {
    match app.library_view.tab {
        _ if !app.model.prefs.use_library => app.model.prefs.folders_shown.then_some(Side::Folders),
        None if app.model.browsing_library() => Some(Side::Library),
        None => app.model.prefs.folders_shown.then_some(Side::Folders),
        tab => tab,
    }
}

/// How tall the column's tabs are: without the Library there are none.
pub fn tabs_height(app: &NegsApp) -> f32 {
    if app.model.prefs.use_library { TABS } else { 0. }
}

/// Nothing is open: the Library's column stands beside the empty screen.
pub fn at_home(app: &NegsApp) -> bool {
    app.model.prefs.use_library && app.model.source.is_none() && !app.grid.covers()
}

/// Whether Settings › Use the Library can change now.
pub fn can_switch(app: &NegsApp) -> bool {
    let (view, model) = (&app.library_view, &app.model);
    model.ready && !view.busy && view.card.is_none() && !model.shelf.moving_files && !model.moving() && !model.cropping()
}

/// Settings › Use the Library. Off, what's on screen shows in its own folder;
/// the list of imports stays as it is for when it's turned on again.
pub fn switch(app: &mut NegsApp, on: bool, cx: &mut Context<NegsApp>) {
    if app.model.prefs.use_library == on || !can_switch(app) {
        return;
    }
    if !on && app.model.browsing_imports() {
        remember(app);
        match app.model.leave_imports() {
            Ok(true) => {}
            Ok(false) => app.grid.shown = false,
            Err(error) => return app.tell(Alert::error(&error), cx),
        }
        app.library_view.loupe = Default::default();
    }
    app.model.prefs.use_library = on;
    app.model.prefs.save();
    app.library_view.tab = on.then_some(Side::Library);
    app.library_view.saved = Imports::path().exists();
    app.grid.list_dirty = true;
    crate::grid::relayout_and_request(app);
    // Back where it was left, unless a photograph is being edited.
    if on && app.library_view.saved && (app.model.source.is_none() || app.grid.covers()) {
        let resume = app.model.prefs.library_resume.clone().filter(|r| r.folder.is_none()).unwrap_or_default();
        load_view(app, Change::Read, LibraryResume { grid: true, ..resume }, cx);
    }
    cx.notify();
}

/// How wide the column stands in a window this wide.
pub fn width(app: &NegsApp, window: f64) -> f64 {
    negs_app::sheet_rules::panel_width(side(app).is_some(), app.model.prefs.folders_width, window)
}

#[derive(Default)]
pub struct LibraryView {
    pub resume: Option<LibraryResume>,
    pub busy: bool,
    pub loupe: crate::loupe::Loupe,
    /// The long side Loupe reads at, for the window as it was last painted.
    pub loupe_pixels: u32,
    /// The last rename or move, back, and what undoing it is called.
    undo: Option<(Moves, &'static str)>,
    /// A move to a folder under way, and how many files it has.
    moving: Option<(Arc<Progress>, usize)>,
    /// Files or `imports.json` being written, and when that's done (`settle`).
    writing: Option<(Arc<Progress>, mpsc::Receiver<()>)>,
    pub search: Option<InlineTextState>,
    /// The column's tab chosen while this source shows (`side`).
    pub tab: Option<Side>,
    drawn: Side,
    in_library: bool,
    /// Where each folder's row is in the window, to drop photographs on.
    rows: Rc<RefCell<Vec<(PathBuf, Bounds<Pixels>)>>>,
    saved: bool,
    anchor: Option<PathBuf>,
    pub card: Option<crate::import_card::ImportCard>,
    pub scan_id: u64,
    roots: BTreeSet<PathBuf>,
    pub missing: Vec<PathBuf>,
    /// Missing from a folder that is there. An offline folder has its own row.
    strays: Vec<PathBuf>,
    stray: usize,
    pub(crate) last: Arc<BTreeSet<PathBuf>>,
    folders: Vec<Folder>,
    listing_revision: u64,
    collapsed: HashSet<PathBuf>,
}

impl LibraryView {
    /// Before quitting: a move is put back, a copy stops at the photographs
    /// it has, and `imports.json` says where everything is.
    pub fn settle(&mut self) {
        if let Some((progress, finished)) = self.writing.take() {
            progress.cancel.store(true, Ordering::Relaxed);
            let _ = finished.recv();
        }
    }

    pub fn new(home: bool, prefs: &Preferences, focus: gpui::FocusHandle) -> Self {
        let saved = Imports::path().exists();
        let resume = if home && prefs.use_library {
            match &prefs.library_resume {
                Some(r) if r.grid || r.folder.is_none() && saved => Some(r.clone()),
                None if saved => Some(LibraryResume { grid: true, ..Default::default() }),
                _ => None,
            }
        } else {
            None
        };
        let search = Some(InlineTextState::new(focus, prefs.library.filter().text));
        Self { saved, resume, search, ..Default::default() }
    }
}

impl LibraryView {
    /// Opens `path`'s row, folded, for a drag held over it.
    pub fn unfold(&mut self, path: &std::path::Path) {
        self.collapsed.remove(path);
    }

    pub fn folder(&self, path: &std::path::Path) -> Option<&Folder> {
        self.folders.iter().find(|f| f.path == path)
    }

    fn find_strays(&mut self) {
        let offline: HashSet<_> = self.folders.iter().filter(|f| f.offline()).map(|f| f.path.as_path()).collect();
        self.strays = self.missing.iter().filter(|p| !p.parent().is_some_and(|dir| offline.contains(dir))).cloned().collect();
        self.stray = 0;
    }
}

pub fn remember(app: &mut NegsApp) {
    if !app.model.prefs.use_library {
        return;
    }
    let Some(lib) = app.model.shelf.library.as_ref() else { return };
    let grid = app.model.shelf.in_grid || app.model.source.is_none();
    let current = if grid { app.model.shelf.selection.current() } else { lib.open_item() };
    app.model.prefs.library_resume = Some(LibraryResume {
        grid,
        folder: lib.folder().map(PathBuf::from),
        folders: lib.folders().clone(),
        current: current.map(|i| i.photo.clone()),
        variant: current.and_then(|i| i.variant.clone()),
        last_import: lib.in_collection(),
    });
}

/// Wait until the engine's defaults are available. CLI and Finder opens take
/// precedence, and existing users without imports keep their last session.
pub fn sync(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if !app.model.ready || app.bench.is_some() && !crate::bench::library_tour() {
        return;
    }
    // The sentence's ×, Clear Filter and an import clear the search too.
    let text = app.model.library_filter().text;
    if let Some(field) = &mut app.library_view.search
        && field.text() != text
    {
        field.sync_external(text);
    }
    app.refresh_filter_menu();
    // Another source brings its own column.
    let in_library = app.model.browsing_library();
    if std::mem::replace(&mut app.library_view.in_library, in_library) != in_library {
        app.library_view.tab = None;
        app.grid.list_dirty = true;
    }
    // Deletion, undo and RAW pairing can change the folder counts. Moving
    // the selection or changing the scope doesn't require a new tree.
    let view = &mut app.library_view;
    if let Some(library) = app.model.shelf.library.as_ref().filter(|l| l.imports().is_some())
        && view.listing_revision != library.listing_revision()
    {
        view.listing_revision = library.listing_revision();
        view.missing = Imports::missing(library);
        if app.model.source.is_none() {
            app.grid.shown = !library.files().is_empty();
            app.model.shelf.in_grid = app.grid.shown;
        }
        view.folders = imports::folders(&view.roots, library.files(), &view.missing);
        view.find_strays();
    }
    if let Some(resume) = view.resume.take()
        && app.model.source.is_none()
    {
        load_view(app, Change::Read, resume, cx);
    }
}

pub fn prompt(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    import(app, vec![], cx);
}

pub fn import(app: &mut NegsApp, paths: Vec<PathBuf>, cx: &mut Context<NegsApp>) {
    if app.model.prefs.use_library && !app.library_view.busy && app.model.ready && !app.model.cropping() {
        crate::import_card::open(app, paths, cx);
    }
}

pub fn reload(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    load(app, None, BTreeSet::new(), cx);
}

/// A confirmed import adds only the checked files. Restoring an existing
/// library never enumerates its source folders again.
pub fn load(app: &mut NegsApp, additions: Option<Imports>, folders: BTreeSet<PathBuf>, cx: &mut Context<NegsApp>) {
    load_view(app, additions.map_or(Change::Read, Change::Add), LibraryResume { grid: true, folders, ..Default::default() }, cx);
}

/// A worker returns a complete snapshot. The current view and import card
/// stay usable if preparing the snapshot or saving membership fails.
struct Loaded {
    library: negs_library::Library,
    imports: Imports,
    tree: Vec<Folder>,
    missing: Vec<PathBuf>,
    session: Option<negs_app::session::EditorSession>,
    undo: Option<Moves>,
    warning: Option<String>,
}

/// What a load does first, off the UI thread.
enum Work {
    Change(Change),
    Move { photos: BTreeSet<PathBuf>, folder: PathBuf },
}

impl From<Change> for Work {
    fn from(change: Change) -> Self {
        Work::Change(change)
    }
}

fn load_view(app: &mut NegsApp, work: impl Into<Work>, resume: LibraryResume, cx: &mut Context<NegsApp>) {
    let work = work.into();
    if app.library_view.busy || !app.model.ready || app.model.cropping() {
        return;
    }
    // A move from the Folders tab ends by changing the list of imports too.
    if app.model.moving() && !matches!(work, Work::Change(Change::Read)) {
        return app.tell(Alert::note("Photographs are still being moved.", Some("Try again once they are in their folder.")), cx);
    }
    let Some(config) = app.model.library_config() else { return };
    if let Err(error) = app.model.library_save_now() {
        return app.tell(Alert::error(&error), cx);
    }
    app.library_view.busy = true;
    let card = app.library_view.card.as_ref();
    let confirming = matches!(work, Work::Change(Change::Add(_)));
    let renaming = confirming && card.is_some_and(|c| c.rename);
    let adding = confirming && !renaming;
    let undoing = matches!(&work, Work::Change(Change::Relink(m)) if app.library_view.undo.as_ref().is_some_and(|(undo, _)| undo == m));
    let options = card.map(|c| c.options.clone()).unwrap_or_default();
    let apply = card.filter(|_| adding).map(|c| c.apply.clone()).unwrap_or_default();
    let params = app.model.state.params.clone();
    let engine = app.model.engine.clone();
    let progress = card.map(|c| c.progress.clone()).unwrap_or_default();
    let undo_title = if let Work::Move { photos, .. } = &work {
        app.library_view.moving = Some((progress.clone(), photos.len()));
        "Undo Move"
    } else {
        "Undo Rename"
    };
    if adding && options.copy || app.library_view.moving.is_some() {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                if !this
                    .update(cx, |app, cx| {
                        cx.notify();
                        app.library_view.busy
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
    }
    let writing = !matches!(work, Work::Change(Change::Read));
    let (done, finished) = mpsc::channel::<()>();
    app.library_view.writing = writing.then(|| (progress.clone(), finished));
    app.model.shelf.moving_files = writing;
    let source = app.model.source.clone();
    let folder = resume.folder.clone();
    let grid = resume.grid;
    let task = cx.background_executor().spawn(async move {
        // Dropped last, whichever way this ends.
        let _done = done;
        if let Some(folder) = folder {
            let library = negs_library::Library::new(folder, config).map_err(anyhow::Error::msg)?;
            return Ok(Loaded { library, imports: Imports::default(), tree: vec![], missing: vec![], session: None, undo: None, warning: None });
        }
        let session = if grid { None } else { SessionStore::default().load()? };
        let file = Imports::path();
        let mut imports = Imports::load(&file)?;
        let preset = apply.prepare(engine.as_deref(), params)?;
        let mut rename = None;
        let mut warning = None;
        let change = match work {
            Work::Move { photos, folder } => {
                let plan = Rename::into_folder(&photos, &folder, &progress)?;
                let change = Change::Relink(plan.photos.clone());
                rename = Some(plan);
                change
            }
            Work::Change(Change::Add(batch)) if renaming => {
                let plan = Rename::plan(&batch.photos, &options)?;
                let change = Change::Relink(plan.photos.clone());
                rename = Some(plan);
                change
            }
            Work::Change(Change::Relink(paths)) if undoing => {
                rename = Some(Rename::undo(paths.clone())?);
                Change::Relink(paths)
            }
            Work::Change(Change::Add(batch)) if options.copy => {
                let (copied, message) = transfer::copy(&batch, &options, &progress)?;
                warning = message;
                Change::Add(copied)
            }
            Work::Change(other) => other,
        };
        let save = || -> anyhow::Result<_> {
            let note = imports.change(change)?;
            let library = negs_library::Library::from_photos(imports.photos.clone(), config).map_err(anyhow::Error::msg)?;
            if writing {
                imports.save(&file)?;
            }
            Ok((library, note))
        };
        let (mut library, note) = save().map_err(|error| match &mut rename {
            Some(plan) => plan.abort(error),
            None => error,
        })?;
        warning = warning.or(note);
        let undo = rename.map(|r| {
            let (undo, message) = r.commit();
            warning = message;
            undo
        });
        if adding && let Err(error) = apply.write(&mut library, &imports.last, preset) {
            warning = Some(format!("Photographs imported. Some settings could not be applied. {error:#}"));
        }
        let missing = Imports::missing(&library);
        let tree = imports::folders(&imports.roots, library.files(), &missing);
        anyhow::Ok(Loaded { library, imports, tree, missing, session, undo, warning })
    });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |app, cx| {
            app.library_view.busy = false;
            app.library_view.moving = None;
            app.library_view.writing = None;
            app.model.shelf.moving_files = false;
            match result {
                Ok(Loaded { library, imports, tree, missing, session, undo, warning }) => {
                    let selected = undo.as_ref().map(|m| m.keys().map(negs_library::Item::photo).collect::<Vec<_>>());
                    if writing {
                        app.library_view.undo = undo.filter(|_| !undoing).map(|undo| (undo, undo_title));
                    }
                    app.library_view.saved |= library.imports().is_some();
                    app.library_view.roots = imports.roots;
                    app.library_view.missing = missing;
                    app.library_view.last = Arc::new(imports.last);
                    if confirming {
                        app.library_view.card = None;
                    }
                    app.library_view.listing_revision = library.listing_revision();
                    app.library_view.folders = tree;
                    app.library_view.find_strays();
                    // A later explicit open wins over the worker completing.
                    if source == app.model.source && (app.grid.covers() || source.is_none()) && !app.model.cropping() {
                        app.model.open_imports(library);
                        crate::grid::show_library(app);
                        if adding && app.model.library_filter().active() {
                            app.model.set_library_filter(Filter::default());
                        }
                        if (adding || resume.last_import) && !app.library_view.last.is_empty() {
                            app.model.browse_collection(app.library_view.last.clone());
                        } else {
                            // One emptied by moving its photographs is gone.
                            let there = |f: &PathBuf| app.library_view.folder(f).is_some();
                            let folders = resume.folders.into_iter().filter(there).collect();
                            app.model.browse_folders(folders);
                        }
                        if let Some(photo) = resume.current {
                            let item = negs_library::Item { photo, variant: resume.variant };
                            if app.model.shelf.library.as_ref().is_some_and(|lib| lib.item_order_key(&item).is_some()) {
                                if !resume.grid {
                                    app.grid.shown = false;
                                    app.model.resume_editor(item, session);
                                } else {
                                    app.model.shelf.selection.select(&item);
                                }
                            }
                        }
                        if let Some(mut selected) = selected
                            && let Some(lib) = &app.model.shelf.library
                        {
                            selected.retain(|i| lib.is_shown(i, None));
                            if !selected.is_empty() {
                                app.model.shelf.selection.select_all_of(&selected);
                            }
                        }
                        app.after_model_update(cx);
                    }
                    if let Some(message) = warning {
                        app.tell(Alert::note("Library", Some(&message)), cx);
                    }
                }
                Err(error) => {
                    if let Some(card) = &mut app.library_view.card {
                        card.progress = Arc::default();
                    }
                    app.tell(Alert::error(&format!("{error:#}")), cx);
                }
            }
            cx.notify();
        });
    })
    .detach();
    cx.notify();
}

fn show(app: &mut NegsApp, folders: BTreeSet<PathBuf>, cx: &mut Context<NegsApp>) {
    if !app.model.browsing_imports() && app.library_view.saved {
        return load(app, None, folders, cx);
    }
    app.model.stop_browsing();
    // The sidebar changes sources only. Keep the bottom bar's filter intact.
    app.model.browse_folders(folders);
    app.grid.set_scroll(0.);
    app.after_model_update(cx);
    cx.notify();
}

/// What `undo_files` would undo now.
pub fn undo_title(app: &NegsApp) -> Option<&'static str> {
    let can = app.grid.shown && app.model.browsing_imports() && !app.library_view.busy;
    app.library_view.undo.as_ref().filter(|_| can).map(|(_, title)| *title)
}

pub fn undo_files(app: &mut NegsApp, cx: &mut Context<NegsApp>) -> bool {
    if undo_title(app).is_none() {
        return false;
    }
    let Some((moves, _)) = app.library_view.undo.clone() else { return false };
    load_view(app, Change::Relink(moves), LibraryResume { grid: true, ..Default::default() }, cx);
    true
}

pub fn selected_paths(app: &NegsApp) -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    if let Some(lib) = &app.model.shelf.library {
        for item in app.model.rating_targets() {
            if let Some(pair) = lib.companion(&item.photo) {
                paths.insert(pair.to_owned());
            }
            paths.insert(item.photo);
        }
    }
    paths
}

pub fn remove(app: &mut NegsApp, paths: BTreeSet<PathBuf>, cx: &mut Context<NegsApp>) {
    if paths.is_empty() || app.library_view.busy {
        return;
    }
    let count = paths.len();
    let subject = if count == 1 { "this original and its virtual copies".to_owned() } else { format!("{count} originals and their virtual copies") };
    let detail = format!("Remove {subject} from the Library? Originals and .negs files stay on disk.");
    let answer =
        app.ask(Alert::new("Remove from Library?", Some(&detail), vec![crate::alert::Button::new("Remove"), crate::alert::Button::cancel("Cancel")]), cx);
    cx.spawn(async move |this, cx| {
        if answer.recv().await.is_ok_and(|a| a.button == 0) {
            let _ = this.update(cx, |app, cx| {
                let folders = app.model.shelf.library.as_ref().map(|l| l.folders().clone()).unwrap_or_default();
                load_view(app, Change::Remove(paths), LibraryResume { grid: true, folders, ..Default::default() }, cx);
            });
        }
    })
    .detach();
}

/// Moves the selection's files, with their RAW or JPEG and their edits.
fn move_to(app: &mut NegsApp, photos: BTreeSet<PathBuf>, folder: PathBuf, cx: &mut Context<NegsApp>) {
    let library = app.model.shelf.library.as_ref();
    let folders = library.map(|l| l.folders().clone()).unwrap_or_default();
    let last_import = library.is_some_and(|l| l.in_collection());
    load_view(app, Work::Move { photos, folder }, LibraryResume { grid: true, folders, last_import, ..Default::default() }, cx);
}

pub fn choose_and_move(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    let photos = selected_paths(app);
    if photos.is_empty() || app.library_view.busy || !app.model.browsing_imports() {
        return;
    }
    let receiver = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Move Here".into()) });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = receiver.await
            && let Some(folder) = paths.into_iter().next()
        {
            let _ = this.update(cx, |app, cx| move_to(app, photos, folder, cx));
        }
    })
    .detach();
}

/// Dropped on a folder: a slip of the hand shouldn't move files on disk.
pub fn ask_to_move(app: &mut NegsApp, photos: BTreeSet<PathBuf>, folder: PathBuf, cx: &mut Context<NegsApp>) {
    let Some(library) = &app.model.shelf.library else { return };
    // A RAW's JPEG goes along.
    let pairs: Vec<PathBuf> = photos.iter().filter_map(|p| library.companion(p)).map(PathBuf::from).collect();
    let photos: BTreeSet<PathBuf> = photos.into_iter().chain(pairs).filter(|p| p.parent() != Some(&folder)).collect();
    if photos.is_empty() || app.library_view.busy {
        return;
    }
    let subject = if photos.len() == 1 { "this file".to_owned() } else { format!("{} files", photos.len()) };
    let title = format!("Move {subject} to “{}”?", negs_app::model::file_name(&folder));
    let detail = "The originals move on disk, with their .negs files.";
    let answer = app.ask(Alert::new(title, Some(detail), vec![crate::alert::Button::new("Move"), crate::alert::Button::cancel("Cancel")]), cx);
    cx.spawn(async move |this, cx| {
        if answer.recv().await.is_ok_and(|a| a.button == 0) {
            let _ = this.update(cx, |app, cx| move_to(app, photos, folder, cx));
        }
    })
    .detach();
}

fn search_field(app: &NegsApp, field: &InlineTextState, width: f32, window: &Window, cx: &mut Context<NegsApp>) -> impl IntoElement {
    let style = TextInputStyle { width, height: ROW_HEIGHT, font_size: scale::ROW_LABEL, placeholder: "Search".into(), ..Default::default() };
    render_text_input(
        "library-search",
        field,
        style,
        &app.theme,
        window,
        cx,
        |app, e, w, cx| {
            let Some(field) = &mut app.library_view.search else { return };
            match field.handle_key_event(e, cx) {
                TextInputOutcome::Commit(_) => app.focus_handle.focus(w, cx),
                TextInputOutcome::Cancel => {
                    field.sync_external("");
                    app.focus_handle.focus(w, cx);
                }
                _ => {}
            }
            searched(app, cx);
        },
        |app: &mut NegsApp| app.library_view.search.as_mut(),
    )
}

/// Shows what matches the search field as it reads now.
pub fn searched(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    let Some(text) = app.library_view.search.as_ref().map(|f| f.text().to_owned()) else { return };
    let mut filter = app.model.library_filter();
    if filter.text != text {
        filter.text = text;
        app.model.set_library_filter(filter);
        app.after_model_update(cx);
    }
    cx.notify();
}

/// Edit › Find.
pub fn find(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    if !can_find(app) {
        return;
    }
    if let Some(field) = &mut app.library_view.search {
        let text = field.text().to_owned();
        field.begin(text, true);
        field.focus_handle.focus(window, cx);
        cx.notify();
    }
}

pub fn can_find(app: &NegsApp) -> bool {
    app.model.prefs.use_library && app.grid.covers() && app.model.shelf.library.is_some()
}

fn locate(old: PathBuf, cx: &mut Context<NegsApp>) {
    let receiver = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Locate".into()) });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = receiver.await
            && let Some(new) = paths.into_iter().next()
        {
            let _ = this.update(cx, |app, cx| {
                load_view(app, Change::Relink([(old, new.clone())].into()), LibraryResume { grid: true, current: Some(new), ..Default::default() }, cx);
            });
        }
    })
    .detach();
}

/// The drive has another name or letter, or the folder moved: point its whole
/// subtree at the new place in one go.
pub fn locate_folder(old: PathBuf, cx: &mut Context<NegsApp>) {
    let receiver = cx.prompt_for_paths(gpui::PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Locate".into()) });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = receiver.await
            && let Some(new) = paths.into_iter().next()
        {
            let _ = this.update(cx, |app, cx| {
                let folders = [new.clone()].into();
                load_view(app, Change::Relocate { old, new }, LibraryResume { grid: true, folders, ..Default::default() }, cx);
            });
        }
    })
    .detach();
}

fn choose_folder(app: &mut NegsApp, path: &std::path::Path, modifiers: gpui::Modifiers, cx: &mut Context<NegsApp>) {
    let additive = if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control };
    let mut selected = BTreeSet::new();
    if additive {
        if let Some(library) = &app.model.shelf.library {
            selected.clone_from(library.folders());
        }
    }
    let view = &mut app.library_view;
    if modifiers.shift
        && let Some(anchor) = &view.anchor
    {
        let (first, last) = if anchor.as_path() <= path { (anchor.as_path(), path) } else { (path, anchor.as_path()) };
        selected.extend(view.folders.iter().filter(|f| f.path.as_path() >= first && f.path.as_path() <= last).map(|f| f.path.clone()));
    } else {
        view.anchor = Some(path.to_owned());
        if !selected.remove(path) {
            selected.insert(path.to_owned());
        }
    }
    show(app, selected, cx);
}

fn row(theme: &GpuiTheme, selected: bool) -> gpui::Div {
    let hover = theme.subtle_hover;
    let (font, size) = theme.serif_spec(scale::VALUE, 400., false);
    div().font(font).text_size(px(size))
        .flex()
        .items_center()
        .flex_shrink_0()
        .h(px(ROW_HEIGHT))
        .gap(px(ROW_GAP))
        .px(px(GUTTER))
        .text_color(if selected { theme.paper } else { theme.label })
        .when(selected, |d| d.bg(theme.subtle_active))
        .when(!selected, |d| d.hover(move |s| s.bg(hover)))
}

/// The folder of the Library whose row is at `at` in the window.
pub fn folder_at(app: &NegsApp, (x, y): (f64, f64)) -> Option<PathBuf> {
    let at = gpui::point(px(x as f32), px(y as f32));
    app.library_view.rows.borrow().iter().find(|(_, b)| b.contains(&at)).map(|(path, _)| path.clone())
}

fn folder_list(app: &NegsApp, cx: &mut Context<NegsApp>) -> impl IntoElement {
    let theme = &app.theme;
    let view = &app.library_view;
    let library = app.model.shelf.library.as_ref();
    let mut list = div().id("library-folders").flex_1().min_h_0().overflow_y_scroll();
    // A direct open browses a live folder. Don't imply that it was imported.
    if let Some(library) = library
        && let Some(path) = library.folder()
    {
        let path = path.to_path_buf();
        let label = negs_app::model::file_name(&path);
        list = list
            .child(
                row(theme, true)
                    .id("open-folder")
                    .tooltip(crate::tooltip::tip(path.display().to_string(), theme))
                    .child(div().flex_1().truncate().child(label))
                    .child(div().text_color(theme.dim).child(library.files().len().to_string())),
            )
            .child(div().flex().pl(px(GUTTER)).pt(px(SECTION_PAD)).pb(px(2. * SECTION_PAD)).child(render_word_button(
                "add-open-folder",
                "Import this folder…",
                scale::WORD_BUTTON,
                !view.busy,
                None,
                theme,
                cx,
                move |app, _, cx| import(app, vec![path.clone()], cx),
            )));
    }
    if app.model.browsing_imports() {
        if let Some((_, title)) = view.undo {
            list = list.child(row(theme, false).child(render_word_button(
                "undo-files",
                title,
                scale::WORD_BUTTON,
                !view.busy,
                None,
                theme,
                cx,
                |app: &mut NegsApp, _, cx| {
                    undo_files(app, cx);
                },
            )));
        }
        if let Some(first) = view.strays.get(view.stray) {
            let first = first.clone();
            let path = first.clone();
            list = list
                .child(
                    row(theme, false)
                        .id("offline")
                        .tooltip(crate::tooltip::tip(first.display().to_string(), theme))
                        .child(div().flex_1().truncate().child(format!("{} missing · {}", view.strays.len(), negs_app::model::file_name(&first)))),
                )
                .child(
                    row(theme, false)
                        .child(render_word_button("locate", "Locate…", scale::WORD_BUTTON, !view.busy, None, theme, cx, move |_, _, cx| {
                            locate(first.clone(), cx)
                        }))
                        .child(render_word_button(
                            "remove-offline",
                            "Remove…",
                            scale::WORD_BUTTON,
                            !view.busy,
                            None,
                            theme,
                            cx,
                            move |app: &mut NegsApp, _, cx| remove(app, [path.clone()].into(), cx),
                        )),
                );
            if view.strays.len() > 1 {
                list = list.child(
                    row(theme, false)
                        .child(render_word_button("next-offline", "Next", scale::WORD_BUTTON, true, None, theme, cx, |app: &mut NegsApp, _, cx| {
                            let view = &mut app.library_view;
                            view.stray = (view.stray + 1) % view.strays.len().max(1);
                            cx.notify();
                        }))
                        .child(render_word_button(
                            "remove-all-offline",
                            "Remove All…",
                            scale::WORD_BUTTON,
                            !view.busy,
                            None,
                            theme,
                            cx,
                            |app: &mut NegsApp, _, cx| remove(app, app.library_view.strays.iter().cloned().collect(), cx),
                        )),
                );
            }
        }
    }
    let mut hidden = None;
    view.rows.borrow_mut().clear();
    for (i, folder) in view.folders.iter().enumerate() {
        if hidden.is_some_and(|depth| folder.depth > depth) {
            continue;
        }
        let path = folder.path.clone();
        let branch = view.folders.get(i + 1).is_some_and(|next| next.depth > folder.depth);
        let collapsed = view.collapsed.contains(&path);
        hidden = (branch && collapsed).then_some(folder.depth);
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        let toggle = path.clone();
        let context = path.clone();
        let target = path.clone();
        let over = !folder.offline() && app.drag.target().is_some_and(|(_, p)| p == path);
        let offline = folder.offline();
        let hint = if offline {
            "Offline. Right-click to locate the folder".to_owned()
        } else {
            let several = format!("{}-click to select multiple folders", if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" });
            if folder.missing > 0 { format!("{} offline\n{several}", folder.missing) } else { several }
        };
        list = list.child(
            row(theme, library.is_some_and(|l| l.folders().contains(&path)))
                .id(("library-folder", i))
                .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |app, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    app.open_folder_menu(Some(&context), event.position, cx);
                }))
                .relative()
                .when(!offline, |d| {
                    // What of the row shows in the list.
                    let rows = view.rows.clone();
                    d.child(gpui::canvas(move |b, window, _| rows.borrow_mut().push((target, b.intersect(&window.content_mask().bounds))), |_, _, _, _| {}).absolute().inset_0())
                })
                .when(over, |d| d.bg(theme.subtle_active).text_color(theme.paper))
                .when(offline, |d| d.opacity(negs_app::theme::DISABLED_OPACITY as f32))
                .pl(px(GUTTER - FOLDER_INDENT + folder.depth.min(MAX_INDENTS) as f32 * FOLDER_INDENT))
                .tooltip(crate::tooltip::tip(format!("{}\n{hint}", path.display()), theme))
                .child(div().id(("library-disclosure", i)).w(px(FOLDER_INDENT)).flex_shrink_0().text_color(theme.dim).when(branch, |d| {
                    d.child(disclosure(collapsed, theme.dim)).on_click(cx.listener(move |app, _, _, cx| {
                        cx.stop_propagation();
                        let set = &mut app.library_view.collapsed;
                        if !set.remove(&toggle) {
                            set.insert(toggle.clone());
                        }
                        cx.notify();
                    }))
                }))
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(div().text_color(theme.dim).flex_shrink_0().child(if offline { folder.missing } else { folder.count }.to_string()))
                // Nothing to show in an offline folder, only its menu.
                .when(!offline, |d| {
                    d.cursor_pointer().on_click(cx.listener(move |app, event: &gpui::ClickEvent, _, cx| choose_folder(app, &path, event.modifiers(), cx)))
                }),
        );
    }
    if view.folders.is_empty() && library.is_none() {
        let (font, size) = theme.serif_spec(scale::WORD_BUTTON, 400., true);
        list = list
            .child(div().px(px(GUTTER)).pt(px(SECTION_PAD)).font(font).text_size(px(size)).text_color(theme.dim).child("Import photographs to see their folders here."));
    }
    list
}

/// The solid stars are common to the selection. A line under a mark
/// means only some of the selected photographs have it.
#[derive(Debug, Default, PartialEq)]
struct Marks {
    min: u8,
    max: u8,
    picks: usize,
    rejects: usize,
    count: usize,
}

impl Marks {
    fn of(summaries: impl Iterator<Item = negs_library::Summary>) -> Self {
        let mut marks = Self::default();
        for s in summaries {
            marks.min = if marks.count == 0 { s.rating } else { marks.min.min(s.rating) };
            marks.max = marks.max.max(s.rating);
            marks.picks += usize::from(s.flag == Some(Flag::Pick));
            marks.rejects += usize::from(s.flag == Some(Flag::Reject));
            marks.count += 1;
        }
        marks
    }
}

pub fn rating_bar(app: &NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !app.grid.shown {
        return None;
    }
    let t = &app.theme;
    let shelf = &app.model.shelf;
    let lib = shelf.library.as_ref()?;
    let marks = Marks::of(shelf.selection.selected().iter().map(|item| lib.summary(item)));
    let enabled = marks.count > 0 && !app.library_view.busy;
    let mut bar = div().absolute().top(px(crate::titlebar::TITLEBAR_HEIGHT)).right_0()
        .w(px(rating_bar_width(&app.model))).h(px(negs_app::sheet_rules::SENTENCE as f32))
        .bg(t.grid).occlude().flex().items_center().pr(px(GUTTER)).pl(px(ROW_GAP))
        .when(!enabled, |d| d.opacity(negs_app::theme::DISABLED_OPACITY as f32));
    let button = |mixed: bool| {
        div().w(px(RATING_WIDTH)).h(px(RATING_HEIGHT)).rounded(px(BUTTON_RADIUS))
            .flex().items_center().justify_center()
            .when(mixed, |d| d.border_b_1().border_color(t.paper))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(t.subtle_hover)))
    };
    if let Some(kept) = app.model.chosen_version() {
        for (word, tip, version, width) in VERSIONS {
            let active = kept == Some(version);
            let tip = if version == Version::Both { tip.to_owned() } else { format!("{tip} (J)") };
            bar = bar.child(button(false).w(px(width)).id(word).tooltip(crate::tooltip::tip(tip, t))
                .text_size(px(scale::STATUS)).text_color(if active { t.paper } else { t.dim })
                .when(active, |d| d.bg(t.subtle_active))
                .child(word)
                .when(enabled && !active, |d| d.on_click(cx.listener(move |app, _, _, cx| {
                    app.model.set_version(version);
                    app.after_model_update(cx);
                    cx.notify();
                }))));
        }
        bar = bar.child(rule(t).mx(px(ROW_GAP)));
    }
    for i in 1..=5 {
        let active = i <= marks.min;
        let mixed = i > marks.min && i <= marks.max;
        let clear = i == marks.min && i == marks.max;
        let mut tip = if clear { "Clear rating (0)".to_owned() } else { format!("{} ({i})", if i == 1 { "1 star".into() } else { format!("{i} stars") }) };
        if mixed {
            tip.push_str(" · Mixed ratings");
        }
        bar = bar.child(button(mixed).id(("library-rating", i as usize)).tooltip(crate::tooltip::tip(tip, t))
            .child(star(t, i, if active { t.paper } else { t.dim }, active))
            .when(enabled, |d| d.on_click(cx.listener(move |app, _, _, cx| {
                app.library_key(LibraryKey::Rate(if clear { 0 } else { i as i64 }), cx)
            }))));
    }
    bar = bar.child(rule(t).mx(px(ROW_GAP)));
    for (id, tip, flag, key, count) in [
        ("library-pick", "Pick (P)", Flag::Pick, LibraryKey::Pick, marks.picks),
        ("library-reject", "Reject (X)", Flag::Reject, LibraryKey::Reject, marks.rejects),
    ] {
        let active = enabled && count == marks.count;
        let mixed = count > 0 && count < marks.count;
        let tip = if active { "Unflag (U)".into() } else if mixed { format!("{tip} · Mixed flags") } else { tip.to_owned() };
        bar = bar.child(button(mixed).id(id).tooltip(crate::tooltip::tip(tip, t))
            .child(flag_mark(flag, t.tokens.plain, if active { t.paper } else { t.dim }))
            .when(enabled, |d| d.on_click(cx.listener(move |app, _, _, cx| {
                app.library_key(if active { LibraryKey::Unflag } else { key }, cx)
            }))));
    }
    Some(bar.into_any_element())
}

// One row shared by the sidebar actions, view switch, filter and size slider.
pub const TOOLBAR_HEIGHT: f32 = ROW_HEIGHT + 2. * ROW_GAP;
const FILTER_STAR_WIDTH: f32 = 21.;
const FILTER_GAP: f32 = 12.;
// The text groups, five star targets and Reset need this much horizontal space.
// Below it use the existing filter menu so controls never wrap onto a second row.
const INLINE_FILTERS: f32 = 670.;
const COUNT_WIDTH: f32 = 8. * GUTTER;
const VIEW_WIDTH: f32 = ROW_HEIGHT * 2.;

fn view_icon(loupe: bool, ink: gpui::Hsla) -> impl IntoElement {
    gpui::canvas(|_, _, _| {}, move |bounds, _, window, _| {
        let unit = f32::from(bounds.size.width) / 6.;
        let square = |x, y, side| gpui::Bounds::centered_at(
            bounds.center() + gpui::point(px(unit * x), px(unit * y)),
            gpui::size(px(unit * side), px(unit * side)),
        );
        if loupe {
            window.paint_quad(gpui::quad(square(0., 0., 5.), px(unit / 2.), gpui::transparent_black(), px(1.5), ink, Default::default()));
        } else {
            for x in [-1.5, 1.5] {
                for y in [-1.5, 1.5] {
                    window.paint_quad(gpui::fill(square(x, y, 2.), ink));
                }
            }
        }
    }).size(px(scale::MODULE_TITLE))
}

fn view_switch(app: &NegsApp, cx: &mut Context<NegsApp>) -> impl IntoElement + use<> {
    let t = &app.theme;
    let mut buttons = div().flex().flex_shrink_0();
    for (id, label, loupe) in [("library-grid", "Grid (G)", false), ("library-loupe", "Loupe (E)", true)] {
        let active = app.library_view.loupe.shown == loupe;
        let enabled = !loupe || app.model.shelf.selection.current().is_some();
        buttons = buttons.child(div().id(id).size(px(ROW_HEIGHT)).rounded(px(BUTTON_RADIUS))
            .flex().items_center().justify_center().tooltip(crate::tooltip::tip(label, t))
            .when(active, |d| d.bg(t.subtle_active))
            .when(!enabled, |d| d.opacity(negs_app::theme::DISABLED_OPACITY as f32))
            .when(enabled && !active, |d| d.cursor_pointer().hover(|s| s.bg(t.subtle_hover)).on_click(cx.listener(move |app, _, _, cx| {
                if loupe { crate::loupe::show(app); } else { crate::loupe::hide(app); }
                app.after_model_update(cx);
                cx.notify();
            })))
            .child(view_icon(loupe, if active { t.paper } else { t.dim })));
    }
    buttons
}

fn rule(t: &GpuiTheme) -> gpui::Div {
    div().w(px(1.)).h(px(scale::WORD_BUTTON)).bg(t.track).flex_shrink_0()
}

#[derive(Clone, Copy)]
enum Criterion {
    Rating(RatingFilter),
    Flag(FlagFilter),
    Edits(EditsFilter),
    Clear,
}

impl Criterion {
    fn apply(self, filter: &mut Filter) {
        match self {
            Self::Rating(rating) => filter.rating = if filter.rating == rating { RatingFilter::Any } else { rating },
            Self::Flag(flag) => filter.toggle_flag(flag),
            Self::Edits(edits) => filter.toggle_edits(edits),
            Self::Clear => *filter = Filter::default(),
        }
    }
}

/// A direct view of the same filter the grid sentence and filmstrip use.
/// Changing criteria never changes the folders selected in the sidebar.
pub fn filter_bar(app: &NegsApp, window: &Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !app.grid.covers() {
        return None;
    }
    let t = &app.theme;
    let filter = app.model.library_filter();
    let w = f32::from(window.viewport_size().width) as f64;
    let left = app.grid.left();
    let sheet = w - left;
    let available = sheet as f32 - crate::grid::SIZE_SPACE - VIEW_WIDTH - 4. * ROW_GAP;
    let inline = available >= INLINE_FILTERS + COUNT_WIDTH;
    let reading = app.model.reading_facts() && app.model.shelf.library.as_ref().is_some_and(|l| l.wants_facts());
    let shown = app.grid.cells.len();
    let total = if app.model.browsing() { 0 } else { app.model.shelf.library.as_ref().map_or(0, |lib| lib.item_count()) };
    let selected = app.model.shelf.selection.selected().len();
    let mut count = negs_app::sheet_rules::foot(shown, total, selected, filter.active());
    if filter.active() && selected > 0 {
        count.push_str(&format!(" · {selected} selected"));
    }
    if reading {
        count = "Reading photographs…".into();
    }
    // What a move or the folder panel has to say takes the count's place.
    let note = app.model.transfer_line().or_else(|| app.folders.note.as_ref().map(|n| n.0.clone()));
    let compact = available < COUNT_WIDTH + 4. * GUTTER;
    let short = if compact && selected > 0 && !reading { format!("{shown} · {selected} selected") } else { count.clone() };
    let (count, short) = note.map_or((count, short), |note| (note.clone(), note));
    let bar = div().id("library-filter-bar").absolute().left(px(left as f32))
        .right(px(crate::grid::SIZE_SPACE)).bottom_0().h(px(TOOLBAR_HEIGHT))
        .border_t_1().border_color(t.line).bg(t.panel).occlude()
        .flex().items_center().px(px(ROW_GAP)).gap(px(ROW_GAP))
        .font(t.ui_font(FontWeight::NORMAL)).text_size(px(scale::STATUS)).text_color(t.dim)
        .child(view_switch(app, cx))
        .child(div().id("library-count").flex_1().min_w_0().truncate().tooltip(crate::tooltip::tip(count, t)).child(short));
    if !inline {
        let label = render_row_value("Filters", t.serif_spec(scale::WORD_BUTTON, 400., false),
            if filter.active() { t.paper } else { t.label }, filter.active(), t, window);
        return Some(bar.child(div().id("library-filters").flex_shrink_0().cursor_pointer().flex().gap(px(ROW_GAP)).items_center()
            .h(px(ROW_HEIGHT)).px(px(ROW_GAP)).rounded(px(BUTTON_RADIUS)).hover(|s| s.bg(t.subtle_hover))
            .child(label).child(disclosure(false, t.dim))
            .on_click(cx.listener(|app, e: &gpui::ClickEvent, _, cx| app.open_filter_menu(e.position(), cx))))
            .into_any_element());
    }
    let group = || div().flex().items_center().justify_center().flex_shrink_0().h(px(ROW_HEIGHT));
    // Use the same face and hit area in both states. The theme's underline
    // indicates selection without moving the next button under the pointer.
    let button = |id: &'static str, label: &'static str, tip: &'static str, active: bool, criterion: Criterion| {
        let reset = matches!(criterion, Criterion::Clear);
        let enabled = !reset || filter.active();
        let value = render_row_value(label, t.serif_spec(scale::WORD_BUTTON, 400., reset), if active { t.paper } else { t.label }, active, t, window);
        group()
            .id(id)
            .px(px(ROW_GAP))
            .rounded(px(BUTTON_RADIUS))
            .whitespace_nowrap()
            .tooltip(crate::tooltip::tip(tip, t))
            .when(!enabled, |d| d.opacity(negs_app::theme::DISABLED_OPACITY as f32))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(t.subtle_hover)).on_click(cx.listener(move |app, _, _, cx| change_filter(app, criterion, cx))))
            .child(value)
    };
    let mut flags = group();
    for (id, flag, label) in
        [("show-picks", FlagFilter::Pick, "Picks"), ("show-unflagged", FlagFilter::Unflagged, "Unflagged"), ("show-rejects", FlagFilter::Reject, "Rejected")]
    {
        flags = flags.child(button(id, label, label, filter.flags.contains(&flag), Criterion::Flag(flag)));
    }
    let mut rating = group().pl(px(ROW_GAP)).child(div().relative().top(px(-1.)).text_color(t.dim).mr(px(5.)).child("Min"));
    for i in 1..=5 {
        let active = matches!(filter.rating, RatingFilter::AtLeast(n) if i <= n);
        let color = if active { t.paper } else { t.dim };
        let hover = t.subtle_hover;
        let label = match i {
            1 => "1 star or higher".to_string(),
            5 => "5 stars".to_string(),
            _ => format!("{i} stars or higher"),
        };
        rating = rating.child(
            group()
                .id(("filter-star", i as usize))
                .w(px(FILTER_STAR_WIDTH))
                .cursor_pointer()
                .text_color(color)
                .when(active, |d| d.bg(t.subtle_active))
                .hover(move |s| s.bg(hover))
                .tooltip(crate::tooltip::tip(label, t))
                .child(star(t, i, color, active))
                .on_click(cx.listener(move |app, _, _, cx| change_filter(app, Criterion::Rating(RatingFilter::AtLeast(i)), cx))),
        );
    }
    rating = rating
        .child(button("show-unrated", "Unrated", "Unrated only", filter.rating == RatingFilter::Unrated, Criterion::Rating(RatingFilter::Unrated)).ml(px(4.)));
    let edits = group()
        .child(button("show-edited", "Edited", "Edited only", filter.edits == EditsFilter::Edited, Criterion::Edits(EditsFilter::Edited)))
        .child(button("show-unedited", "Unedited", "Unedited only", filter.edits == EditsFilter::Unedited, Criterion::Edits(EditsFilter::Unedited)));
    let reset = button("clear-filters", "Reset", "Clear all filters", false, Criterion::Clear);

    let controls = div().flex().items_center().flex_shrink_0().gap(px(FILTER_GAP))
        .child(flags).child(rule(t)).child(rating).child(rule(t)).child(edits).child(rule(t)).child(reset);
    let bar = bar.child(controls);
    Some(bar.into_any_element())
}

fn change_filter(app: &mut NegsApp, criterion: Criterion, cx: &mut Context<NegsApp>) {
    let mut filter = app.model.library_filter();
    criterion.apply(&mut filter);
    app.model.set_library_filter(filter);
    app.after_model_update(cx);
    cx.notify();
}

fn icon(icon: Icon, color: gpui::Hsla) -> gpui::Canvas<()> {
    gpui::canvas(|_, _, _| {}, move |b, _, window, _| paint_icon(window, icon, b.center(), color))
}

fn disclosure(closed: bool, color: gpui::Hsla) -> impl IntoElement {
    icon(if closed { Icon::Closed } else { Icon::Open }, color).size(px(FOLDER_INDENT))
}

fn flag_mark(flag: Flag, plain: bool, color: gpui::Hsla) -> impl IntoElement {
    let mark = match flag {
        Flag::Pick => Icon::Pick { plain },
        Flag::Reject => Icon::Reject { plain },
    };
    icon(mark, color).size(px(scale::VALUE))
}

fn star(t: &GpuiTheme, i: u8, color: gpui::Hsla, active: bool) -> AnyElement {
    let mark = if t.tokens.plain { Icon::PlainStar { filled: active } } else { Icon::Star(i as usize - 1) };
    icon(mark, color).size_full().into_any_element()
}

/// Without a photograph or a grid the column stands on its own.
pub fn home(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !app.model.prefs.use_library || app.model.source.is_some() || app.grid.shown {
        return None;
    }
    let size = window.viewport_size();
    let (w, h) = (f32::from(size.width) as f64, f32::from(size.height) - crate::titlebar::TITLEBAR_HEIGHT);
    let column = column(app, width(app, w), h as f64, window, cx);
    Some(div().absolute().left_0().top(px(crate::titlebar::TITLEBAR_HEIGHT)).child(column).into_any_element())
}

/// The column beside the grid, `width` × `height`.
pub fn column(app: &mut NegsApp, width: f64, height: f64, window: &mut Window, cx: &mut Context<NegsApp>) -> AnyElement {
    // Folding away, it still shows what it did.
    let shown = side(app).unwrap_or(app.library_view.drawn);
    app.library_view.drawn = shown;
    let t = &app.theme;
    let tabs_height = tabs_height(app);
    let mut tabs = div().h(px(TABS)).flex_shrink_0().flex().items_center().px(px(GUTTER)).gap(px(GUTTER));
    for (id, label, tip, tab) in
        [("side-library", "Library", "The photographs you imported", Side::Library), ("side-folders", "Folders", "The folders on your disks", Side::Folders)]
    {
        // Home has no grid for a folder to open in.
        if tab == Side::Folders && !app.grid.shown {
            continue;
        }
        let active = tab == shown;
        let hover = t.label;
        tabs = tabs.child(
            div()
                .id(id)
                .text_color(if active { t.paper } else { t.dim })
                .when(!active, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.text_color(hover))
                        .tooltip(crate::tooltip::tip(tip, t))
                        .on_click(cx.listener(move |app, _, window, cx| crate::folders::show(app, Some(tab), window, cx)))
                })
                .font(t.serif_spec(scale::TAB, 600., false).0)
                .text_size(px(t.serif_spec(scale::TAB, 600., false).1))
                .child(label),
        );
    }
    let (ground, line) = (t.panel, t.line);
    let height = (height - tabs_height as f64).max(0.);
    let list = match shown {
        Side::Library => library_side(app, width as f32, window, cx).into_any_element(),
        Side::Folders => crate::folders::render(app, width, height, window, cx),
    };
    div()
        .id("library-sidebar")
        .relative()
        .w(px(width as f32))
        .h(px(height as f32 + tabs_height))
        .bg(ground)
        .occlude()
        .children((tabs_height > 0.).then_some(tabs))
        .child(div().h(px(height as f32)).child(list))
        .child(div().absolute().top_0().left_0().right_0().h(px(1.)).bg(line))
        .child(div().absolute().top_0().bottom_0().right_0().w(px(1.)).bg(line))
        .into_any_element()
}

fn library_side(app: &NegsApp, w: f32, window: &Window, cx: &mut Context<NegsApp>) -> impl IntoElement + use<> {
    let t = &app.theme;
    let view = &app.library_view;
    let enabled = !view.busy && app.model.ready;
    let library = app.model.shelf.library.as_ref();
    let has_library = library.is_some() || view.saved;
    let active = library.is_some_and(|l| l.imports().is_some() && l.folders().is_empty() && !l.in_collection());
    let nav = row(t, active)
        .id("all-photographs")
        .mt(px(GUTTER / 2.))
        .mb(px(NAV_MARGIN))
        .when(!has_library, |d| d.opacity(negs_app::theme::DISABLED_OPACITY as f32))
        .child(render_row_value("All Photographs", t.serif_spec(scale::VALUE, 400., false), if active { t.paper } else { t.label }, active, t, window))
        .when(app.model.browsing_imports(), |d| {
            d.child(div().flex_1()).child(div().text_color(t.dim).child(library.map_or(0, |l| l.files().len()).to_string()))
        })
        .when(has_library, |d| {
            d.cursor_pointer().on_click(cx.listener(|app, _, _, cx| {
                app.library_view.anchor = None;
                show(app, BTreeSet::new(), cx);
            }))
        });
    let export = !view.busy && app.grid.shown && !app.model.shelf.selection.selected().is_empty() && app.model.can_export_any();
    let import_button = if let Some((progress, count)) = &view.moving {
        let done = progress.completed.load(Ordering::Relaxed);
        let progress = progress.clone();
        primary_button("library-cancel-move", format!("Cancel {done}/{count}"), true, t, cx)
            .tooltip(crate::tooltip::tip("Moving photographs. Cancel puts them back", t))
            .on_click(move |_, _, _| progress.cancel.store(true, Ordering::Relaxed))
    } else {
        let title = if view.busy { "Loading…" } else { "Import…" };
        primary_button("library-import", title, enabled, t, cx).when(enabled, |d| d.on_click(cx.listener(|app, _, _, cx| prompt(app, cx))))
    };
    // One primary action: the same button in outline.
    let export_button = primary_button("library-export", "Export…", export, t, cx)
        .bg(gpui::transparent_black()).border_1().border_color(t.track).text_color(t.paper)
        .when(export, |d| d.on_click(cx.listener(|app, _, _, cx| crate::export_card::open(app, true, cx))));

    div()
        .size_full()
        .flex()
        .flex_col()
        .font(t.ui_font(FontWeight::NORMAL))
        .text_size(px(scale::ROW_LABEL))
        .text_color(t.label)
        .children(view.search.as_ref().filter(|_| can_find(app)).map(|field| {
            div().px(px(GUTTER)).pt(px(SECTION_PAD)).child(search_field(app, field, w - 2. * GUTTER - 1., window, cx))
        }))
        .child(nav)
        .when(app.model.browsing_imports() && !view.last.is_empty(), |d| {
            d.child(row(t, library.is_some_and(|l| l.in_collection())).id("last-import").cursor_pointer()
                .on_mouse_down(gpui::MouseButton::Right, cx.listener(|app, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    app.open_folder_menu(None, event.position, cx);
                })).child("Last Import").on_click(cx.listener(
                |app, _, _, cx| {
                    app.model.stop_browsing();
                    app.model.browse_collection(app.library_view.last.clone());
                    app.grid.set_scroll(0.);
                    app.after_model_update(cx);
                    cx.notify();
                },
            )))
        })
        .child(div().px(px(GUTTER)).pt(px(SECTION_TOP)).pb(px(SECTION_PAD)).border_t_1().border_color(t.line).child(tracked_section_title(
            "Folders".into(),
            false,
            t,
            window,
        )))
        .child(folder_list(app, cx))
        .child(
            div().h(px(TOOLBAR_HEIGHT)).flex_shrink_0().flex().items_center().px(px(ROW_GAP)).gap(px(ROW_GAP))
                .border_t_1().border_color(t.line)
                .child(div().flex_1().min_w_0().child(import_button))
                .child(div().flex_1().min_w_0().child(export_button))
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quitting_waits_for_the_files_on_the_move() {
        let (progress, (done, finished)) = (Arc::new(Progress::default()), mpsc::channel());
        let mut view = LibraryView { writing: Some((progress.clone(), finished)), ..Default::default() };
        let put_back = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let back = put_back.clone();
        std::thread::spawn(move || {
            let _done = done;
            while !progress.cancel.load(Ordering::Relaxed) {
                std::thread::yield_now();
            }
            back.store(true, Ordering::Relaxed);
        });
        view.settle();
        assert!(put_back.load(Ordering::Relaxed));
        view.settle();
    }

    #[test]
    fn marks_follow_the_whole_selection() {
        use negs_library::Summary;
        let pick = Summary { rating: 5, flag: Some(Flag::Pick), ..Default::default() };
        let reject = Summary { rating: 2, flag: Some(Flag::Reject), ..Default::default() };
        assert_eq!(Marks::of(std::iter::empty()), Marks::default());
        let uniform = Marks::of([pick.clone(), pick.clone()].into_iter());
        assert_eq!((uniform.min, uniform.max, uniform.picks), (5, 5, 2));
        let mixed = Marks::of([pick, reject].into_iter());
        assert_eq!((mixed.min, mixed.max, mixed.picks, mixed.rejects, mixed.count), (2, 5, 1, 1, 2));
    }

    #[test]
    fn filter_controls_combine_and_toggle_independently() {
        let mut f = Filter::default();
        let stars = Criterion::Rating(RatingFilter::AtLeast(3));
        let picks = Criterion::Flag(FlagFilter::Pick);
        stars.apply(&mut f);
        picks.apply(&mut f);
        Criterion::Edits(EditsFilter::Edited).apply(&mut f);
        assert_eq!(f.rating, RatingFilter::AtLeast(3));
        assert!(f.flags.contains(&FlagFilter::Pick));
        stars.apply(&mut f);
        picks.apply(&mut f);
        assert_eq!(f, Filter { edits: EditsFilter::Edited, ..Default::default() });
        Criterion::Clear.apply(&mut f);
        assert!(!f.active());
    }
}
