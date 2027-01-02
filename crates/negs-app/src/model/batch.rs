//! Running a batch export (the Mac's `exportBatch` and `runBatch`): each
//! photograph of the grid's selection with its edits as they were when
//! Export was chosen, one after another, on a worker thread (a contact
//! sheet's two at once, where the machine can: `workers`). A photograph
//! whose Match camera brightness isn't solved for its edits is solved just
//! before it exports, in the batch's own helper, as opening it would solve
//! it (the match cache too), and the match is stored with its edits. The
//! journal keeps an unfinished batch for the next launch.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

use crate::host;
use super::{Model, Output, dirty, is_raw, library_map as map};
use crate::batch::{self, Existing, Item, Journal, Options, Run, SheetMarks, Status};
use crate::engine::{self, EngineClient, EnginePaths, ExportHandle, ExportRequest};
use crate::state::{self, EditState};
use crate::json as js;
use negs_library::Version;

/// What the UI thread holds of a running batch's worker.
#[derive(Default)]
pub struct Control {
    cancelled: AtomicBool,
    closing: AtomicBool,
    /// The exporters running now.
    exports: Mutex<Vec<ExportHandle>>,
}

impl Control {
    fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) || self.closing.load(Ordering::SeqCst)
    }
    fn stop(&self, closing: bool) {
        if closing {
            self.closing.store(true, Ordering::SeqCst);
        } else {
            self.cancelled.store(true, Ordering::SeqCst);
        }
        for handle in &*self.exports.lock().unwrap() {
            handle.cancel();
        }
    }
    /// Runs `export` with a handle that `stop` cancels meanwhile.
    fn exporting<T>(&self, export: impl FnOnce(&ExportHandle) -> T) -> T {
        let handle = ExportHandle::default();
        self.exports.lock().unwrap().push(handle.clone());
        if self.stopped() {
            handle.cancel();
        }
        let outcome = export(&handle);
        self.exports.lock().unwrap().retain(|h| !h.is(&handle));
        outcome
    }
}

/// What a batch photograph's match is solved with, from the open editor.
#[derive(Clone)]
struct Setup {
    plugins: Arc<crate::plugin::PluginManager>,
    paths: EnginePaths,
    scratch: PathBuf,
    /// The defaults' Prep and print exposure: the solve's own exposure.
    prep: Value,
    print_exposure: Value,
    /// The preview's colour space, which the solve request carries as the
    /// open photograph's does, so the match cache serves both.
    preview_space: String,
    stamp: Option<String>,
}

impl Setup {
    fn solving(&self) -> Solving {
        Solving { prep: self.prep.clone(), print_exposure: self.print_exposure.clone(), preview_space: self.preview_space.clone(), stamp: self.stamp.clone() }
    }
}

/// What a match solve away from the open photograph asks with, as opening
/// it would: the defaults' Prep and print exposure (the solve's own
/// exposure), the preview's colour space and the engine's stamp, so the
/// match cache serves both.
pub(super) struct Solving {
    pub prep: Value,
    pub print_exposure: Value,
    pub preview_space: String,
    pub stamp: Option<String>,
}

impl Model {
    /// The solve's settings for a photograph that isn't open (`Solving`).
    pub(super) fn solving(&mut self) -> Solving {
        Solving {
            prep: js::get(&self.defaults, "prep").clone(),
            print_exposure: js::get(&self.defaults, "enlarger.print_exposure").clone(),
            preview_space: self.preview_space().to_string(),
            stamp: self.match_engine_stamp(),
        }
    }

    /// What Export acts on: the grid's selection, else the open photograph.
    /// Those without a film stay out (`export_left_out`), unless it's their
    /// camera JPEG that is exported.
    pub fn export_targets(&self) -> Vec<negs_library::Item> {
        self.exportable(self.rating_targets())
    }

    /// What Open in Lightroom acts on: it always gets them developed.
    pub fn develop_targets(&self) -> Vec<negs_library::Item> {
        self.with_film(self.rating_targets())
    }

    pub fn develop_left_out(&self) -> usize {
        self.rating_targets().len() - self.develop_targets().len()
    }

    fn exportable(&self, mut items: Vec<negs_library::Item>) -> Vec<negs_library::Item> {
        items.retain(|i| self.has_film(i) || self.exports_jpeg(i));
        items
    }

    /// The version kept of `item` includes its camera JPEG.
    fn exports_jpeg(&self, item: &negs_library::Item) -> bool {
        self.version(item).is_some_and(Version::jpeg)
    }

    /// How many of `targets` an export develops, and how many camera JPEGs
    /// it writes.
    pub fn export_counts(&self, targets: &[negs_library::Item]) -> (usize, usize) {
        let raws = targets.iter().filter(|i| self.has_film(i) && self.version(i).is_none_or(Version::raw)).count();
        (raws, targets.iter().filter(|i| self.exports_jpeg(i)).count())
    }

    fn with_film(&self, mut items: Vec<negs_library::Item>) -> Vec<negs_library::Item> {
        items.retain(|i| self.has_film(i));
        items
    }

