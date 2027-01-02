//! Moving and copying photographs of the open folder into another
//! (`negs_library::transfer` does the files): what has to hold first, the
//! editor stepping off a photograph that leaves, the thread, the kept
//! thumbnails following, what the foot says, and a move's undo.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use negs_library::transfer::{self, Arrived, Kind, Photo, Progress, Report, Skip};
use negs_library::{Item, PhotoFile, selection};

use super::{Model, Step, dirty, file_name};
use crate::edited_store::{self, Store};
use crate::host;

/// How long the foot keeps what happened.
const SAID: Duration = Duration::from_secs(6);
/// How long quitting waits for a copy to stop.
const QUIT_WAIT: Duration = Duration::from_secs(10);

/// What the editor keeps about moves and copies.
#[derive(Default)]
pub struct Transfers {
    running: Option<Running>,
    /// What the last one did, and its serial.
    said: Option<(String, u64)>,
    serial: u64,
    /// Counts the ones finished: folders' counts have changed.
    pub finished: u64,
}

struct Running {
    kind: Kind,
    cancel: Arc<AtomicBool>,
    /// The files are done with.
    done: mpsc::Receiver<()>,
    /// Photographs a move takes away: not to be opened meanwhile.
    leaving: HashSet<PathBuf>,
    progress: Progress,
    /// "to “Roll 12”", "back".
    where_to: String,
}

/// Which way a move is going.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    There,
    Back,
    Again,
}

/// A thumbnail or develop kept for an item, to be filed at its new place.
struct Kept {
    item: Item,
    file: PhotoFile,
    look: String,
}

impl Model {
    /// A move or copy is under way, and the foot's line for it.
    pub fn transfer_line(&self) -> Option<String> {
        let t = &self.shelf.transfers;
        if let Some(running) = &t.running {
            let verb = if running.kind == Kind::Copy { "Copying" } else { "Moving" };
            let Progress { done, photos } = running.progress;
            return Some(format!("{verb} {} of {photos} {}…", (done + 1).min(photos), running.where_to));
        }
        t.said.as_ref().map(|(words, _)| words.clone())
    }

    /// A copy is under way, which quitting would stop.
    pub fn copying(&self) -> bool {
        self.shelf.transfers.running.as_ref().is_some_and(|r| r.kind == Kind::Copy)
    }

    /// A move is under way: nothing else may change the library or read the
    /// files that are leaving.
    pub fn moving(&self) -> bool {
        self.shelf.moving_files || self.shelf.transfers.running.as_ref().is_some_and(|r| r.kind == Kind::Move)
    }

    pub(super) fn leaving(&self, photo: &Path) -> bool {
        self.shelf.transfers.running.as_ref().is_some_and(|r| r.leaving.contains(photo))
    }

    /// How often one has finished.
    pub fn transfers_finished(&self) -> u64 {
        self.shelf.transfers.finished
    }

