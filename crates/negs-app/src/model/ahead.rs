//! Photographs shown at once as they're stepped through (issue #40): their
//! develops at screen size, kept in memory over the ones on disk
//! (`edited_store::renders`), and the next ones developed ahead in a helper
//! of its own while the open one is looked at.
//!
//! A photograph opens on its screen frame when there is one for exactly its
//! edits, and its settled develop starts once it has been looked at for
//! `DWELL` and the next one is ready. One without opens on a screen-size develop first (`render`'s
//! screen frame). While photographs are stepped through faster than `FLIP`
//! nothing is developed for those passed.
//!
//! Only one photograph is decoded at a time, there or here: two at once each
//! take two to three times as long (24 MP NEFs, M1 Pro: 5–8 s against 2.7).
//! A first view's quick decode (`first_view.rs`) doesn't count: it hardly
//! slows another.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::sheet_rules::{Lru, RENDER_LONG_SIDE};
use negs_library::Item;

/// How long a photograph shown at screen size is looked at before its
/// settled develop starts, which can't be stopped once it runs.
pub(super) const DWELL: Duration = Duration::from_millis(300);
/// Photographs opened closer together than this are passed: the last one
/// develops after as long.
pub(super) const FLIP: Duration = Duration::from_millis(250);
/// The Developing tag shows once a photograph without its own develop has
/// been open this long.
pub(super) const TAG_AFTER: Duration = Duration::from_millis(250);
/// The longest a photograph's develop waits for one ahead.
const LIMIT: Duration = Duration::from_millis(if cfg!(test) { 60_000 } else { 6000 });
/// The helper goes, with the last photograph it decoded, after this long
/// without work.
const IDLE: Duration = Duration::from_secs(20);

/// A photograph's develop at screen size, uncropped, and the size it's laid
/// out at.
#[derive(Clone)]
pub(super) struct Screen {
    pub picture: Picture,
    pub size: Size,
}

struct Job {
    key: String,
    cancelled: Arc<AtomicBool>,
}

pub struct Ahead {
    screens: Lru<String, Screen>,
    engine: Option<Arc<EngineClient>>,
    busy: Option<Job>,
    failed: HashSet<String>,
    /// The way the photographs were last stepped through.
    pub(super) direction: isize,
    /// The open photograph was opened while stepping quickly.
    passing: bool,
    /// The canvas shows it larger than fits, which its screen frame is too
    /// small for.
    zoomed: bool,
    /// Memory was low: nothing more ahead of this photograph.
    pub(super) paused: bool,
    /// Counts jobs: names their files, and tells whether the helper idles.
    sequence: u64,
}

impl Default for Ahead {
    fn default() -> Self {
        let bytes = match host::develop_ahead().bytes {
            0 => 256 << 20,
            bytes => bytes,
        };
        Self { screens: Lru::new(bytes, 24), engine: None, busy: None, failed: HashSet::new(), direction: 1, passing: false, zoomed: false, paused: false, sequence: 0 }
    }
}

impl Ahead {
    pub(super) fn screen(&mut self, key: &String) -> Option<Screen> {
        self.screens.get(key).cloned()
    }

    pub(super) fn keep(&mut self, key: String, screen: Screen) {
        let bytes = screen.picture.width as usize * screen.picture.height as usize * 4;
        self.screens.insert(key, screen, bytes);
    }

    /// `key` is being developed now.
    pub(super) fn develops(&self, key: &str) -> bool {
        self.busy.as_ref().is_some_and(|job| job.key == key && !job.cancelled.load(Ordering::Relaxed))
    }

    fn stop_engine(&mut self) {
        if let Some(engine) = self.engine.take() {
            std::thread::spawn(move || engine.stop());
        }
    }

    /// The commands its helper was sent, in order.
    #[cfg(test)]
    pub fn commands(&self) -> Vec<Value> {
        self.engine.as_ref().map(|e| e.commands.lock().unwrap().clone()).unwrap_or_default()
    }
}

/// The photographs to have ready with `open` open, most wanted first: ahead
/// in the direction stepped, then behind.
fn neighbours(count: usize, open: usize, direction: isize, reach: host::Reach, eligible: impl Fn(usize) -> bool) -> Vec<usize> {
    let following = (open + 1..count).filter(|&i| eligible(i));
    let preceding = (0..open).rev().filter(|&i| eligible(i));
    if direction < 0 {
        preceding.take(reach.ahead).chain(following.take(reach.behind)).collect()
    } else {
        following.take(reach.ahead).chain(preceding.take(reach.behind)).collect()
    }
}