    /// How many of what Export acts on stay out, for want of a film.
    pub fn export_left_out(&self) -> usize {
        self.rating_targets().len() - self.export_targets().len()
    }

    /// The same of the contact sheet.
    pub fn sheet_left_out(&self) -> usize {
        self.sheet_candidates().iter().filter(|i| !self.has_film(i)).count()
    }

    /// Export is a single export: the edit view's photograph, or the open
    /// one alone selected in the grid, unless its camera JPEG goes too.
    pub fn exports_single(&self) -> bool {
        if self.acting_on_others() {
            return false;
        }
        !self.shelf.in_grid || self.library_item().is_some_and(|open| !self.exports_jpeg(&open) && self.export_targets() == [open])
    }

    pub fn batch_running(&self) -> bool {
        self.batch.as_ref().is_some_and(|b| b.running)
    }

    /// One exporter at a time: not during a single export either.
    pub fn can_start_batch(&self) -> bool {
        !self.closing && !self.moving() && !self.batch_running() && !self.exporting && !self.saving && self.ready && self.has_catalog() && self.engine.is_some() && !self.cropping()
    }

    /// Whether File › Export can start now, single or batch.
    pub fn can_export_any(&self) -> bool {
        if self.batch_running() {
            return false;
        }
        if self.exports_single() { self.can_export() } else { self.can_start_batch() && !self.export_targets().is_empty() }
    }

    /// "Export Photograph…", or "Export 12 Photographs…" for a grid selection.
    pub fn export_title(&self) -> String {
        let count = if self.exports_single() { 1 } else { self.export_targets().len() };
        if count > 1 { format!("Export {count} Photographs…") } else { "Export Photograph…".into() }
    }

    /// What a contact sheet shows: the grid's selection, if it's more than
    /// one photograph, else every photograph the filter shows, in the
    /// grid's order. Those without a film stay out.
    pub fn sheet_targets(&self) -> Vec<negs_library::Item> {
        self.with_film(self.sheet_candidates())
    }

    fn sheet_candidates(&self) -> Vec<negs_library::Item> {
        let chosen = self.rating_targets();
        if chosen.len() > 1 { chosen } else { self.shown_items() }
    }

    pub fn can_export_sheet(&self) -> bool {
        self.can_start_batch() && !self.sheet_targets().is_empty()
    }