    /// Why `kind` can't start now.
    pub fn transfer_refusal(&self, kind: Kind) -> Option<&'static str> {
        if self.closing || self.shelf.library.is_none() {
            return Some("No folder is open.");
        }
        if self.shelf.transfers.running.is_some() || self.shelf.moving_files {
            return Some("Wait for the last move or copy to finish.");
        }
        if self.cropping() {
            return Some("Finish cropping first.");
        }
        // An export reads the originals.
        if kind == Kind::Move && (self.exporting || self.saving || self.batch_running()) {
            return Some("Wait for the export to finish before moving photographs.");
        }
        None
    }

    fn say_transfer(&mut self, words: String) {
        self.shelf.transfers.serial += 1;
        let serial = self.shelf.transfers.serial;
        self.shelf.transfers.said = Some((words, serial));
        self.mark(dirty::STATUS | dirty::CHROME);
        host::after(SAID, move |model: &mut Model| {
            if model.shelf.transfers.said.as_ref().is_some_and(|s| s.1 == serial) {
                model.shelf.transfers.said = None;
                model.mark(dirty::STATUS | dirty::CHROME);
            }
        });
    }

    /// Moves or copies `photos` of the open folder into `destination`. A
    /// photograph goes as a whole: its duplicates, edits and camera picture
    /// with it.
    pub fn transfer_photos(&mut self, photos: &[PathBuf], destination: PathBuf, kind: Kind) -> bool {
        if let Some(why) = self.transfer_refusal(kind) {
            self.say_transfer(why.into());
            return false;
        }
        // What's unsaved goes into the sidecar, and so along.
        self.library_save();
        let library = self.shelf.library.as_ref().expect("library");
        if library.unsaved() {
            self.say_transfer("Nothing was moved: the open photograph’s edits couldn’t be saved.".into());
            return false;
        }
        if library.folder() == Some(&destination) {
            return false;
        }
        let wanted: HashSet<&Path> = photos.iter().map(PathBuf::as_path).collect();
        let chosen: Vec<PhotoFile> = library.files().iter().filter(|f| wanted.contains(f.path.as_path())).cloned().collect();
        if chosen.is_empty() {
            return false;
        }
        let photos: Vec<Photo> = chosen.iter().map(|f| Photo { photo: f.path.clone(), companion: library.companion(&f.path).map(Path::to_path_buf) }).collect();
        let kept = self.kept_of(&chosen);
        let leaving: HashSet<PathBuf> = if kind == Kind::Move { photos.iter().map(|p| p.photo.clone()).collect() } else { HashSet::new() };
        self.step_off(&leaving);
        let where_to = format!("to “{}”", file_name(&destination));
        let total = photos.len();
        self.start(kind, leaving, total, where_to, move |cancel, progress| {
            let report = transfer::transfer(&photos, &destination, kind, cancel, progress);
            carry(&kept, &report.arrived);
            let name = file_name(&destination);
            Box::new(move |model: &mut Model| model.transferred(report, kind, Way::There, total, &name))
        });
        true
    }

    /// Undo or redo of a move.
    pub(super) fn transfer_undo(&mut self, arrived: Arc<Vec<Arrived>>, action: std::borrow::Cow<'static, str>, undoing: bool) {
        if let Some(why) = self.transfer_refusal_for_undo() {
            let stack = if undoing { &mut self.undo.undo } else { &mut self.undo.redo };
            stack.push((Step::Moved(arrived), action));
            self.say_transfer(why.into());
            return;
        }
        self.library_save();
        let current: Vec<PathBuf> = arrived.iter().map(|a| a.photo().1.to_path_buf()).collect();
        // The open folder may be the one they're in now.
        let leaving: HashSet<PathBuf> = current.into_iter().collect();
        let kept = match &self.shelf.library {
            Some(library) => {
                let files: Vec<PhotoFile> = library.files().iter().filter(|f| leaving.contains(&f.path)).cloned().collect();
                self.kept_of(&files)
            }
            None => Vec::new(),
        };
        self.step_off(&leaving);
        let total = arrived.len();
        let way = if undoing { Way::Back } else { Way::Again };
        self.start(Kind::Move, leaving, total, if undoing { "back".into() } else { "again".into() }, move |cancel, progress| {
            let report = transfer::move_back(&arrived, cancel, progress);
            carry(&kept, &report.arrived);
            Box::new(move |model: &mut Model| model.transferred(report, Kind::Move, way, total, ""))
        });
    }

    fn transfer_refusal_for_undo(&self) -> Option<&'static str> {
        if self.shelf.transfers.running.is_some() {
            return Some("Wait for the last move or copy to finish.");
        }
        (self.exporting || self.saving || self.batch_running()).then_some("Wait for the export to finish before moving photographs.")
    }

    fn kept_of(&self, files: &[PhotoFile]) -> Vec<Kept> {
        let Some(library) = &self.shelf.library else { return Vec::new() };
        files
            .iter()
            .flat_map(|file| {
                let items = std::iter::once(Item::photo(&file.path)).chain(library.duplicates(&file.path).iter().map(|id| Item::duplicate(&file.path, id.as_str())));
                items.filter_map(|item| Some(Kept { look: self.cache_look(&item, library.look(&item)?)?.into_owned(), item, file: file.clone() }))
            })
            .collect()
    }

    /// The open photograph leaves as a deleted one does: the next one that
    /// stays opens, else none.
    fn step_off(&mut self, leaving: &HashSet<PathBuf>) {
        let Some(current) = self.library_item().filter(|c| leaving.contains(&c.photo)) else { return };
        let order = self.shown_items();
        let Some(library) = &self.shelf.library else { return };
        let everything = library.items();
        let gone: HashSet<Item> = everything.iter().filter(|i| leaving.contains(&i.photo)).cloned().collect();
        match selection::next_after(&current, &order, &gone).or_else(|| selection::next_after(&current, &everything, &gone)) {
            Some(next) => {
                self.shelf.selection.select(&next);
                self.open_item(next);
            }
            None => {
                if let Some(library) = self.shelf.library.as_mut() {
                    let _ = library.close();
                }
                self.shelf.selection = Default::default();
                self.close_photograph();
            }
        }
    }

    fn start(
        &mut self,
        kind: Kind,
        leaving: HashSet<PathBuf>,
        photos: usize,
        where_to: String,
        work: impl FnOnce(&AtomicBool, &mut dyn FnMut(Progress)) -> Box<dyn FnOnce(&mut Model) + Send> + Send + 'static,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (finished, done) = mpsc::channel();
        self.shelf.transfers.said = None;
        self.shelf.transfers.running = Some(Running { kind, cancel: cancel.clone(), done, leaving, progress: Progress { done: 0, photos }, where_to });
        self.mark(dirty::STATUS | dirty::CHROME | dirty::STRIP);
        host::current().background_enter();
        let spawned = std::thread::Builder::new().name("transfer".into()).spawn(move || {
            let then = work(&cancel, &mut |progress| {
                host::post(move |model: &mut Model| {
                    if let Some(running) = &mut model.shelf.transfers.running {
                        running.progress = progress;
                        model.mark(dirty::STATUS | dirty::CHROME);
                    }
                });
            });
            let _ = finished.send(());
            host::post(then);
            host::current().background_leave();
        });
        if spawned.is_err() {
            host::current().background_leave();
            self.shelf.transfers.running = None;
            self.say_transfer("It couldn’t be started.".into());
        }
    }

    /// The files are where they'll be.
    fn transferred(&mut self, report: Report, kind: Kind, way: Way, total: usize, destination: &str) {
        self.shelf.transfers.running = None;
        self.shelf.transfers.finished += 1;
        if kind == Kind::Move
            && let Err(e) = crate::imports::Imports::moved(report.arrived.iter().flat_map(|a| &a.files))
        {
            self.error = Some(format!("Could not save Library membership. {e}"));
            self.mark(dirty::ERROR);
        }
        self.refresh_now();
        // Everything left and some stayed behind after all.
        if self.source.is_none()
            && let Some(first) = self.shown_items().into_iter().next()
        {
            self.shelf.selection.select(&first);
            self.open_item(first);
        }
        if kind == Kind::Move && !report.arrived.is_empty() {
            let step = (Step::Moved(Arc::new(report.arrived.clone())), "Move".into());
            match way {
                Way::Back => self.undo.redo.push(step),
                Way::There => {
                    self.undo.undo.push(step);
                    self.undo.redo.clear();
                }
                Way::Again => self.undo.undo.push(step),
            }
        }
        // Older steps would write sidecars for photographs that didn't come
        // back.
        if way != Way::There && !report.skipped.is_empty() {
            self.undo.undo.retain(|(s, _)| !s.is_library());
            self.undo.redo.retain(|(s, _)| !s.is_library());
        }
        // What came back to this folder is selected again.
        if way == Way::Back {
            let back: HashSet<&Path> = report.arrived.iter().map(|a| a.photo().1).collect();
            let items: Vec<Item> = self.shown_items().into_iter().filter(|i| back.contains(i.photo.as_path())).collect();
            if !items.is_empty() {
                self.shelf.selection.select_all_of(&items);
            }
        }
        if !report.stranded.is_empty() {
            let names: Vec<String> = report.stranded.iter().map(|p| p.display().to_string()).collect();
            self.error = Some(format!("Couldn’t put everything back after a failure. Check these files:\n{}", names.join("\n")));
            self.mark(dirty::ERROR);
        }
        self.say_transfer(summary(&report, kind, way != Way::There, total, destination));
        self.mark(dirty::STRIP | dirty::CHROME);
    }

    /// At quit: a copy stops where it is, a move finishes the photograph it
    /// is on.
    pub(super) fn stop_transfer(&mut self) {
        if let Some(running) = self.shelf.transfers.running.take() {
            running.cancel.store(true, Ordering::SeqCst);
            let _ = running.done.recv_timeout(QUIT_WAIT);
        }
    }
}