/// Develops `photo` with the edits `state`, solved already, at screen size
/// and as `render` would, unless it's `cancelled` by its turn. `buffer` is
/// the scratch file its pixels come in; `first_view` as in
/// `batch::solve_match`.
#[allow(clippy::too_many_arguments)]
pub(super) fn develop_screen(
    engine: &EngineClient,
    photo: &Path,
    state: &EditState,
    space: &str,
    generation: u64,
    buffer: FrameBuffer,
    cancelled: &Arc<AtomicBool>,
    first_view: bool,
) -> Result<KeptDevelop> {
    let mut rendered = state.clone();
    json::set(&mut rendered.params, "io.output_color_space", json!(space));
    let mut command = json!({
        "command": "render", "input": photo, "source_generation": generation,
        "film": rendered.film, "paper": rendered.paper, "params": rendered.params,
        "limit_preview": rendered.limit_preview, "preview_path": buffer.path(), "screen_side": RENDER_LONG_SIDE,
    });
    if first_view {
        command["first_view"] = json!(true);
    }
    rendered.add_retouching(&mut command);
    let crop = state.crop;
    if state::size_mode(&state.params) == state::SizeMode::LongestSide && crop.cropped() {
        let r = crop.rect;
        command["crop"] = json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height, "angle": crop.angle});
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let wanted = cancelled.clone();
    engine.request_while(command, engine::timeout_for("render"), move || !wanted.load(Ordering::Relaxed), move |result| {
        let _ = sender.send(result);
    });
    let result = receiver.recv().map_err(|_| anyhow!("The helper stopped")).and_then(|r| r);
    let pixels = buffer.take();
    let (_, r) = result?;
    let (width, height) = (json::number(&r["width"]) as u32, json::number(&r["height"]) as u32);
    let pixels = pixels?;
    ensure!(width > 0 && height > 0 && pixels.len() == width as usize * height as usize * 4, "Invalid preview buffer");
    Ok(KeptDevelop {
        picture: 0,
        pixels: Arc::new(pixels),
        width,
        height,
        photo: (json::number(&r["photo_width"]), json::number(&r["photo_height"])),
        space: json::string(&r["display_color_space"]).to_string(),
        revision: 0,
        generation: 0,
    })
}

impl Model {
    /// A photograph is being developed ahead: the strip's and grid's
    /// thumbnails wait for it.
    pub fn developing_ahead(&self) -> bool {
        self.ahead.busy.is_some()
    }

    /// Nothing develops ahead while this photograph is worked on or passed.
    fn may_develop_ahead(&self) -> bool {
        let shown = self.shows_exact_screen() || self.image.is_some() || self.shows_camera_picture();
        shown
            && self.ready
            && !self.closing
            && !self.ahead.paused
            // Its screen frame looked at is time to use; passed, it isn't.
            && (self.develop_hold.is_none() || (self.shows_exact_screen() && !self.ahead.passing && !self.ahead.zoomed))
            // The open one is being decoded, or is about to be.
            && (self.image.is_some() || !(self.making_first_view() || self.rendering || self.pending_render || self.matching_brightness))
            && !self.shelf.in_grid
            && self.comparison().is_none()
            && !self.cropping()
            && !self.interacting()
            && !self.exporting
            && !self.saving
            && !self.batch_running()
    }

    /// Develops the next photograph that isn't ready yet, one at a time.
    /// Called when a photograph has been open for a moment, when its frames
    /// come in, and as each develop ahead ends.
    pub(super) fn pump_ahead(&mut self) {
        let reach = host::develop_ahead();
        if reach.ahead + reach.behind == 0 || !self.may_develop_ahead() {
            return;
        }
        let Some(paths) = self.engine_paths().cloned() else { return };
        let wanted = self.wanted_ahead(reach);
        if let Some(job) = &self.ahead.busy {
            // One passed meanwhile stops at its next step.
            if !wanted.iter().any(|(_, key, _)| *key == job.key) {
                job.cancelled.store(true, Ordering::Relaxed);
            }
            return;
        }
        match self.next_ahead(wanted) {
            Some((item, key, loose, state, needs_match)) => self.develop_ahead(paths, item, key, loose, state, needs_match),
            None => self.idle_ahead(),
        }
    }