    /// Use the selected folder's name, or the whole Library.
    pub fn sheet_heading(&self) -> String {
        let Some(library) = &self.shelf.library else { return String::new() };
        let Some(folder) = library.single_folder() else { return "Library".into() };
        folder.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// Starts a contact sheet of `targets`, saved as `output`: each is
    /// developed with its edits as they are now, then laid out.
    pub fn export_sheet(&mut self, mut targets: Vec<negs_library::Item>, output: PathBuf, options: negs_sheet::Options) {
        // Rejects left off aren't developed at all.
        if let (false, Some(library)) = (options.rejects, &self.shelf.library) {
            targets.retain(|t| library.summary(t).flag != Some(negs_library::Flag::Reject));
        }
        if targets.is_empty() {
            self.error = Some("Every photograph here is rejected, and rejected photographs are left off.".into());
            self.mark(dirty::ERROR);
            return;
        }
        let sheet = batch::Sheet { options, output, title: self.sheet_heading(), date: negs_sheet::today(), written: vec![], reason: None };
        let options = sheet.batch_options(self.prefs.export_engine.clone(), self.prefs.low_memory_export);
        let folder = sheet_frames_folder();
        // A sheet before it, unfinished, is forgotten with its frames.
        let _ = std::fs::remove_dir_all(&folder);
        if let Err(error) = std::fs::create_dir_all(&folder) {
            self.error = Some(format!("The contact sheet couldn’t start ({error})."));
            self.mark(dirty::ERROR);
            return;
        }
        self.export_batch(targets, folder, options, None);
    }

    /// Each target's edits as they are now, and the name it gets. A RAW with
    /// its camera JPEG gives the version kept, or both, one after the other.
    pub fn batch_items(&self, targets: &[negs_library::Item], options: &Options) -> Vec<Item> {
        let Some(library) = &self.shelf.library else { return vec![] };
        let open = self.library_item().filter(|_| self.source.is_some());
        let limit = self.prefs.limits_preview();
        let previous = library.state().cloned().unwrap_or_else(negs_library::EditState::empty);
        // A sheet and Lightroom get every photograph developed.
        let plain = options.sheet.is_none() && options.lightroom.is_none();
        let mut items: Vec<Item> = targets
            .iter()
            .flat_map(|target| {
                let raw = is_raw(&target.photo);
                let title = library.name(target);
                let mut item = Item {
                    photo: target.photo.clone(),
                    variant: target.variant.clone(),
                    title: title.clone(),
                    state: self.state.clone(),
                    needs_match: false,
                    stores_match: false,
                    rating: if options.sheet.is_some() { None } else { negs_library::xmp::export_rating(&library.summary(target)) },
                    file_name: String::new(),
                    size: None,
                    look: None,
                    status: Status::Waiting,
                    reason: None,
                    written: None,
                    camera_jpeg: None,
                    marks: None,
                };
                let matchable =
                    |s: &EditState| s.brightness_match.is_some() && (raw || js::string(s.value("io.input_interpretation.mode")) == "auto");
                if open.as_ref() == Some(target) {
                    // As on screen, its match settled.
                    let size = if self.image.is_some() { self.image_size } else { self.placeholder_size };
                    item.size = (!size.is_zero()).then_some((size.width, size.height));
                } else if let Some(stored) = library.export_edits(target) {
                    match map::from_library(&stored.state, limit) {
                        Ok(state) => item.state = state,
                        Err(error) => {
                            item.status = Status::Failed;
                            item.reason = Some(format!("Edited with settings this version of Negs can’t read ({error})."));
                        }
                    }
                    item.needs_match = !stored.match_solved && matchable(&item.state);
                    item.stores_match = true;
                    item.look = Some(stored.look);
                    if item.state.developer.is_none() && !stored.missing.is_empty() {
                        item.status = Status::Failed;
                        item.reason = Some(format!("Edited with {}, which this version of Negs doesn’t have.", stored.missing.join(" and ")));
                    }
                } else {
                    // Never edited: as opening it now would show it.
                    let fresh = library.defaults().new_state_of(&target.photo, &previous);
                    if let Ok(state) = map::from_library(&fresh, limit) {
                        item.state = state;
                    }
                    item.needs_match = matchable(&item.state);
                }
                if item.state.developer.is_some() {
                    item.needs_match = false;
                    item.stores_match = false;
                }
                item.file_name = options.file_name(&batch::batch_name(&target.photo, &title), &self.development_filename(&item.state));
                if options.sheet.is_some() {
                    let film = self.development_label(&item.state).0;
                    item.marks = Some(SheetMarks::of(&library.summary(target), film));
                }
                let jpeg = library.camera_jpeg(&target.photo).filter(|_| plain && self.exports_jpeg(target));
                let raw = jpeg.is_none() || (self.has_film(target) && self.version(target).is_some_and(Version::raw));
                let jpeg = jpeg.map(|jpeg| camera_item(&item, jpeg, raw, options));
                raw.then_some(item).into_iter().chain(jpeg)
            })
            .collect();
        if options.sheet.is_some() {
            // Frames by their place on the sheet: names from users needn't
            // be files' here.
            for (index, item) in items.iter_mut().enumerate() {
                item.file_name = format!("frame-{:04}.jpg", index + 1);
            }
            return items;
        }
        let names = batch::unique(&items.iter().map(|i| i.file_name.clone()).collect::<Vec<_>>());
        for (item, name) in items.iter_mut().zip(names) {
            item.file_name = name;
        }
        items
    }

    /// Starts exporting `targets` to `folder` with their edits as they are
    /// now, once the open photograph's match has settled if it is one of
    /// them. `named` names a batch of one.
    pub fn export_batch(&mut self, targets: Vec<negs_library::Item>, folder: PathBuf, options: Options, named: Option<String>) {
        // Its camera JPEG alone doesn't wait for the develop.
        let plain = options.sheet.is_none() && options.lightroom.is_none();
        let open_is_target = self.library_item().is_some_and(|open| targets.contains(&open) && !(plain && self.version(&open) == Some(Version::Jpeg)));
        let start = move |model: &mut Model| {
            model.start_export_batch(&targets, folder, options, named);
        };
        if open_is_target { self.after_brightness(Output::Export, start) } else { start(self) }
    }

    fn start_export_batch(&mut self, targets: &[negs_library::Item], folder: PathBuf, options: Options, named: Option<String>) -> bool {
        let developed = options.sheet.is_some() || options.lightroom.is_some();
        // An edit just made decides the version.
        self.library_save();
        let targets = if developed { self.with_film(targets.to_vec()) } else { self.exportable(targets.to_vec()) };
        if !self.can_start_batch() || targets.is_empty() {
            return false;
        }
        let mut items = self.batch_items(&targets, &options);
        if let (Some(named), [item]) = (named, items.as_mut_slice()) {
            item.file_name = named;
        }
        // Replacing a photograph's own file is refused, as for a single export.
        if options.existing == Existing::Replace && items.iter().any(|i| i.is_own_file(&folder.join(&i.file_name))) {
            self.error = Some("Choose a different folder or file name to preserve the original photographs.".into());
            self.mark(dirty::ERROR);
            return false;
        }
        self.start_batch(Journal::new(folder, options, items))
    }

    fn start_batch(&mut self, journal: Journal) -> bool {
        if !self.can_start_batch() {
            return false;
        }
        self.batch = Some(Run { journal, current: None, running: false, cancelled: false });
        self.launch_batch();
        true
    }

    fn launch_batch(&mut self) {
        let (Some(run), Some(engine), Some(paths)) = (self.batch.as_mut(), self.engine.clone(), self.paths.clone()) else { return };
        run.running = true;
        run.cancelled = false;
        let journal = run.journal.clone();
        let _ = journal.write(&self.batch_journal);
        let control = Arc::new(Control::default());
        self.batch_control = Some(control.clone());
        let setup = Setup {
            plugins: Arc::new(self.plugins.snapshot()),
            paths,
            scratch: engine.directory().to_path_buf(),
            prep: js::get(&self.defaults, "prep").clone(),
            print_exposure: js::get(&self.defaults, "enlarger.print_exposure").clone(),
            preview_space: self.preview_space().to_string(),
            stamp: self.match_engine_stamp(),
        };
        self.status = String::new();
        self.mark(dirty::STATUS | dirty::CHROME | dirty::STRIP);
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            run_batch(journal, setup, control);
        });
    }

    /// One photograph began (`index`), or ended (`item`).
    fn batch_progress(&mut self, index: usize, item: Option<Item>) {
        let path = self.batch_journal.clone();
        let Some(run) = self.batch.as_mut() else { return };
        match item {
            None => run.current = Some(index),
            Some(item) => {
                // A match solved for stored edits is stored with them.
                if item.stores_match && item.needs_match && item.status == Status::Done {
                    store_match(self, &item);
                }
                let Some(run) = self.batch.as_mut() else { return };
                if let Some(slot) = run.journal.items.get_mut(index) {
                    *slot = item;
                }
                let _ = run.journal.write(&path);
            }
        }
        self.mark(dirty::STATUS | dirty::STRIP);
        host::batch_refresh();
    }

    /// The worker is done: everything exported, cancelled, or quitting.
    fn batch_ended(&mut self) {
        self.batch_control = None;
        if self.closing {
            // The journal stays for the next launch.
            return;
        }
        let Some(run) = self.batch.as_mut() else { return };
        run.running = false;
        run.current = None;
        Journal::remove(&self.batch_journal);
        if run.sheet().is_some_and(|s| !s.written.is_empty() || run.cancelled) {
            let _ = std::fs::remove_dir_all(&run.journal.destination);
        }
        let run = self.batch.as_ref().unwrap();
        self.status = run.finished_words();
        crate::trace::event("batch_finished", || json!({"exported": run.exported(), "failed": run.failures().len(), "skipped": run.skipped(), "cancelled": run.cancelled}));
        let lightroom = run.journal.options.lightroom.as_deref().map(crate::lightroom::Kind::from_key);
        let written: Vec<PathBuf> = run.journal.items.iter().filter(|i| i.status == Status::Done).filter_map(|i| i.written.clone()).collect();
        let (failed, cancelled) = (run.failures().len(), run.cancelled);
        if !run.needs_attention() && !self.batch_popover_shown {
            self.batch = None;
        }
        self.mark(dirty::STATUS | dirty::CHROME | dirty::STRIP);
        host::batch_refresh();
        if let Some(kind) = lightroom {
            self.lightroom_batch_finished(kind, written, failed, cancelled);
        }
    }

    /// The worker laid out the sheet: what it wrote, or why it couldn't.
    fn sheet_made(&mut self, outcome: Result<Vec<PathBuf>, String>) {
        let path = self.batch_journal.clone();
        let Some(sheet) = self.batch.as_mut().and_then(|r| r.journal.options.sheet.as_mut()) else { return };
        match outcome {
            Ok(written) => (sheet.written, sheet.reason) = (written, None),
            Err(reason) => (sheet.written, sheet.reason) = (vec![], Some(reason)),
        }
        if let Some(run) = &self.batch {
            let _ = run.journal.write(&path);
        }
    }

    pub fn cancel_batch(&mut self) {
        if let (Some(run), Some(control)) = (self.batch.as_mut(), &self.batch_control) {
            if run.running {
                run.cancelled = true;
                control.stop(false);
                self.mark(dirty::STATUS);
            }
        }
    }

    /// At quit: the exporter stops, and the journal stays.
    pub(super) fn stop_batch_for_quit(&mut self) {
        if let Some(control) = &self.batch_control {
            control.stop(true);
        }
    }

    /// The failed photographs again.
    pub fn retry_batch(&mut self) {
        if self.closing || !self.can_start_batch() {
            return;
        }
        let Some(run) = self.batch.as_mut().filter(|r| !r.running) else { return };
        for item in &mut run.journal.items {
            if item.status == Status::Failed {
                item.status = Status::Waiting;
                item.reason = None;
            }
        }
        if run.journal.remaining() > 0 {
            self.launch_batch();
        }
    }

    /// Forgets a finished batch, once its popover is closed.
    pub fn clear_batch(&mut self) {
        if !self.batch_running() {
            self.batch = None;
            self.mark(dirty::STATUS | dirty::STRIP);
        }
    }

    /// The batch's files, or its folder.
    pub fn batch_written(&self) -> (PathBuf, Vec<PathBuf>) {
        let Some(run) = &self.batch else { return (PathBuf::new(), vec![]) };
        if let Some(sheet) = run.sheet() {
            let folder = sheet.output.parent().map(PathBuf::from).unwrap_or_default();
            return (folder, sheet.written.iter().filter(|p| p.exists()).cloned().collect());
        }
        let written = run.journal.items.iter().filter_map(|i| i.written.clone()).filter(|p| p.exists()).collect();
        (run.journal.destination.clone(), written)
    }

    /// A batch the last session didn't finish: its journal, unless there's
    /// nothing left (then it goes).
    pub fn unfinished_batch(&self) -> Option<Journal> {
        if self.batch.is_some() || self.closing {
            return None;
        }
        let journal = Journal::read(&self.batch_journal)?;
        if journal.remaining() == 0 {
            Journal::remove(&self.batch_journal);
            return None;
        }
        Some(journal)
    }

    /// Resumes it (Resume), or forgets it (Discard). False if it couldn't start yet.
    pub fn resume_batch(&mut self, journal: Journal, resume: bool) -> bool {
        if !resume {
            Journal::remove(&self.batch_journal);
            if journal.options.sheet.is_some() {
                let _ = std::fs::remove_dir_all(&journal.destination);
            }
            return true;
        }
        if self.start_batch(journal) {
            return true;
        }
        self.error = Some("The export couldn’t resume yet. Try again once Negs has started.".into());
        self.mark(dirty::ERROR);
        false
    }
}

