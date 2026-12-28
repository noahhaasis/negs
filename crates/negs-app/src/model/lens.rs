//! Prep › Lens: the lens a RAW was made with, one picked by hand for it from
//! the database, and the picks remembered by the name the files give the lens
//! (a Nikon Z's list of lenses without contacts, a coded M lens). The list's
//! groups are in `lens_list.rs`; its window in the app's `lens_view.rs`.

use super::*;
use crate::lens_list::{self as list, Category, Group, Lenses, Row};
use serde::{Deserialize, Serialize};
use spektrafilm_io::lens::database::{self, Details, PhotoLens};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const PATH: &str = "io.lens_correction";
pub const LENS: &str = "io.lens_correction.lens";
pub const FOCAL: &str = "io.lens_correction.focal";
pub const APERTURE: &str = "io.lens_correction.aperture";
pub const DISTORTION: &str = "io.lens_correction.distortion";
pub const VIGNETTING: &str = "io.lens_correction.vignetting";

/// The undo name of a visit to the list.
const CHOOSE: &str = "Choose Lens";
const RECENT: usize = 4;

/// A lens picked by hand, with how much of its corrections.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Picked {
    pub lens: String,
    #[serde(default = "all")]
    pub distortion: f64,
    #[serde(default = "all")]
    pub vignetting: f64,
}

fn all() -> f64 {
    100.0
}

impl Picked {
    /// The one in an edit's params.
    pub fn of(params: &Value) -> Option<Self> {
        let lens = json::get(params, LENS).as_str().filter(|l| !l.is_empty())?.to_string();
        let part = |path| json::get(params, path).as_f64().unwrap_or(100.0);
        Some(Self { lens, distortion: part(DISTORTION), vignetting: part(VIGNETTING) })
    }

    fn put(&self, params: &mut Value) {
        json::set(params, LENS, Value::String(self.lens.clone()));
        json::set(params, DISTORTION, json::num(self.distortion));
        json::set(params, VIGNETTING, json::num(self.vignetting));
    }
}

/// What the files read so far say about their lens. A photograph's own file
/// doesn't change, so it's read once.
fn read_before() -> &'static Mutex<HashMap<PathBuf, Option<PhotoLens>>> {
    static READ: OnceLock<Mutex<HashMap<PathBuf, Option<PhotoLens>>>> = OnceLock::new();
    READ.get_or_init(Default::default)
}

fn known(photo: &Path) -> Option<Option<PhotoLens>> {
    if !is_raw(photo) {
        return Some(None);
    }
    read_before().lock().unwrap_or_else(|e| e.into_inner()).get(photo).cloned()
}

/// Reads `photo`'s lens, a few ms the first time.
fn read(photo: &Path) -> Option<PhotoLens> {
    if let Some(known) = known(photo) {
        return known;
    }
    let found = database::photo_lens(photo);
    read_before().lock().unwrap_or_else(|e| e.into_inner()).insert(photo.to_path_buf(), found.clone());
    found
}

/// How the library asks for a photograph's lens.
const NAMES: negs_library::LensNames = negs_library::LensNames {
    read: |photo| read(photo)?.named,
    known: |photo| known(photo).map(|lens| lens?.named),
};

/// The picks as the library starts new photographs with them.
pub(super) fn for_library(picks: &std::collections::BTreeMap<String, Picked>) -> negs_library::RememberedLenses {
    let keys = |p: &Picked| {
        negs_library::Json::from_pairs([
            ("lens", negs_library::Json::string(&p.lens)),
            ("distortion", negs_library::Json::Number(p.distortion)),
            ("vignetting", negs_library::Json::Number(p.vignetting)),
        ])
    };
    negs_library::RememberedLenses { by_name: picks.iter().map(|(name, p)| (name.clone(), keys(p))).collect(), names: Some(NAMES) }
}