    fn next_ahead(&self, wanted: Vec<(Item, String, Option<String>)>) -> Option<(Item, String, Option<String>, EditState, bool)> {
        for (item, key, loose) in wanted {
            if self.ready_ahead(&key) {
                if self.develop_hold.is_some() {
                    break;
                }
                continue;
            }
            // This helper only develops Film. Keep looking even if the
            // closest photograph uses an external developer.
            if let Some((state, needs_match)) = self.compared_state(&item)
                && state.developer.is_none()
            {
                return Some((item, key, loose, state, needs_match));
            }
        }
        None
    }

    /// The photographs to have ready and their `kept_key`s.
    fn wanted_ahead(&self, reach: host::Reach) -> Vec<(Item, String, Option<String>)> {
        let Some(library) = &self.shelf.library else { return vec![] };
        let Some(open) = library.open_item() else { return vec![] };
        let order = self.shown_items();
        let Some(at) = order.iter().position(|i| i == open) else { return vec![] };
        neighbours(order.len(), at, self.ahead.direction, reach, |i| library.stored_developer(&order[i]).is_none())
            .into_iter()
            .filter_map(|i| self.kept_key(&order[i]).map(|(key, loose)| (order[i].clone(), key, loose)))
            .collect()
    }

    /// There's nothing to do for it: it's in memory, or can't be developed.
    fn ready_ahead(&self, key: &String) -> bool {
        self.ahead.screens.contains(key) || self.ahead.failed.contains(key)
    }