/// The camera's JPEG of `raw`, exported beside it (`both`) or instead.
fn camera_item(raw: &Item, jpeg: &std::path::Path, both: bool, options: &Options) -> Item {
    let name = batch::batch_name(&raw.photo, &raw.title);
    let title = jpeg.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() + raw.title.strip_prefix(&super::file_name(&raw.photo)).unwrap_or_default();
    let mut file_name = options.file_name(&name, batch::CAMERA);
    // A name without `{film}` says nothing of which is which.
    if both && file_name == options.file_name(&name, &raw.state.film) {
        file_name = options.file_name(&format!("{name}_{}", batch::CAMERA), batch::CAMERA);
    }
    Item {
        title,
        file_name,
        camera_jpeg: Some(jpeg.to_path_buf()),
        needs_match: false,
        stores_match: false,
        size: None,
        look: None,
        status: Status::Waiting,
        reason: None,
        ..raw.clone()
    }
}

/// Stores a batch photograph's solved match with its edits, if they're
/// still the ones it was solved for (`store_solved_match`).
fn store_match(model: &mut Model, item: &Item) {
    let (Some(library), Some(look)) = (model.shelf.library.as_mut(), item.look.as_deref()) else { return };
    let target = item.library_item();
    if library.store_solved_match(&target, look, &map::to_library(&item.state)) {
        model.mark(dirty::STRIP);
    }
}