/// [`Details`] of a lens by name, kept: the inspector asks on every change.
fn details(lens: &str) -> Option<Arc<Details>> {
    static KNOWN: OnceLock<Mutex<HashMap<String, Arc<Details>>>> = OnceLock::new();
    let known = KNOWN.get_or_init(Default::default);
    if let Some(found) = known.lock().unwrap_or_else(|e| e.into_inner()).get(lens) {
        return Some(found.clone());
    }
    let found = Arc::new(database::details(lens)?);
    known.lock().unwrap_or_else(|e| e.into_inner()).insert(lens.to_string(), found.clone());
    Some(found)
}

/// The open list: a visit is one undo step, as the film list's.
#[derive(Clone, Debug)]
pub struct LensVisit {
    pub(super) before: EditState,
    /// None while they're read.
    pub lenses: Option<Arc<Lenses>>,
    pub query: String,
    pub category: Category,
    /// The row tried, among all shown (a lens can be in two groups).
    pub at: Option<usize>,
}

#[derive(Debug, Default)]
pub struct LensState {
    /// What the open photograph's file says; None until it's read.
    pub file: Option<PhotoLens>,
    /// The last render's lens has these to correct.
    pub distortion: bool,
    pub vignetting: bool,
    /// The pick isn't what new photographs start with.
    only_here: bool,
    /// What they started with when this photograph opened.
    at_open: Option<Picked>,
    pub list: Option<LensVisit>,
    /// The names of the folder's lenses are being read.
    reading: bool,
}

impl Model {
    /// The open photograph's file has been read: what it was made with, and
    /// whether its pick is the one remembered.
    pub(super) fn open_lens(&mut self) {
        self.lens = LensState { reading: self.lens.reading, ..Default::default() };
        let Some(source) = self.source.clone().filter(|_| self.is_raw) else { return };
        if let Some(found) = known(&source) {
            return self.lens_read(found);
        }
        let generation = self.source_generation;
        std::thread::spawn(move || {
            let found = read(&source);
            host::post(move |model: &mut Model| {
                if model.source_generation == generation {
                    model.lens_read(found);
                }
            });
        });
    }

    fn lens_read(&mut self, found: Option<PhotoLens>) {
        self.lens.file = Some(found.unwrap_or_default());
        self.compare_lens_with_remembered();
        self.mark(dirty::INSPECTOR | dirty::STRUCTURE);
    }

    /// After other edits replaced the open photograph's (opened, pasted,
    /// reset): these change nothing that is remembered.
    pub(super) fn compare_lens_with_remembered(&mut self) {
        let remembered = self.lens_name().and_then(|name| self.prefs.lenses.get(name)).cloned();
        self.lens.only_here = remembered != Picked::of(&self.state.params);
        self.lens.at_open = remembered;
    }

    /// The name the open photograph's file gives its lens.
    fn lens_name(&self) -> Option<&str> {
        self.lens.file.as_ref()?.named.as_deref()
    }

    /// The open photograph's pick is remembered for the next made with the
    /// same lens, unless it's for this one alone.
    pub(super) fn follow_lens(&mut self) {
        if self.lens.only_here || self.lens.list.is_some() || self.interacting() {
            return;
        }
        let Some(name) = self.lens_name().map(str::to_string) else { return };
        self.remember_lens(name, Picked::of(&self.state.params));
    }

    fn remember_lens(&mut self, name: String, picked: Option<Picked>) {
        if self.prefs.lenses.get(&name) == picked.as_ref() {
            return;
        }
        match picked {
            Some(picked) => self.prefs.lenses.insert(name, picked),
            None => self.prefs.lenses.remove(&name),
        };
        self.prefs.save();
        self.library_lenses_changed();
    }

    /// "Only this one", and "Use for" to go back.
    pub fn set_lens_only_here(&mut self, only: bool) {
        let Some(name) = self.lens_name().map(str::to_string) else { return };
        self.end_tray(true);
        let picked = Picked::of(&self.state.params);
        self.lens.only_here = only;
        if only {
            // What it was before this photograph, unless that is this.
            let before = self.lens.at_open.clone().filter(|b| Some(b) != picked.as_ref());
            self.remember_lens(name, before);
            // It may have had it as a new photograph does: now it's an edit.
            if let Some(library) = self.shelf.library.as_mut() {
                library.keep_lens_as_edit();
            }
            self.library_edited();
        } else {
            self.remember_lens(name, picked);
        }
        self.mark(dirty::INSPECTOR | dirty::STRUCTURE | dirty::STRIP);
    }