    fn develop_ahead(&mut self, paths: crate::engine::EnginePaths, item: Item, key: String, loose: Option<String>, state: EditState, needs_match: bool) {
        let on_disk = crate::edited_store::renders().contains(&key);
        let engine = match &self.ahead.engine {
            Some(engine) => Some(engine.clone()),
            None if on_disk => None,
            None => {
                self.ahead.engine = EngineClient::start_ahead(paths).ok().map(Arc::new);
                self.ahead.engine.clone()
            }
        };
        self.ahead.sequence += 1;
        let sequence = self.ahead.sequence;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.ahead.busy = Some(Job { key: key.clone(), cancelled: cancelled.clone() });
        let solving = self.solving();
        let space = self.preview_space().to_string();
        let thumbnail = self.filed_key(crate::edited_store::thumbnails(), &item);
        let data = self.engine_paths().map(|p| p.data.clone());
        crate::trace::event("ahead_start", || json!({"name": item.file_name(), "on_disk": on_disk}));
        let started = Instant::now();
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            let developed = (|| -> Result<(Screen, Option<KeptDevelop>)> {
                if on_disk && let Some((picture, size)) = KeptDevelop::load(&key, None) {
                    return Ok((Screen { picture, size }, None));
                }
                // Developing it would download it.
                ensure!(!crate::platform::is_cloud_placeholder(&item.photo), "Only in the cloud");
                let engine = engine.ok_or_else(|| anyhow!("The helper didn't start"))?;
                let generation = 3_000_000_000 + sequence;
                let state = match super::batch::solve_match(&engine, &item.photo, &state, needs_match, &solving, generation, "ahead", None) {
                    Ok((matched, _)) => matched,
                    // Unmatched, as it would open.
                    Err(_) => state,
                };
                ensure!(!cancelled.load(Ordering::Relaxed), crate::engine::Superseded);
                let buffer = FrameBuffer::new(engine.directory(), &format!("ahead-{sequence}.rgba"));
                let kept = develop_screen(&engine, &item.photo, &state, &space, generation, buffer, &cancelled, false)?;
                let (crop, width, height) = (state.crop, kept.width, kept.height);
                // Its strip and grid thumbnail too, as an open photograph's.
                if let Some((key, loose)) = thumbnail {
                    let finish = crate::thumb_compose::Finish::of(&state, data, spektrafilm_io::film120::seed_from_path(&item.photo));
                    let wide = crate::picture::is_wide(&kept.space);
                    OpenThumbnail { item: item.clone(), pixels: kept.pixels.clone(), width, height, wide, crop, finish, key, loose }.file();
                }
                Ok((kept.screen(), Some(kept)))
            })();
            let (screen, kept) = match developed {
                Ok((screen, kept)) => (Ok(screen), kept),
                Err(error) => (Err(error), None),
            };
            crate::trace::event("ahead_done", || json!({
                "name": item.file_name(), "ms": engine::elapsed_ms(started), "error": screen.as_ref().err().map(|e| format!("{e:#}")),
            }));
            let shown = key.clone();
            host::post(move |model: &mut Model| model.developed_ahead(shown, screen));
            if let Some(kept) = kept {
                kept.save(&key, loose.as_deref());
            }
        });
    }

    fn developed_ahead(&mut self, key: String, screen: Result<Screen>) {
        self.ahead.busy = None;
        if self.ahead.paused {
            self.ahead.stop_engine();
        }
        if self.closing {
            return;
        }
        // The thumbnails go on.
        self.mark(dirty::STRIP);
        match screen {
            Ok(screen) => {
                self.ahead.keep(key.clone(), screen.clone());
                if self.screen_key.as_ref() == Some(&key) && self.image.is_none() && !self.shows_exact_screen() {
                    self.show_exact_screen(screen);
                }
            }
            Err(error) if error.is::<crate::engine::Superseded>() => {}
            Err(_) => {
                self.ahead.failed.insert(key);
            }
        }
        self.develop_when_due();
        self.pump_ahead();
    }

    /// Everything wanted is ready: the helper goes if that lasts.
    fn idle_ahead(&mut self) {
        if self.ahead.engine.is_none() {
            return;
        }
        let sequence = self.ahead.sequence;
        host::after(IDLE, move |model: &mut Model| {
            if model.ahead.sequence == sequence && model.ahead.busy.is_none() {
                model.ahead.stop_engine();
            }
        });
    }

    /// Memory is low: the helper and the frames in memory go. Those on disk stay.
    pub(super) fn release_ahead(&mut self) {
        self.ahead.screens.clear();
        self.ahead.paused = true;
        if let Some(job) = &self.ahead.busy {
            job.cancelled.store(true, Ordering::Relaxed);
        } else {
            self.ahead.stop_engine();
        }
    }

    /// Empty Thumbnail Cache: the frames in memory go with those on disk.
    pub fn forget_screens(&mut self) {
        self.ahead.screens.clear();
        self.ahead.failed.clear();
    }

    pub(super) fn close_ahead(&mut self) {
        if let Some(job) = &self.ahead.busy {
            job.cancelled.store(true, Ordering::Relaxed);
        }
        if let Some(engine) = self.ahead.engine.take() {
            engine.stop();
        }
    }

    /// Shows the open photograph's develop at screen size, for exactly its
    /// edits, until the settled one arrives.
    pub(super) fn show_exact_screen(&mut self, screen: Screen) {
        crate::trace::event("exact_shown", || json!({"generation": self.source_generation}));
        self.drop_first_view();
        self.stand_in = None;
        self.placeholder_size = screen.size;
        self.placeholder = Some(screen.picture);
        self.placeholder_exact = true;
        self.hide_activity();
        self.update_histogram();
        self.mark(dirty::CANVAS | dirty::INSPECTOR);
        self.pump_ahead();
    }

    /// The canvas shows the open photograph's develop at screen size, for
    /// its edits as they are.
    pub(super) fn shows_exact_screen(&self) -> bool {
        self.image.is_none() && self.placeholder.is_some() && self.placeholder_exact && self.as_opened
    }

    /// Nothing of the open photograph is developed for `wait`, nor while one
    /// ahead is being decoded, or until it's edited, zoomed into or saved:
    /// it's being passed, or its screen frame is looked at.
    pub(super) fn hold_develop(&mut self, wait: Duration) {
        self.hold_request += 1;
        let request = self.hold_request;
        self.develop_hold = Some((request, Instant::now() + wait));
        let held = move |model: &Model| model.develop_hold.is_some_and(|(r, _)| r == request);
        host::after(wait, move |model: &mut Model| {
            if held(model) {
                model.develop_when_due();
            }
        });
        host::after(LIMIT, move |model: &mut Model| {
            if held(model) {
                model.release_develop();
            }
        });
    }

    /// Ends the hold when its time is up and nothing ahead is being decoded.
    /// With its own screen frame showing, the next photograph goes first.
    fn develop_when_due(&mut self) {
        let Some((_, until)) = self.develop_hold else { return };
        if Instant::now() < until {
            return;
        }
        self.ahead.passing = false;
        if self.image.is_none() && !self.ahead.zoomed {
            if self.shows_exact_screen() {
                self.pump_ahead();
            }
            if self.ahead.busy.is_some() {
                return self.start_first_view();
            }
        }
        self.release_develop();
    }

    pub(super) fn release_develop(&mut self) {
        self.develop_hold = None;
        self.ahead.passing = false;
        if self.source.is_none() || self.closing {
            return;
        }
        if let Some(read) = self.late_placeholder.take()
            && self.image.is_none()
            && self.placeholder.is_none()
        {
            std::thread::spawn(read);
        }
        self.schedule_render();
        self.pump_ahead();
    }

    /// Whether the canvas shows the photograph larger than fits: its whole
    /// develop then doesn't wait for the next photograph's.
    pub fn set_zoomed(&mut self, zoomed: bool) {
        if zoomed {
            self.sharpen_camera_picture();
        }
        if std::mem::replace(&mut self.ahead.zoomed, zoomed) != zoomed && zoomed {
            self.develop_when_due();
        }
    }

    /// As a photograph opens: whether its develop waits. `ready` when its
    /// own screen frame shows or is being read.
    pub(super) fn hold_opened(&mut self, ready: bool, flipping: bool) {
        self.ahead.passing = flipping;
        // Nothing of it is developed; photographs near it that were edited are.
        if self.state.undeveloped {
            let generation = self.source_generation;
            host::after(FLIP, move |model: &mut Model| {
                if generation == model.source_generation {
                    model.ahead.passing = false;
                    model.pump_ahead();
                }
            });
            return;
        }
        let awaited = self.screen_key.as_ref().is_some_and(|key| self.ahead.develops(key));
        // Another developed ahead stops at its next step: this one needs the
        // machine.
        if let Some(job) = self.ahead.busy.as_ref().filter(|_| !ready && !awaited) {
            job.cancelled.store(true, Ordering::Relaxed);
        }
        if ready {
            self.hold_develop(DWELL);
        } else if flipping {
            self.hold_develop(FLIP);
        } else if self.ahead.busy.is_some() {
            self.hold_develop(Duration::ZERO);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_photographs_come_before_the_last_one() {
        let reach = host::Reach { ahead: 2, behind: 1, bytes: 0 };
        let all = |_| true;
        assert_eq!(neighbours(10, 4, 1, reach, all), [5, 6, 3]);
        assert_eq!(neighbours(10, 4, -1, reach, all), [3, 2, 5]);
        assert_eq!(neighbours(10, 9, 1, reach, all), [8]);
        assert_eq!(neighbours(10, 0, -1, reach, all), [1]);
        assert_eq!(neighbours(1, 0, 1, reach, all), [0usize; 0]);
        assert_eq!(neighbours(10, 4, 1, host::Reach::default(), all), [0usize; 0]);
        assert_eq!(neighbours(10, 4, 1, reach, |i| i != 5), [6, 7, 3]);
    }

    #[test]
    fn a_held_open_develop_skips_an_external_neighbour_and_warms_film() {
        let dir = std::env::temp_dir().join(format!("negs-ahead-external-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let photos = dir.join("photos");
        std::fs::create_dir_all(&photos).unwrap();
        let external = Item::photo(photos.join("external.jpg"));
        let film = Item::photo(photos.join("film.jpg"));
        for item in [&external, &film] {
            std::fs::write(&item.photo, b"jpg").unwrap();
        }
        let mut library = negs_library::Library::new(photos, negs_library::Config {
            data: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data"),
            app: "test".into(),
            bin: Box::new(negs_library::FolderBin::new(dir.join("bin"))),
            pairing: true,
            jpeg_until_edited: true,
            sidecars: true,
            id_seed: Some(11),
        }).unwrap();
        let mut edits = library.open(&external).state;
        edits.developer = Some(negs_library::Developer { plugin: "mock".into(), profile: "test".into(), params: negs_library::Json::Null });
        library.edit(edits);
        library.save().unwrap();
        library.open(&film);

        let mut model = Model::new(crate::session::Preferences::default());
        model.shelf.library = Some(library);
        model.develop_hold = Some((0, Instant::now()));
        let external = (external, "external".into(), None);
        let film = (film, "film".into(), None);
        assert!(model.next_ahead(vec![external.clone()]).is_none());
        let Some((item, _, _, _, _)) = model.next_ahead(vec![external, film.clone()]) else { panic!("the Film neighbour was skipped") };
        assert_eq!(item, film.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