/// A photograph whose file is at least this large develops alone: reading
/// it takes most of a frame's memory (a second exporter adds about 1.1 GB at
/// 24 MP), so two of 100 MP could fill a 16 GB machine.
const DEVELOPS_ALONE: u64 = 80 << 20;

/// How many photographs develop at once: a contact sheet's two where the
/// shell says the machine can (a third gains nothing), any other batch's
/// one, whose exports are the size of the photograph.
fn workers(options: &Options, waiting: usize) -> usize {
    if options.sheet.is_none() || options.low_memory {
        return 1;
    }
    host::sheet_developers().clamp(1, 2).min(waiting.max(1))
}

/// The worker: what's waiting, in order.
fn run_batch(journal: Journal, setup: Setup, control: Arc<Control>) {
    let helper: Mutex<Option<EngineClient>> = Mutex::new(None);
    let generation = AtomicU64::new(0);
    let items = Mutex::new(journal.items.clone());
    let waiting: Vec<usize> = journal.items.iter().enumerate().filter(|(_, i)| i.status == Status::Waiting).map(|(index, _)| index).collect();
    let next = AtomicUsize::new(0);
    // Held shared by a photograph, whole by one that develops alone.
    let room = RwLock::new(());
    let work = || {
        let plugin_pool = crate::plugin::PluginPool::open();
        while !control.stopped() {
            let Some(&index) = waiting.get(next.fetch_add(1, Ordering::SeqCst)) else { break };
            let item = journal.items[index].clone();
            let large = std::fs::metadata(&item.photo).is_ok_and(|m| m.len() >= DEVELOPS_ALONE);
            let _alone = large.then(|| room.write().unwrap());
            let _beside = (!large).then(|| room.read().unwrap());
            if control.stopped() {
                break;
            }
            host::post(move |model: &mut Model| model.batch_progress(index, None));
            let done = export_item(item, &journal, &setup, &control, &helper, &generation, &plugin_pool);
            // Cancelled, or quitting: it stays waiting.
            if done.status == Status::Waiting {
                break;
            }
            items.lock().unwrap()[index] = done.clone();
            host::post(move |model: &mut Model| model.batch_progress(index, Some(done)));
        }
        plugin_pool.stop_all();
    };
    std::thread::scope(|scope| {
        for _ in 1..workers(&journal.options, waiting.len()) {
            scope.spawn(work);
        }
        work();
    });
    let items = items.into_inner().unwrap();
    if let Some(helper) = helper.into_inner().unwrap() {
        helper.stop();
    }
    if let Some(sheet) = &journal.options.sheet {
        let all_done = items.iter().all(|i| i.status != Status::Waiting);
        if all_done && !control.stopped() {
            let outcome = make_sheet(sheet, &items, &control);
            if !control.stopped() {
                host::post(move |model: &mut Model| model.sheet_made(outcome.map_err(|e| format!("{e:#}"))));
            }
        }
    }
    host::post(|model: &mut Model| model.batch_ended());
}