/// Files the thumbnails and develops under the photographs' new paths.
fn carry(kept: &[Kept], arrived: &[Arrived]) {
    for photo in arrived {
        let (from, to) = photo.photo();
        for kept in kept.iter().filter(|k| k.item.photo == from) {
            let file = PhotoFile::new(to.to_path_buf(), None);
            let item = Item { photo: to.to_path_buf(), variant: kept.item.variant.clone() };
            for store in [edited_store::thumbnails(), edited_store::renders()] {
                let Some(old) = store.key(&kept.file, &kept.item, &kept.look) else { continue };
                let (Ok(jpeg), Some(new)) = (std::fs::read(store.path(&old)), store.key(&file, &item, &kept.look)) else { continue };
                let _ = store.save(&jpeg, &new, Store::loose_key(&file, &item, &kept.look).as_deref());
            }
        }
    }
}

/// "Moved 3 photographs to “Roll 12”. 1 skipped: already there."
fn summary(report: &Report, kind: Kind, undo: bool, total: usize, destination: &str) -> String {
    let count = |n: usize| if n == 1 { "1 photograph".to_string() } else { format!("{n} photographs") };
    let arrived = report.arrived.len();
    let verb = if kind == Kind::Copy { "Copied" } else { "Moved" };
    let where_to = if undo { "back".to_string() } else { format!("to “{destination}”") };
    let mut words = if report.cancelled {
        format!("Stopped. {verb} {arrived} of {} {where_to}.", count(total))
    } else if arrived == 0 {
        format!("Nothing was {}.", verb.to_lowercase())
    } else {
        format!("{verb} {} {where_to}.", count(arrived))
    };
    let mut reasons: Vec<(String, usize)> = Vec::new();
    for (_, skip) in &report.skipped {
        let reason = match skip {
            Skip::AlreadyThere => "already there".to_string(),
            Skip::Missing => "no longer there".to_string(),
            Skip::Failed(why) => why.clone(),
        };
        match reasons.iter_mut().find(|r| r.0 == reason) {
            Some(r) => r.1 += 1,
            None => reasons.push((reason, 1)),
        }
    }
    let skipped = report.skipped.len();
    match reasons.as_slice() {
        [] => {}
        [(reason, _)] => words += &format!(" {skipped} skipped: {reason}."),
        several => {
            let parts: Vec<String> = several.iter().map(|(reason, n)| format!("{n} {reason}")).collect();
            words += &format!(" {skipped} skipped: {}.", parts.join(", "));
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_foot_says_what_happened() {
        let arrived = |n: usize| vec![Arrived { files: vec![("/a/x".into(), "/b/x".into())] }; n];
        let skipped = |s: &[Skip]| s.iter().map(|s| (PathBuf::from("/a/y"), s.clone())).collect();
        let report = Report { arrived: arrived(3), skipped: skipped(&[Skip::AlreadyThere]), ..Report::default() };
        assert_eq!(summary(&report, Kind::Move, false, 4, "Roll 12"), "Moved 3 photographs to “Roll 12”. 1 skipped: already there.");
        let report = Report { arrived: arrived(1), ..Report::default() };
        assert_eq!(summary(&report, Kind::Move, true, 1, ""), "Moved 1 photograph back.");
        let report = Report { skipped: skipped(&[Skip::AlreadyThere, Skip::Failed("permission denied".into())]), ..Report::default() };
        assert_eq!(summary(&report, Kind::Copy, false, 2, "x"), "Nothing was copied. 2 skipped: 1 already there, 1 permission denied.");
        let report = Report { arrived: arrived(2), cancelled: true, ..Report::default() };
        assert_eq!(summary(&report, Kind::Copy, false, 5, "x"), "Stopped. Copied 2 of 5 photographs to “x”.");
    }
}