    /// Reset Adjustments: the lens a new photograph starts with now. What is
    /// remembered for the others stays.
    pub(super) fn reset_lens(&mut self, next: &mut EditState) {
        self.end_tray(true);
        self.lens.at_open = self.lens_name().and_then(|name| self.prefs.lenses.get(name)).cloned();
        self.restart_lens(next);
    }

    /// The lens the photograph started with as it was opened, into `next`.
    pub(super) fn restart_lens(&self, next: &mut EditState) {
        let none = Picked { lens: String::new(), distortion: 100.0, vignetting: 100.0 };
        self.lens.at_open.as_ref().unwrap_or(&none).put(&mut next.params);
    }

    /// What Prep › Lens shows.
    pub(super) fn lens_facts(&self) -> inspector_view::LensFacts<'_> {
        let picked = Picked::of(&self.state.params);
        inspector_view::LensFacts {
            file: self.lens.file.as_ref().filter(|_| self.is_raw),
            distortion: self.lens.distortion,
            vignetting: self.lens.vignetting,
            details: picked.as_ref().and_then(|p| details(&p.lens)),
            // The same as a new photograph would start with isn't an edit.
            starts_with: picked.is_some() && picked == self.lens.at_open || picked.is_none() && self.lens.at_open.is_none(),
            only_here: self.lens.only_here && self.lens_name().and_then(|name| self.prefs.lenses.get(name)) != picked.as_ref(),
        }
    }

    pub fn can_choose_lens(&self) -> bool {
        self.is_raw && self.source.is_some() && self.has_catalog() && self.lens.file.is_some() && !self.cropping() && !self.state.undeveloped
    }

    /// The list, while it shows.
    pub fn lens_list(&self) -> Option<&LensVisit> {
        self.lens.list.as_ref().filter(|_| self.can_choose_lens())
    }

    pub fn toggle_lens_list(&mut self) {
        if self.lens.list.is_some() {
            return self.end_lens_list(true);
        }
        if self.browsing() || !self.can_choose_lens() {
            return;
        }
        self.end_tray(true);
        let Some(source) = self.source.clone() else { return };
        self.lens.list = Some(LensVisit { before: self.state.clone(), lenses: None, query: String::new(), category: Category::Closest, at: None });
        self.mark(dirty::TRAY | dirty::CANVAS | dirty::INSPECTOR);
        let set = |path| json::number(self.state.value(path));
        let (focal, aperture, generation) = (set(FOCAL), set(APERTURE), self.source_generation);
        std::thread::spawn(move || {
            let file = read(&source).unwrap_or_default();
            let lenses = Lenses {
                all: database::choices(&source, focal, aperture),
                own: match spektrafilm_io::lens::Support::of(spektrafilm_io::lens::read_profile(&source).as_ref()) {
                    spektrafilm_io::lens::Support::None => None,
                    support => Some(support.database_lens().unwrap_or_default().to_string()),
                },
                focal: file.focal.or((focal > 0.0).then_some(focal)),
                aperture: file.aperture.is_some() || aperture > 0.0,
            };
            host::post(move |model: &mut Model| model.lenses_read(lenses, generation));
        });
    }

    fn lenses_read(&mut self, lenses: Lenses, generation: u64) {
        if self.source_generation != generation {
            return;
        }
        let Some(visit) = &mut self.lens.list else { return };
        visit.category = visit.category.or_all(lenses.focal.is_some());
        visit.lenses = Some(Arc::new(lenses));
        self.ring_lens();
        self.mark(dirty::TRAY);
    }

    /// The list's groups as shown.
    pub fn lens_groups(&self) -> Vec<Group> {
        let Some(visit) = &self.lens.list else { return vec![] };
        let Some(lenses) = &visit.lenses else { return vec![] };
        let own = lenses.own.is_some() || Picked::of(&visit.before.params).is_some();
        list::groups(lenses, own, &visit.query, visit.category, &self.prefs.recent_lenses)
    }

    /// Marks the row of the photograph's lens, where it's shown.
    fn ring_lens(&mut self) {
        let picked = Picked::of(&self.state.params).map(|p| p.lens);
        let rows: Vec<Row> = self.lens_groups().into_iter().flat_map(|g| g.rows).collect();
        let Some(visit) = &mut self.lens.list else { return };
        let Some(lenses) = visit.lenses.clone() else { return };
        visit.at = rows.iter().position(|row| match (row, &picked) {
            (Row::Own, picked) => picked.is_none(),
            (Row::Lens(i), Some(picked)) => lenses.all[*i].name == *picked,
            _ => false,
        });
    }

    pub fn set_lens_query(&mut self, query: &str) {
        if let Some(visit) = &mut self.lens.list {
            visit.query = query.to_string();
            self.ring_lens();
            self.mark(dirty::TRAY);
        }
    }

    pub fn set_lens_category(&mut self, category: Category) {
        if let Some(visit) = &mut self.lens.list {
            visit.category = category;
            self.ring_lens();
            self.mark(dirty::TRAY);
        }
    }

    pub fn step_lens(&mut self, down: bool) {
        let Some(visit) = &self.lens.list else { return };
        if let Some((at, row)) = list::step(&self.lens_groups(), visit.at, down) {
            self.try_lens(at, row);
        }
    }

    /// Tries the lens of a row; the list stays open.
    pub fn try_lens(&mut self, at: usize, row: Row) {
        let Some(visit) = &mut self.lens.list else { return };
        let Some(lenses) = visit.lenses.clone() else { return };
        visit.at = Some(at);
        let mut before = visit.before.clone();
        let had = Picked::of(&before.params);
        let picked = match row {
            Row::Own => None,
            // The amounts set for a lens are its own.
            Row::Lens(i) => {
                let name = &lenses.all[i].name;
                Some(had.clone().filter(|p| p.lens == *name).unwrap_or_else(|| Picked { lens: name.clone(), distortion: 100.0, vignetting: 100.0 }))
            }
        };
        self.mark(dirty::TRAY);
        if picked != had {
            match &picked {
                Some(picked) => {
                    picked.put(&mut before.params);
                    // Also on an edit from before the database, or one whose
                    // corrections are off.
                    state::set_lens_correction(&mut before, true, true);
                    // It can't have been opened wider than the lens goes.
                    let widest = details(&picked.lens).and_then(|d| d.widest).unwrap_or(0.0);
                    let aperture = json::number(before.value(APERTURE));
                    if aperture > 0.0 && aperture < widest {
                        json::set(&mut before.params, APERTURE, json::num(widest));
                    }
                }
                None => Picked { lens: String::new(), distortion: 100.0, vignetting: 100.0 }.put(&mut before.params),
            }
        }
        if before != self.state {
            self.replace_state(before);
        }
    }

    /// Closes the list: the lens tried is kept as one undo step, or Esc puts
    /// the one from before back.
    pub fn end_lens_list(&mut self, keep: bool) {
        let Some(visit) = self.lens.list.take() else { return };
        self.mark(dirty::TRAY | dirty::CANVAS | dirty::INSPECTOR | dirty::CHROME);
        let before = self.with_preferences(visit.before);
        if !keep {
            if before != self.state {
                self.replace_state(before);
            }
            return;
        }
        // A match solved again for the same lens isn't a change.
        if json::same(before.value(PATH), self.state.value(PATH)) {
            return;
        }
        self.register_undo(before, CHOOSE);
        if let Some(picked) = Picked::of(&self.state.params) {
            let recent = &mut self.prefs.recent_lenses;
            recent.retain(|l| *l != picked.lens);
            recent.insert(0, picked.lens);
            recent.truncate(RECENT);
            self.prefs.save();
        }
        self.library_edited();
        self.follow_lens();
    }

    /// The library starts new photographs with the picks as they are now.
    fn library_lenses_changed(&mut self) {
        if let Some(library) = &self.shelf.library {
            let defaults = self.library_defaults(library);
            self.shelf.library.as_mut().expect("library").set_defaults(defaults);
        }
        self.read_lens_names();
        self.mark(dirty::STRIP);
    }

    /// Reads, off the UI thread, the lens names of the folder's photographs
    /// that thumbnails wait for once a pick is remembered.
    pub(super) fn read_lens_names(&mut self) {
        if self.lens.reading || self.prefs.lenses.is_empty() {
            return;
        }
        let Some(library) = &self.shelf.library else { return };
        let files: Vec<PathBuf> = library.files().iter().map(|f| f.path.clone()).filter(|p| known(p).is_none()).collect();
        if files.is_empty() {
            return;
        }
        self.lens.reading = true;
        std::thread::spawn(move || {
            let mut shown = Instant::now();
            for file in &files {
                read(file);
                if shown.elapsed().as_millis() > 300 {
                    shown = Instant::now();
                    host::post(|model: &mut Model| model.mark(dirty::STRIP));
                }
            }
            host::post(|model: &mut Model| {
                model.lens.reading = false;
                model.mark(dirty::STRIP);
                // Files that came meanwhile, or another folder's.
                model.read_lens_names();
            });
        });
    }

    /// A new photograph's params, without a library to start it.
    pub(super) fn start_lens(&self, photo: &Path, params: &mut Value) {
        json::set(params, PATH, json::get(&self.defaults, PATH).clone());
        if self.prefs.lenses.is_empty() {
            return;
        }
        if let Some(picked) = read(photo).and_then(|l| l.named).and_then(|name| self.prefs.lenses.get(&name)) {
            picked.put(params);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::harness::{self, Harness, lifecycle_test};
    use super::*;

    const NAME: &str = "OLD 28";

    /// A folder of files that only claim to be RAWs, each with its lens as if
    /// it had been read: the first two made with the same one.
    fn folder(called: &str) -> [PathBuf; 3] {
        let dir = std::env::temp_dir().join(format!("negs-lens-{called}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photos = ["a.nef", "b.nef", "c.nef"].map(|name| dir.join(name));
        for (i, photo) in photos.iter().enumerate() {
            std::fs::write(photo, camera_only()).unwrap();
            let lens = PhotoLens { named: (i < 2).then(|| NAME.to_string()), focal: Some(28.0), aperture: Some(2.8) };
            read_before().lock().unwrap().insert(photo.clone(), Some(lens));
        }
        photos
    }

    /// A TIFF with a camera's name and nothing else.
    fn camera_only() -> Vec<u8> {
        let (make, model) = (b"NIKON CORPORATION\0", b"NIKON Z 6\0");
        let mut out = b"II*\0\x08\0\0\0\x02\0".to_vec();
        let mut at = 8 + 2 + 2 * 12 + 4;
        for (tag, text) in [(271u16, &make[..]), (272, &model[..])] {
            out.extend(tag.to_le_bytes());
            out.extend(2u16.to_le_bytes());
            out.extend((text.len() as u32).to_le_bytes());
            out.extend((at as u32).to_le_bytes());
            at += text.len();
        }
        out.extend([0; 4]);
        out.extend([&make[..], &model[..]].concat());
        out
    }

    fn picked(m: &Model) -> Option<String> {
        Picked::of(&m.state.params).map(|p| p.lens)
    }

    fn remembered(m: &Model) -> Option<String> {
        m.prefs.lenses.get(NAME).map(|p| p.lens.clone())
    }

    /// Opens the list and tries the first `n` lenses down from where it is.
    fn choose(h: &mut Harness, n: usize) -> String {
        h.edit(|m| m.toggle_lens_list());
        h.run_until("the lenses", |m| m.lens_list().is_some_and(|v| v.lenses.is_some()));
        for _ in 0..n {
            h.edit(|m| m.step_lens(true));
        }
        picked(h.model()).expect("a lens tried")
    }

    lifecycle_test! {
        /// A lens picked on one photograph is what the next made with the
        /// same one starts with; undone, it isn't; "Only this one" keeps it
        /// to the photograph.
        fn a_pick_is_remembered_by_the_lenss_name() {
            let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
            let [a, b, c] = folder("remembered");
            h.model().shelf.enabled = true;
            h.open(&a);
            assert!(h.model().can_choose_lens() && picked(h.model()).is_none());

            // Tried ones aren't edits, nor remembered, until one is kept.
            let undo = h.model().undo.undo.len();
            let lens = choose(&mut h, 2);
            assert_eq!((remembered(h.model()), h.model().undo.undo.len()), (None, undo));
            h.edit(|m| m.end_lens_list(false));
            assert_eq!((picked(h.model()), remembered(h.model())), (None, None));
            assert_eq!(choose(&mut h, 2), lens);
            h.edit(|m| m.end_lens_list(true));
            assert_eq!((remembered(h.model()), h.model().undo.undo.len()), (Some(lens.clone()), undo + 1));
            assert_eq!(h.model().prefs.recent_lenses, [lens.clone()]);

            // Its amounts go with it, and undo takes them back.
            h.edit(|m| m.set(VIGNETTING, json::num(60.0)));
            assert_eq!(h.model().prefs.lenses[NAME].vignetting, 60.0);
            h.edit(|m| m.perform_undo());
            assert_eq!(h.model().prefs.lenses[NAME].vignetting, 100.0);
            h.edit(|m| m.perform_undo());
            assert_eq!((picked(h.model()), remembered(h.model())), (None, None));
            h.edit(|m| m.perform_redo());
            assert_eq!(remembered(h.model()), Some(lens.clone()));

            // The next made with it starts with it, without an edit; one that
            // names no lens doesn't.
            h.open(&b);
            assert_eq!(picked(h.model()), Some(lens.clone()));
            assert!(h.model().lens_facts().starts_with && !h.model().lens_facts().only_here);
            h.open(&c);
            assert_eq!(picked(h.model()), None);

            // Another for b alone: a keeps its own, and so do new ones.
            h.open(&b);
            let other = choose(&mut h, 1);
            assert_ne!(other, lens);
            h.edit(|m| m.end_lens_list(true));
            assert_eq!(remembered(h.model()), Some(other.clone()));
            h.edit(|m| m.set_lens_only_here(true));
            assert_eq!((remembered(h.model()), picked(h.model())), (Some(lens.clone()), Some(other.clone())));
            h.open(&a);
            assert_eq!(picked(h.model()), Some(lens.clone()));
            h.open(&b);
            assert!(picked(h.model()) == Some(other.clone()) && h.model().lens_facts().only_here);
            // Reset goes back to the one remembered, which stays, as it does
            // when that is undone.
            h.edit(|m| m.reset());
            assert_eq!((picked(h.model()), remembered(h.model())), (Some(lens.clone()), Some(lens.clone())));
            assert!(h.model().lens_facts().starts_with && !h.model().lens_facts().only_here);
            h.edit(|m| m.perform_undo());
            assert_eq!((picked(h.model()), remembered(h.model())), (Some(other.clone()), Some(lens.clone())));
            h.edit(|m| m.set_lens_only_here(false));
            assert_eq!(remembered(h.model()), Some(other.clone()));
            h.edit(|m| m.reset());
            assert_eq!((picked(h.model()), remembered(h.model())), (Some(other.clone()), Some(other.clone())));
            let _ = std::fs::remove_dir_all(a.parent().unwrap());
        }
    }

    lifecycle_test! {
        /// "Only this one" on a photograph that has the lens because it's
        /// new: it keeps it, and the next ones start without.
        fn a_new_photographs_lens_can_be_kept_to_it() {
            let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
            let [a, b, _] = folder("kept");
            h.model().shelf.enabled = true;
            h.open(&a);
            let lens = choose(&mut h, 1);
            h.edit(|m| m.end_lens_list(true));
            h.edit(|m| m.set_lens_only_here(true));
            assert_eq!((picked(h.model()), remembered(h.model())), (Some(lens.clone()), None));
            h.open(&b);
            assert_eq!(picked(h.model()), None);
            h.open(&a);
            assert_eq!(picked(h.model()), Some(lens));
            let _ = std::fs::remove_dir_all(a.parent().unwrap());
        }
    }
}