/// Where a contact sheet's frames are developed, until it's made.
pub(crate) fn sheet_frames_folder() -> PathBuf {
    crate::session::settings_dir().join("contact-sheet-frames")
}

/// What the sheet's edge print says for `film`, as `film35.rs` prints it on
/// a 35mm border, and its ink.
pub(crate) fn sheet_edge(film: &str) -> (String, negs_sheet::Ink, bool) {
    use spektrafilm_io::film35::{EdgePrint, Kind, STOCKS};
    let Some(&(_, kind, print)) = STOCKS.iter().find(|(id, ..)| *id == film) else { return (String::new(), negs_sheet::Ink::Negative, false) };
    let ink = match kind {
        Kind::Negative => negs_sheet::Ink::Negative,
        Kind::Slide => negs_sheet::Ink::Slide,
        Kind::BlackAndWhite => negs_sheet::Ink::BlackAndWhite,
    };
    match print {
        EdgePrint::Still(words) => (words.join(" "), ink, false),
        EdgePrint::Cine { product, .. } => {
            let maker = film.split('_').next().unwrap_or_default();
            let maker = if maker == "fujifilm" { "FUJI".to_string() } else { maker.to_uppercase() };
            (format!("{maker} {product}"), ink, true)
        }
        EdgePrint::Print(code) => (code.to_string(), ink, false),
    }
}

/// Lays out the developed frames and writes the sheet: the frames that
/// couldn't be developed are left off.
fn make_sheet(sheet: &batch::Sheet, items: &[Item], control: &Control) -> Result<Vec<PathBuf>> {
    let started = std::time::Instant::now();
    let mut frames = Vec::new();
    for item in items.iter().filter(|i| i.status == Status::Done) {
        let Some(path) = &item.written else { continue };
        let jpeg = std::fs::read(path)?;
        let (width, height) = image::ImageReader::new(std::io::Cursor::new(&jpeg)).with_guessed_format()?.into_dimensions()?;
        let marks = item.marks.clone().unwrap_or_default();
        let (edge, ink, cine) = sheet_edge(if item.state.developer.is_some() { "" } else { &item.state.film });
        frames.push(negs_sheet::Frame {
            name: item.title.clone(),
            film_name: marks.film_name,
            edge,
            ink,
            cine,
            flag: match marks.flag.as_deref() {
                Some("pick") => Some(negs_sheet::Flag::Pick),
                Some("reject") => Some(negs_sheet::Flag::Reject),
                _ => None,
            },
            stars: marks.stars,
            jpeg,
            width,
            height,
        });
    }
    if negs_sheet::included(&frames, &sheet.options).is_empty() {
        return Err(anyhow!("None of the photographs could be developed."));
    }
    let heading = negs_sheet::Heading { title: sheet.title.clone(), date: sheet.date.clone() };
    let fonts = negs_sheet::Fonts::new(true);
    let output = negs_sheet::render(&frames, &heading, &sheet.options, &fonts, &|| control.stopped())?;
    let pages = match output {
        negs_sheet::Output::Pdf(bytes) => vec![bytes],
        negs_sheet::Output::Jpegs(pages) => pages,
    };
    let files = sheet.files(pages.len());
    for (file, bytes) in files.iter().zip(&pages) {
        let staging = file.with_extension("negs-partial");
        std::fs::write(&staging, bytes)?;
        crate::platform::replace_file(&staging, file)?;
    }
    crate::trace::event("contact_sheet", || json!({"frames": frames.len(), "pages": pages.len(), "ms": started.elapsed().as_millis() as u64}));
    Ok(files)
}

/// One photograph: its match solved if it needs one, then the exporter.
/// Still waiting if it was cancelled.
fn export_item(
    mut item: Item,
    journal: &Journal,
    setup: &Setup,
    control: &Control,
    helper: &Mutex<Option<EngineClient>>,
    generation: &AtomicU64,
    plugin_pool: &crate::plugin::PluginPool,
) -> Item {
    let failed = |mut item: Item, reason: String| {
        item.status = Status::Failed;
        item.reason = Some(reason);
        item
    };
    let folder = &journal.destination;
    let options = &journal.options;
    if !folder.is_dir() {
        let name = folder.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        return failed(item, format!("The folder “{name}” is missing."));
    }
    if !item.source().exists() {
        return failed(item, "The photograph is missing.".into());
    }
    let mut name = item.file_name.clone();
    let taken = |name: &str| folder.join(name).exists();
    if taken(&name) {
        match options.existing {
            Existing::Skip => {
                item.status = Status::Skipped;
                item.reason = Some(format!("{name} already exists."));
                return item;
            }
            Existing::Number => name = batch::numbered(&name, taken),
            Existing::Replace => {}
        }
    }
    let destination = folder.join(&name);
    if item.is_own_file(&destination) {
        return failed(item, "It would replace the photograph’s own file.".into());
    }
    if let Some(jpeg) = &item.camera_jpeg {
        return match crate::camera_jpeg::export(jpeg, &destination, options, item.state.orientation(), item.rating) {
            Ok(()) => Item { status: Status::Done, written: Some(destination), reason: None, ..item },
            Err(error) => failed(item, format!("{error:#}")),
        };
    }
    let mut state = item.state.clone();
    if let state::Development::External(dev) = state.development() {
        let job = match setup.plugins.job(&item.photo, dev) {
            Ok(job) => job,
            Err(error) => return failed(item, error.to_string()),
        };
        let photo = state.crop.size_of(item.size.map_or(crate::crop::Size::ZERO, |(w, h)| crate::crop::Size { width: w, height: h }));
        let request = crate::plugin::ExternalExportRequest {
            job,
            destination: destination.clone(),
            crop: state.crop.cropped().then_some(state.crop),
            rotation: state.rotation(),
            flip: state.flip(),
            vignette: state.vignette(),
            border: if options.sheet.is_some() { None } else { state.border.exported(photo.width as u32, photo.height as u32) },
            data_dir: Some(setup.paths.data.clone()),
            size: options.size(),
            save: options.save(),
            rating: item.rating,
        };
        let outcome = control.exporting(|handle| crate::plugin::run_external_export_with(&request, handle, Some(plugin_pool)));
        return match outcome {
            Ok(()) => {
                item.state = state;
                item.status = Status::Done;
                item.written = Some(destination);
                item.reason = None;
                item
            }
            Err(error) if error.is::<engine::Cancelled>() || control.stopped() => item,
            Err(error) => failed(item, format!("{error:#}")),
        };
    }
    let mut size = item.size;
    let border = state.border;
    let needs_size = size.is_none() && border.enabled && border.export && border.style == crate::border::BorderStyle::Film35;
    // A scanner's Auto balance leaves nothing to solve, and needs no helper.
    let rested = item.needs_match.then(|| batch::rested(&state)).flatten();
    let solve = item.needs_match && rested.is_none();
    if let Some(rested) = rested {
        state = rested;
    }
    if solve || needs_size {
        // One solve at a time: they share the helper and its files' names.
        let mut helper = helper.lock().unwrap();
        if helper.is_none() {
            match EngineClient::start(setup.paths.clone()) {
                Ok(started) => *helper = Some(started),
                Err(error) if needs_size => return failed(item, format!("{error:#}")),
                Err(_) => {}
            }
        }
        if let Some(engine) = helper.as_ref() {
            let id = generation.fetch_add(1, Ordering::SeqCst) + 1;
            match solve_match(engine, &item.photo, &state, solve, &setup.solving(), id, "batch", None) {
                Ok((solved, decoded)) => {
                    state = solved;
                    size = Some((decoded.0 as f64, decoded.1 as f64));
                }
                // Unmatched, as the photograph would open; a 35mm border needs the size.
                Err(error) if needs_size => return failed(item, format!("{error:#}")),
                Err(_) => {}
            }
        }
        if control.stopped() {
            return item;
        }
    }
    let executable = match options.export_engine().executable(&setup.paths) {
        Ok(executable) => executable,
        Err(error) => return failed(item, format!("{error:#}")),
    };
    let photo = state.crop.size_of(size.map_or(crate::crop::Size::ZERO, |(w, h)| crate::crop::Size { width: w, height: h }));
    let mut params = state.params.clone();
    js::set(&mut params, "settings.serial_grain", Value::Bool(options.low_memory));
    let request = ExportRequest {
        executable,
        engine: options.export_engine(),
        data: setup.paths.data.clone(),
        scratch: setup.scratch.clone(),
        source: item.photo.clone(),
        destination: destination.clone(),
        film: state.film.clone(),
        paper: state.paper.clone(),
        params,
        scan_film: js::boolean(state.value("io.scan_film")),
        repairs: state.repairs.clone(),
        dodge_burn: state.dodge_burn.clone(),
        crop: state.crop.cropped().then_some(state.crop),
        // A sheet draws the film round its frames itself.
        border: if options.sheet.is_some() { None } else { state.border.exported(photo.width as u32, photo.height as u32) },
        size_arguments: options.size_arguments(),
        save_arguments: options.save().arguments(),
    };
    let outcome = control.exporting(|handle| engine::run_export(&request, handle)).and_then(|done| match item.rating {
        Some(rating) => negs_library::xmp::embed_in_file(&destination, rating).map(|_| done).map_err(anyhow::Error::from),
        None => Ok(done),
    });
    match outcome {
        Ok(_) => {
            item.state = state;
            item.status = Status::Done;
            item.written = Some(destination);
            item.reason = None;
            item
        }
        Err(error) if error.is::<engine::Cancelled>() || control.stopped() => item,
        Err(error) => failed(item, format!("{error:#}")),
    }
}

/// Solves the match of `state` for `source`, a photograph that isn't open,
/// in a helper of its own (the batch's, or Compare's), as opening it would
/// (`reconcile_brightness_match`: the same request, reference and match
/// cache), and gives its size, which the decode reads. The state comes back
/// matched, or as it was if its match isn't needed (`needs_match`).
/// `name` keeps its scratch files apart. With `first_view` all of it is from
/// the RAW's quick first view, and the match is only read from the cache
/// (`model/first_view.rs`).
#[allow(clippy::too_many_arguments)]
pub(super) fn solve_match(
    engine: &EngineClient,
    source: &std::path::Path,
    edits: &EditState,
    needs_match: bool,
    setup: &Solving,
    generation: u64,
    name: &str,
    first_view: Option<&super::first_view::Asked>,
) -> Result<(EditState, (u32, u32))> {
    let ask = |mut command: Value| -> Result<Value> {
        let name = command["command"].as_str().unwrap_or_default().to_string();
        let (sender, receiver) = std::sync::mpsc::channel();
        let reply = move |result: Result<(u64, Value)>| {
            let _ = sender.send(result.map(|(_, v)| v));
        };
        match first_view.map(|asked| asked.cancelled.clone()) {
            Some(cancelled) => {
                command["first_view"] = json!(true);
                engine.request_while(command, engine::timeout_for(&name), move || !cancelled.load(Ordering::Relaxed), reply);
            }
            None => engine.request(command, engine::timeout_for(&name), reply),
        }
        receiver.recv()?
    };
    let mut request = edits.clone();
    js::set(&mut request.params, "io.output_color_space", Value::String(setup.preview_space.clone()));
    js::set(&mut request.params, "prep", setup.prep.clone());
    js::set(&mut request.params, "enlarger.print_exposure", setup.print_exposure.clone());
    js::set(&mut request.params, "vignette", json!(spektrafilm_io::vignette::VignetteParams::default()));
    let buffer = engine.directory().join(format!("{name}-decode.rgba"));
    let mut decode = json!({
        "command": "thumbnail", "input": source, "source_generation": generation,
        "film": request.film, "paper": request.paper, "params": request.params,
        "long_side": 16, "preview_path": buffer, "reduced_decode": false, "decode_only": true,
    });
    if first_view.is_some_and(|asked| asked.whole_beside) {
        decode["whole_beside"] = json!(true);
    }
    // A scanner's Auto balance: the match is applied, not solved.
    let rested = needs_match.then(|| batch::rested(edits)).flatten();
    let needs_match = needs_match && rested.is_none();
    let raw_named = is_raw(source);
    let (decoded, preview) = std::thread::scope(|scope| {
        let preview = (raw_named && needs_match).then(|| scope.spawn(|| crate::brightness::read_camera_preview(source)));
        let decoded = ask(decode);
        (decoded, preview.map(|thread| thread.join().unwrap_or_else(|_| Err(anyhow!("The camera preview couldn’t be read.")))))
    });
    let _ = std::fs::remove_file(&buffer);
    let decoded = match decoded {
        Err(error) if first_view.is_some() && !error.is::<engine::Superseded>() => return Err(error.context(super::first_view::NoFirstView)),
        decoded => decoded?,
    };
    let size = (js::number(&decoded["source_width"]) as u32, js::number(&decoded["source_height"]) as u32);
    if !needs_match {
        return Ok((rested.unwrap_or_else(|| edits.clone()), size));
    }
    let key = setup.stamp.as_ref().and_then(|stamp| crate::match_cache::key(source, &request, stamp));
    let kept = key.as_ref().and_then(|key| crate::match_cache::shared().solved(key));
    let (ev, limited) = match kept {
        Some(kept) => kept,
        None => {
            let png = crate::brightness::reference(source, js::boolean(&decoded["raw"]), preview, size)?;
            let reference = engine.directory().join(format!("{name}-brightness-{generation}.png"));
            std::fs::write(&reference, png)?;
            let placed = ask(json!({
                "command": "place_exposure", "input": source, "source_generation": generation,
                "film": request.film, "paper": request.paper, "params": request.params, "reference_path": reference,
            }));
            let _ = std::fs::remove_file(&reference);
            let placed = placed?;
            let ev = placed["exposure_ev"].as_f64().filter(|ev| ev.is_finite() && (state::PREP_EXPOSURE_RANGE.0..=state::PREP_EXPOSURE_RANGE.1).contains(ev));
            let ev = ev.ok_or_else(|| anyhow!("No reliable brightness match with these settings."))?;
            let limited = js::boolean(&placed["highlight_limited"]);
            if let Some(key) = key.filter(|key| first_view.is_none() && setup.stamp.as_ref().and_then(|stamp| crate::match_cache::key(source, &request, stamp)).as_ref() == Some(key)) {
                crate::match_cache::shared().store(key, ev, limited);
            }
            (ev, limited)
        }
    };
    let matched = batch::matched(edits, ev, limited, state::match_inputs(edits)).unwrap_or_else(|| edits.clone());
    Ok((matched, size))
}
