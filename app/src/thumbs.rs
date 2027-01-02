//! The strip's and grid's thumbnails (`windows/src/ui/thumbs.rs`,
//! `PhotoThumbnails` / `EditedThumbnails` / `pumpThumbnails` on the Mac):
//! each photograph's developed thumbnail when there is one, else its
//! embedded preview, read and colour-managed off the UI thread.
//!
//! - **Reading**: a pool of `rules::readers` threads takes the shown
//!   photographs first, then ±32 around the middle of the view; each looks
//!   for the developed thumbnail filed under the photograph's key, then the
//!   last one saved under an older engine (a stand-in, developed again),
//!   else reads the embedded preview (RAW) or the file
//!   (`negs_app::thumbnail::read`). The grid asks by the screen, further the
//!   way it scrolls (`rules::read_order`).
//! - **Stand-ins**: a card reads about a hundred previews a second, fewer
//!   than a fling passes. The thread that reads the folder's shapes also
//!   takes each RAW's small thumbnail (8 KB beside the header), and those
//!   around the view are kept decoded, shown until the preview is read.
//! - **Colour**: every thumbnail arrives as sRGB; the worker converts it to
//!   the window's display (macOS Display P3 / the monitor's ICC profile,
//!   `color_display::active_display_profile`) and wraps the BGRA8 pixels in
//!   a GPUI `RenderImage`. The UI thread never decodes, resamples or
//!   colour-manages: it only takes ready images (GPUI uploads them to its
//!   atlas the first time they're painted).
//! - **Developing** (the pump): once the engine's stamp is known and the edit
//!   view's preview is idle, `rules::helpers` engine processes of their own
//!   develop the missing ones (on screen first, then outward), each the
//!   stored edits at 512 px, cropped, turned and bordered
//!   (`thumb_compose`), saved as a JPEG under its key. The open photograph's
//!   is filed from its preview as it's left (`Host::thumbnail_filed`).
//! - **Memory**: bounded `rules::Lru` caches per size. A `Thumb` owns its
//!   `RenderImage`; when the last reference goes (evicted, the folder
//!   closed, the display changed) the image is queued and released from
//!   GPUI's sprite atlas with `window.drop_image` before the next paint.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::Duration;

use gpui::{RenderImage, Window};
use negs_app::edited_store::{self, Store};
use negs_app::engine::{self, EngineClient};
use negs_app::host;
use negs_app::icc;
use negs_app::model::{Model, dirty};
use negs_app::sheet_rules::{self as rules, Lru, ThumbSize};
use negs_app::thumbnail::Small;
use negs_app::{json as js, state};
use negs_library::{Item, Version};
use serde_json::{Value, json};

use crate::color_display::bgra_to_render_image;

// MARK: Images

/// A thumbnail ready to paint: display-managed BGRA8 in a GPUI image.
pub struct Thumb {
    image: Option<Arc<RenderImage>>,
    pub width: u32,
    pub height: u32,
    /// From under an older engine: shown, and developed again.
    pub stale: bool,
    /// Its image is another's (the canvas's): not released when it goes.
    borrowed: bool,
    /// The graphics card has it: drawing it again costs nothing.
    sent: AtomicBool,
}

impl Thumb {
    pub fn sent(&self) -> bool {
        self.sent.load(Ordering::Relaxed)
    }

    /// It's being drawn, which hands it over.
    pub fn mark_sent(&self) {
        self.sent.store(true, Ordering::Relaxed);
    }

    pub fn image(&self) -> &Arc<RenderImage> {
        self.image.as_ref().expect("a thumb keeps its image until dropped")
    }

    pub fn ratio(&self) -> f64 {
        self.width as f64 / self.height.max(1) as f64
    }

    pub fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

impl Thumb {
    /// An image made elsewhere (the canvas's), to fly as a thumbnail. Its
    /// owner releases it: this one doesn't queue it on drop.
    pub fn wrap(image: Arc<RenderImage>, width: u32, height: u32) -> Thumb {
        Thumb { image: Some(image), width, height, stale: false, borrowed: true, sent: AtomicBool::new(true) }
    }
}

#[cfg(test)]
impl Thumb {
    /// A black thumbnail of `w` × `h`.
    pub fn blank_for_tests(w: u32, h: u32) -> Thumb {
        Thumb { image: Some(crate::color_display::bgra_to_render_image(vec![0; (w * h * 4) as usize], w, h)), width: w, height: h, stale: false, borrowed: false, sent: AtomicBool::new(false) }
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        if let Some(image) = self.image.take().filter(|_| !self.borrowed) {
            release(image);
        }
    }
}

/// Images whose last `Thumb` went, waiting for `flush_drops`.
fn drops() -> &'static Mutex<Vec<Arc<RenderImage>>> {
    static DROPS: OnceLock<Mutex<Vec<Arc<RenderImage>>>> = OnceLock::new();
    DROPS.get_or_init(Mutex::default)
}

/// Queues an image whose last owner went for `window.drop_image` (the mark
/// sprites share the queue).
pub fn release(image: Arc<RenderImage>) {
    drops().lock().unwrap_or_else(|e| e.into_inner()).push(image);
}

/// Releases every dropped thumbnail from GPUI's sprite atlas. Called at the
/// start of each paint of the strip or the grid.
pub fn flush_drops(window: &mut Window) -> usize {
    let images = std::mem::take(&mut *drops().lock().unwrap_or_else(|e| e.into_inner()));
    let count = images.len();
    for image in images {
        let _ = window.drop_image(image);
    }
    count
}

/// How many dropped images are waiting.
#[cfg(test)]
pub fn pending_drops() -> usize {
    drops().lock().unwrap_or_else(|e| e.into_inner()).len()
}

// MARK: The display

struct Display {
    epoch: u64,
    transform: Option<Arc<icc::Transform>>,
}

fn display_lock() -> &'static RwLock<Display> {
    static DISPLAY: OnceLock<RwLock<Display>> = OnceLock::new();
    DISPLAY.get_or_init(|| {
        #[cfg(target_os = "macos")]
        let transform = Some(crate::color_display::macos_display_p3());
        #[cfg(not(target_os = "macos"))]
        let transform = None;
        RwLock::new(Display { epoch: 1, transform })
    })
}

/// The display the workers convert to, and its epoch.
fn display() -> (u64, Option<Arc<icc::Transform>>) {
    let d = display_lock().read().unwrap_or_else(|e| e.into_inner());
    (d.epoch, d.transform.clone())
}

fn display_epoch() -> u64 {
    display_lock().read().unwrap_or_else(|e| e.into_inner()).epoch
}

/// sRGB → display conversion tables: 8-bit decode, and linear → sRGB
/// encode finely enough that interpolating it stays within a code value.
struct Tables {
    decode: [f32; 256],
    encode: Vec<f32>,
}

const ENCODE_STEPS: usize = 16384;

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables {
        decode: std::array::from_fn(|i| crate::color_display::srgb_decode(i as f32 / 255.0)),
        encode: (0..=ENCODE_STEPS).map(|i| crate::color_display::srgb_encode(i as f32 / ENCODE_STEPS as f32)).collect(),
    })
}

#[inline]
fn encode(t: &Tables, linear: f32) -> f32 {
    let p = linear.clamp(0.0, 1.0) * ENCODE_STEPS as f32;
    let i = (p as usize).min(ENCODE_STEPS - 1);
    let f = p - i as f32;
    t.encode[i] + (t.encode[i + 1] - t.encode[i]) * f
}

/// Converts opaque sRGB BGRA8 in place to the display's encoding, as the
/// canvas presents the photograph (`color_display::color_manage_linear_to_bgra`).
/// Without a transform (an sRGB monitor) the pixels are already right.
pub fn manage(bgra: &mut [u8], cm: Option<&icc::Transform>) {
    let Some(cm) = cm else { return };
    let t = tables();
    let last = cm.lut.len() - 1;
    let lastf = last as f32;
    for p in bgra.chunks_exact_mut(4) {
        let lin = [t.decode[p[2] as usize], t.decode[p[1] as usize], t.decode[p[0] as usize]];
        let mut out = [0u8; 3];
        for (c, o) in out.iter_mut().enumerate() {
            let m = cm.matrix[c][0] * lin[0] + cm.matrix[c][1] * lin[1] + cm.matrix[c][2] * lin[2];
            let q = encode(t, m) * lastf;
            let i = (q as usize).min(last);
            let j = (i + 1).min(last);
            let v = cm.lut[i][c] + (cm.lut[j][c] - cm.lut[i][c]) * (q - i as f32);
            *o = (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        p[0] = out[2];
        p[1] = out[1];
        p[2] = out[0];
        p[3] = 255;
    }
}

/// sRGB BGRA8 → a display-managed `Thumb` for the display of `epoch`.
pub(crate) fn make_thumb(mut bgra: Vec<u8>, width: u32, height: u32, stale: bool, cm: Option<&icc::Transform>) -> Option<Arc<Thumb>> {
    if width == 0 || height == 0 || bgra.len() != width as usize * height as usize * 4 {
        return None;
    }
    manage(&mut bgra, cm);
    let image = bgra_to_render_image(bgra, width, height);
    Some(Arc::new(Thumb { image: Some(image), width, height, stale, borrowed: false, sent: AtomicBool::new(false) }))
}

/// The camera's picture as its edits show it: mirrored if `flip`, then
/// turned clockwise by quarters (`crop::Orientation`).
pub(crate) fn turn(bgra: &[u8], width: u32, height: u32, flip: bool, turns: u8) -> (Vec<u8>, u32, u32) {
    let (w, h) = (width as usize, height as usize);
    let (wide, high) = if turns % 2 == 0 { (w, h) } else { (h, w) };
    let mut out = Vec::with_capacity(bgra.len());
    for y in 0..high {
        for x in 0..wide {
            let (from, row) = match turns % 4 {
                0 => (x, y),
                1 => (y, h - 1 - x),
                2 => (w - 1 - x, h - 1 - y),
                _ => (w - 1 - y, x),
            };
            let from = if flip { w - 1 - from } else { from };
            let at = (row * w + from) * 4;
            out.extend_from_slice(&bgra[at..at + 4]);
        }
    }
    (out, wide as u32, high as u32)
}

// MARK: Arrivals

/// A tiny picture, BGRA. Not a `Thumb` till it's drawn: hundreds on the
/// graphics card would each hold on to the texture they share.
struct StandIn {
    bgra: Vec<u8>,
    width: u32,
    height: u32,
}

enum Arrived {
    Edited { item: Item, key: String, thumb: Arc<Thumb>, read: Option<(PathBuf, ThumbSize)>, epoch: u64 },
    Embedded { path: PathBuf, size: ThumbSize, thumb: Option<Arc<Thumb>>, epoch: u64 },
    /// A Library photograph's stand-in (`keep_previews`).
    StandIn { path: PathBuf, picture: StandIn },
    Headers { ratios: Vec<(PathBuf, f64)>, edited_ratios: Vec<(Item, String, f64)>, cloud_placeholders: Vec<PathBuf>, smalls: Vec<(PathBuf, Small)> },
    Small { path: PathBuf, thumb: Option<Arc<Thumb>>, epoch: u64 },
    Developed { item: Item, key: String, thumb: Option<Arc<Thumb>>, found: bool, epoch: u64 },
    /// A cloud-only placeholder file skipped by the background develop worker.
    CloudSkipped { path: PathBuf, key: String },
    /// A developed thumbnail looked for on disk (its embedded preview
    /// already shown) and not there: the pump develops it.
    Missed { path: PathBuf, size: ThumbSize },
}

/// What `Thumbs::drain` took in from worker threads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Drain {
    /// Any result arrived (the view may need to repaint).
    pub any: bool,
    /// A background develop job finished or was skipped, freeing a helper slot.
    pub pump_freed: bool,
}

fn arrivals() -> &'static Mutex<Vec<Arrived>> {
    static ARRIVALS: OnceLock<Mutex<Vec<Arrived>>> = OnceLock::new();
    ARRIVALS.get_or_init(Mutex::default)
}

/// How long results gather before the UI thread is woken for them.
const DELIVERY_WAIT: Duration = Duration::from_millis(50);

/// Hands a worker's result to the UI thread, which is woken once for every
/// result that arrives within `DELIVERY_WAIT`. Each wake syncs the strip and
/// grid, which visits every cell, so one per thumbnail kept the UI thread
/// busy while a large folder's thumbnails arrived (issue #24). The wake is a
/// task posted from a thread of its own: a task posted at once would take the
/// first result in alone, and `Host::after` only works on the UI thread.
/// Anything else that updates the model takes waiting results in sooner.
fn deliver(arrived: Arrived) {
    let mut waiting = arrivals().lock().unwrap_or_else(|e| e.into_inner());
    waiting.push(arrived);
    if waiting.len() == 1 {
        drop(waiting);
        wake_later();
    }
}

/// Posts an empty task `DELIVERY_WAIT` after it's asked: the update after it
/// drains the results (`NegsApp::after_model_update`).
fn wake_later() {
    static WAKER: OnceLock<Option<Mutex<std::sync::mpsc::Sender<()>>>> = OnceLock::new();
    let waker = WAKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let spawned = std::thread::Builder::new().name("negs-thumb-wake".into()).spawn(move || {
            while rx.recv().is_ok() {
                std::thread::sleep(DELIVERY_WAIT);
                while rx.try_recv().is_ok() {}
                WAKES.fetch_add(1, Ordering::Relaxed);
                host::post(|_| {});
            }
        });
        spawned.ok().map(|_| Mutex::new(tx))
    });
    match waker {
        Some(tx) => {
            let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(());
        }
        None => host::post(|model| model.dirty |= dirty::STRIP),
    }
}

/// Wakes posted for arrivals so far (the counting test).
static WAKES: AtomicU64 = AtomicU64::new(0);

/// `Host::thumbnail_filed`: the open photograph's thumbnail, filed from its
/// preview as it was left; converted here, on the filing thread.
pub fn filed_from_host(item: Item, key: String, bgra: Vec<u8>, width: u32, height: u32) {
    let (epoch, cm) = display();
    if let Some(thumb) = make_thumb(bgra, width, height, false, cm.as_deref()) {
        deliver(Arrived::Edited { item, key, thumb, read: None, epoch });
    }
}

// MARK: Wants

/// What a cell needs to find its thumbnail: the item, and the developed
/// one's key (`None` until the engine is known or without a look).
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub item: Item,
    pub key: Option<String>,
    pub loose: Option<String>,
}

/// The key and loose key of `item`'s developed thumbnail with its stored
/// edits, else its unedited look (`unedited`).
///
/// A RAW kept as its camera's JPEG shows the camera's picture instead.
pub fn want(model: &Model, item: &Item, unedited: Option<&str>) -> Want {
    if model.version(item) == Some(Version::Jpeg) {
        return Want { item: item.clone(), key: None, loose: None };
    }
    developed_want(model, item, unedited)
}

/// `want`, developed whichever version is kept.
pub fn developed_want(model: &Model, item: &Item, unedited: Option<&str>) -> Want {
    let none = Want { item: item.clone(), key: None, loose: None };
    let Some(library) = &model.shelf.library else { return none };
    let Some(file) = library.file(item) else { return none };
    let Some(look) = library.look(item).or(unedited) else { return none };
    let Some(stamped) = model.cache_look(item, look) else { return none };
    let look = stamped.as_ref();
    let engine = edited_store::thumbnails().engine();
    KEYS.with(|keys| {
        let mut keys = keys.borrow_mut();
        let known = keys.get(item).filter(|k| k.size == file.size && k.modified == file.modified && k.look == look && k.engine == engine);
        if let Some(known) = known {
            return Want { item: item.clone(), key: known.key.clone(), loose: known.loose.clone() };
        }
        KEYS_MADE.with(|made| made.set(made.get() + 1));
        let want = Want { item: item.clone(), key: edited_store::thumbnails().key(file, item, look), loose: Store::loose_key(file, item, look) };
        if keys.len() >= KEYS_KEPT {
            keys.clear();
        }
        let known = KnownKeys { size: file.size, modified: file.modified, look: look.to_owned(), engine, key: want.key.clone(), loose: want.loose.clone() };
        keys.insert(item.clone(), known);
        want
    })
}

/// An item's keys and what they were made from. Every sync asks every
/// cell's keys, and hashing them anew each time was most of a large
/// folder's sync (issue #24).
struct KnownKeys {
    size: Option<u64>,
    modified: Option<std::time::SystemTime>,
    look: String,
    engine: Option<String>,
    key: Option<String>,
    loose: Option<String>,
}

/// Enough for a few large folders; past it the keys are made again.
const KEYS_KEPT: usize = 50_000;

thread_local! {
    static KEYS: std::cell::RefCell<HashMap<Item, KnownKeys>> = std::cell::RefCell::new(HashMap::new());
    /// Keys made rather than remembered on this thread (the counting test).
    static KEYS_MADE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The unedited look of `photo`, once a library is open (cached in
/// `Library`). None while new photographs have no film: the camera's preview
/// is what they show; and until its lens's name is read, where one picked for
/// others made with it may be remembered.
pub fn unedited_look<'a>(model: &'a Model, photo: &Path) -> Option<&'a str> {
    model.shelf.library.as_ref().and_then(|l| l.unedited_look_of(photo))
}

// MARK: The cache

struct Job {
    item: Item,
    /// What its picture is read from: a RAW's camera JPEG, if it has one.
    file: PathBuf,
    size: ThumbSize,
    /// Only the developed thumbnail on disk: the embedded one's shown.
    edited_only: bool,
    key: Option<String>,
    loose: Option<String>,
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<Vec<Job>>,
    ready: Condvar,
    /// Photographs whose previews are made ahead, while there are no jobs.
    /// Locked after `jobs`.
    /// Each with the file to read, as a `Job`.
    ahead: Mutex<VecDeque<(PathBuf, PathBuf)>>,
}

/// A photograph whose header is to be read.
struct HeaderTask {
    path: PathBuf,
    read_source: bool,
    edited: Option<(Item, String, Option<String>)>,
}

/// The headers still to read, by place in the folder, and where the view is:
/// each batch is the one nearest it then, so a scroll away from where the
/// folder opened finds its shapes and small thumbnails too.
struct HeaderPass {
    tasks: Mutex<Vec<(usize, HeaderTask)>>,
    centre: AtomicUsize,
    /// Photographs left whose files aren't read yet, batches under way included.
    left: AtomicUsize,
}

/// Threads reading headers: a card answers two askers a little faster.
const HEADER_READERS: usize = 2;

impl HeaderPass {
    fn next(&self) -> Vec<HeaderTask> {
        let mut tasks = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        let centre = self.centre.load(Ordering::Relaxed);
        // Farthest first: the nearest come off the end.
        tasks.sort_by_key(|(i, _)| std::cmp::Reverse((i.abs_diff(centre), *i)));
        let from = tasks.len().saturating_sub(rules::HEADER_BATCH);
        tasks.drain(from..).rev().map(|(_, t)| t).collect()
    }
}

/// Small thumbnails to decode, nearest the view first.
#[derive(Default)]
struct SmallQueue {
    jobs: Mutex<std::collections::VecDeque<(PathBuf, Arc<Small>)>>,
    ready: Condvar,
}

/// The small thumbnails' JPEGs kept at most (some 8,000 photographs').
const SMALLS_KEPT: usize = 64 << 20;

/// Counters for the bench and the progress log.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub read: u64,
    pub developed: u64,
    pub filed: u64,
    pub dropped_stale: u64,
}

pub struct Thumbs {
    embedded: [Lru<PathBuf, Arc<Thumb>>; ThumbSize::ALL.len()],
    edited: Lru<String, Arc<Thumb>>,
    /// The cameras' small thumbnails: every RAW's as its JPEG, and those
    /// around the view decoded, or being decoded.
    smalls: HashMap<PathBuf, Arc<Small>>,
    smalls_bytes: usize,
    small: Lru<PathBuf, Arc<Thumb>>,
    small_asked: HashSet<PathBuf>,
    small_queue: Option<Arc<SmallQueue>>,
    /// Each item's most recently shown edited thumbnail, kept across edit saves
    /// until the new key's thumbnail arrives so cropped/rotated/negative frames
    /// never flash back to the raw embedded preview or jump in width.
    last_edited: Lru<Item, Arc<Thumb>>,
    /// What was on screen, turned with its photograph (`rotated`), until the
    /// new key's thumbnail is developed. By that key, so undoing drops it.
    turned: HashMap<String, Arc<Thumb>>,
    /// Each photograph's shape as its embedded preview has it.
    ratios: HashMap<PathBuf, f64>,
    /// Each photograph's shape from its header, read before its thumbnail
    /// so rows and frames don't move as they arrive; and those asked for.
    header_ratios: HashMap<PathBuf, f64>,
    headers_asked: HashSet<PathBuf>,
    header_passes: Vec<Arc<HeaderPass>>,
    reading: HashSet<(PathBuf, ThumbSize)>,
    /// Developed thumbnails' keys looked for on disk already. Without it a
    /// photograph whose embedded preview was read before its key was known
    /// (the store learns the engine's stamp after launch) kept showing the
    /// camera's preview.
    looked_up: HashSet<String>,
    unreadable: HashSet<PathBuf>,
    queue: Option<Arc<Queue>>,
    /// Keys found on disk, being developed, being filed from the open preview,
    /// or that failed to develop.
    on_disk: HashSet<String>,
    developing: HashSet<String>,
    filing: HashSet<String>,
    failed: HashSet<String>,
    /// Cloud-only placeholder files skipped by the background pump so idle
    /// background developing doesn't download every RAW in full (on macOS,
    /// embedded previews still read only byte ranges via `pread`). Keyed by
    /// `(path, key)` so opening and editing a cloud photo re-checks once its
    /// thumbnail key changes.
    cloud_skipped: HashMap<PathBuf, String>,
    /// Cloud placeholders detected off the UI thread by `negs-headers`, so
    /// `pump` skips them immediately without spawning helpers or develop jobs.
    header_cloud: HashSet<PathBuf>,
    /// The Library's, tiny, for scrolling faster than pictures are read. They
    /// outlast a change of display: shown for a moment, their colours may be
    /// the last one's.
    stand_ins: Lru<PathBuf, StandIn>,
    /// Those being drawn, and whether since `age_stand_ins`.
    drawn_stand_ins: RefCell<HashMap<PathBuf, (Arc<Thumb>, bool)>>,
    /// The camera JPEGs beside RAWs (`follow_jpegs`).
    jpegs: HashMap<PathBuf, PathBuf>,
    /// Whose previews were asked for ahead (`keep_previews`).
    previews_asked: HashSet<PathBuf>,
    /// Remembered aspect ratios of developed thumbnails by key and by item,
    /// kept across pixel LRU evictions and display profile changes so scrolling
    /// never flips cropped/rotated/bordered photos back to their uncropped
    /// ratio and triggers mid-scroll layout jumps.
    edited_ratios: HashMap<String, f64>,
    last_edited_ratios: HashMap<Item, f64>,
    /// Keys of edited cells whose on-disk developed thumbnail header has
    /// already been checked by `negs-headers`.
    edited_headers_asked: HashSet<String>,
    /// Shown when the cache was emptied: they stay on screen until each is
    /// developed again (`emptyThumbnailCache`).
    redo: HashSet<String>,
    helpers: Vec<Arc<EngineClient>>,
    /// Loupe's own (`develop_large`): someone waits for what it develops.
    large: Option<Arc<EngineClient>>,
    plugin_pool: Arc<negs_app::plugin::PluginPool>,
    plugin_idle: Arc<PluginIdle>,
    busy: usize,
    /// Last `(on_screen, open, low_power)` snapshot where every candidate
    /// within `DEVELOP_REACH` was already developed, skipped or failed, so
    /// repeated `pump()` calls skip scanning until the viewport scrolls or the
    /// list, cache, or keys change.
    pump_exhausted: Option<(std::ops::Range<usize>, Option<usize>, bool)>,
    generation: Arc<AtomicU64>,
    /// The folder whose thumbnails are cached; another clears them.
    folder: Option<PathBuf>,
    /// Counts arrivals: a view painted at an older one paints again.
    pub revision: u64,
    /// Counts changes to any photograph's effective aspect ratio (strip/grid layout).
    pub ratio_revision: u64,
    /// Counts cache/display invalidations that require views to re-request reads/develops.
    pub request_revision: u64,
    /// Counts folder changes, so views know when `read_headers` must re-scan.
    pub folder_generation: u64,
    /// No new developing while the sheet flies (`grid::start_flight`).
    pub held: bool,
    pub stats: Stats,
}

impl Default for Thumbs {
    fn default() -> Self {
        let lru = |s: ThumbSize| {
            let (bytes, count) = s.cache_limits();
            Lru::new(bytes, count)
        };
        Self {
            embedded: ThumbSize::ALL.map(lru),
            edited: Lru::new(EDITED_ROOM.0, EDITED_ROOM.1),
            smalls: HashMap::new(),
            smalls_bytes: 0,
            small: Lru::new(64 << 20, 2000),
            small_asked: HashSet::new(),
            small_queue: None,
            last_edited: Lru::new(EDITED_ROOM.0, EDITED_ROOM.1),
            turned: HashMap::new(),
            ratios: HashMap::new(),
            header_ratios: HashMap::new(),
            headers_asked: HashSet::new(),
            jpegs: HashMap::new(),
            previews_asked: HashSet::new(),
            stand_ins: Lru::new(rules::STAND_INS_BYTES, usize::MAX),
            drawn_stand_ins: RefCell::default(),
            header_passes: vec![],
            reading: HashSet::new(),
            looked_up: HashSet::new(),
            unreadable: HashSet::new(),
            queue: None,
            on_disk: HashSet::new(),
            developing: HashSet::new(),
            filing: HashSet::new(),
            failed: HashSet::new(),
            cloud_skipped: HashMap::new(),
            header_cloud: HashSet::new(),
            edited_ratios: HashMap::new(),
            last_edited_ratios: HashMap::new(),
            edited_headers_asked: HashSet::new(),
            redo: HashSet::new(),
            helpers: vec![],
            large: None,
            plugin_pool: Arc::new(negs_app::plugin::PluginPool::thumbnails()),
            plugin_idle: Arc::new(PluginIdle::default()),
            busy: 0,
            pump_exhausted: None,
            generation: Arc::default(),
            folder: None,
            revision: 0,
            ratio_revision: 0,
            request_revision: 0,
            folder_generation: 0,
            held: false,
            stats: Stats::default(),
        }
    }
}

/// The developed thumbnails kept: bytes and count.
const EDITED_ROOM: (usize, usize) = (160 << 20, 600);

fn slot(size: ThumbSize) -> usize {
    size as usize
}

impl Thumbs {
    /// The edited thumbnail currently representing `want`: the exact match for
    /// `want.key`, else the last edited thumbnail shown for `want.item` while
    /// its new key is being filed or developed.
    fn edited_for(&self, want: &Want) -> Option<&Arc<Thumb>> {
        let key = want.key.as_ref()?;
        self.edited.peek(key).or_else(|| self.turned.get(key)).or_else(|| self.last_edited.peek(&want.item))
    }

    fn edited_ratio_for(&self, item: &Item, key: &String) -> Option<f64> {
        self.edited
            .peek(key)
            .map(|t| t.ratio())
            .or_else(|| self.edited_ratios.get(key).copied())
            .or_else(|| self.turned.get(key).map(|t| t.ratio()))
            .or_else(|| self.last_edited.peek(item).map(|t| t.ratio()))
            .or_else(|| self.last_edited_ratios.get(item).copied())
    }

    fn in_folder(&self, path: &Path) -> bool {
        self.folder.as_ref().is_none_or(|f| path.parent().is_some_and(|p| negs_app::session::same_path(p, f)))
    }

    fn insert_edited(&mut self, item: Item, key: String, thumb: Arc<Thumb>) -> bool {
        let known = self.ratios.get(&item.photo).or_else(|| self.header_ratios.get(&item.photo)).copied();
        let old = self.edited_ratio_for(&item, &key).map(|r| rules::kept_ratio(known, r)).or(known);
        let thumb_ratio = thumb.ratio();
        let new = rules::kept_ratio(known, thumb_ratio);
        self.edited_ratios.insert(key.clone(), thumb_ratio);
        self.last_edited_ratios.insert(item.clone(), thumb_ratio);
        let bytes = thumb.bytes();
        self.turned.remove(&key);
        self.edited.insert(key, thumb.clone(), bytes);
        self.last_edited.insert(item, thumb, bytes);
        old != Some(new)
    }

    /// The thumbnail to paint for `want` at `size`: its developed one (or the
    /// last developed one shown for this item while a new edit is being filed),
    /// else its embedded preview at this size or another, else the camera's
    /// small thumbnail.
    pub fn shown(&self, want: &Want, size: ThumbSize) -> Option<Arc<Thumb>> {
        self.picture(want, size).or_else(|| self.stand_in(want))
    }

    /// `shown`, but no stand-in.
    pub fn picture(&self, want: &Want, size: ThumbSize) -> Option<Arc<Thumb>> {
        if let Some(t) = self.edited_for(want) {
            return Some(t.clone());
        }
        let path = &want.item.photo;
        std::iter::once(size).chain(ThumbSize::ALL).find_map(|s| self.embedded[slot(s)].peek(path)).or_else(|| self.small.peek(path)).cloned()
    }

    /// What can be drawn of `want` at no cost while its picture waits to be
    /// handed to the graphics card: another size already there, or its
    /// stand-in.
    pub fn meanwhile(&self, want: &Want) -> Option<Arc<Thumb>> {
        let path = &want.item.photo;
        self.embedded.iter().rev().filter_map(|lru| lru.peek(path)).find(|t| t.sent()).cloned().or_else(|| self.stand_in(want))
    }

    fn stand_in(&self, want: &Want) -> Option<Arc<Thumb>> {
        let path = &want.item.photo;
        let mut drawn = self.drawn_stand_ins.borrow_mut();
        if let Some((thumb, used)) = drawn.get_mut(path) {
            *used = true;
            return Some(thumb.clone());
        }
        let picture = self.stand_ins.peek(path)?;
        let thumb = make_thumb(picture.bgra.clone(), picture.width, picture.height, false, None)?;
        drawn.insert(path.clone(), (thumb.clone(), true));
        Some(thumb)
    }

    /// Lets go of the stand-ins not drawn since the last call (each frame).
    pub fn age_stand_ins(&mut self) {
        self.drawn_stand_ins.get_mut().retain(|_, (_, used)| std::mem::take(used));
    }

    /// The photograph's shape as shown: its developed thumbnail's (cropped
    /// and turned), else its embedded preview's, else its header's; `None`
    /// before any is read. A developed thumbnail within rounding of the
    /// shape known keeps it (`kept_ratio`): rows don't move as they arrive.
    pub fn ratio(&self, want: &Want) -> Option<f64> {
        let path = &want.item.photo;
        let known = self.ratios.get(path).or_else(|| self.header_ratios.get(path)).copied();
        match want.key.as_ref().and_then(|k| self.edited_ratio_for(&want.item, k)) {
            Some(r) => Some(rules::kept_ratio(known, r)),
            None => known,
        }
    }

    /// `want`'s photograph was turned a quarter: `was`, what it showed, turns
    /// with it at once.
    pub fn rotated(&mut self, want: &Want, was: &Thumb, clockwise: bool) {
        let Some(key) = want.key.clone().filter(|k| !self.edited.contains(k)) else { return };
        let Some(bgra) = was.image().as_bytes(0) else { return };
        let (bgra, width, height) = turn(bgra, was.width, was.height, false, if clockwise { 1 } else { 3 });
        if let Some(thumb) = make_thumb(bgra, width, height, true, None) {
            self.turned.insert(key, thumb);
            self.ratio_revision += 1;
            self.revision += 1;
        }
    }

    /// Marks the pump as having potential new work (called when the cell list,
    /// open photo, sidecar looks, or engine stamp change).
    pub fn reset_pump(&mut self) {
        self.pump_exhausted = None;
    }

    /// Notes that the open photograph's thumbnail is being filed from its
    /// preview (`Model::file_open_thumbnail`), so the pump doesn't duplicate it.
    pub fn note_filing(&mut self, key: String) {
        self.filing.insert(key);
    }

    /// Lets every cached image go (each is released from the atlas at the
    /// next paint), and forgets what's being read.
    pub fn clear(&mut self) {
        for lru in &mut self.embedded {
            lru.clear();
        }
        self.edited.clear();
        self.last_edited.clear();
        self.turned.clear();
        self.small.clear();
        self.small_asked.clear();
        if let Some(queue) = &self.small_queue {
            queue.jobs.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        self.reading.clear();
        self.looked_up.clear();
        self.filing.clear();
        if let Some(queue) = &self.queue {
            queue.jobs.lock().unwrap_or_else(|e| e.into_inner()).clear();
        }
        self.pump_exhausted = None;
        self.request_revision += 1;
        self.revision += 1;
    }

    /// The thumbnail cache was emptied on disk: nothing is found there any
    /// more, and the open folder's are developed again; those on screen
    /// stay until each arrives.
    pub fn emptied(&mut self) {
        self.on_disk.clear();
        self.failed.clear();
        self.cloud_skipped.clear();
        self.looked_up.clear();
        self.filing.clear();
        self.redo = self.edited.keys().cloned().collect();
        self.pump_exhausted = None;
        self.previews_asked.clear();
        self.request_revision += 1;
        self.revision += 1;
    }

    /// The window moved to a display with another profile (or the profile
    /// changed): what's cached was converted for the old one, so it goes and
    /// is read again for the new one. Results still under way are dropped.
    pub fn set_display(&mut self, transform: Option<Arc<icc::Transform>>) {
        {
            let mut d = display_lock().write().unwrap_or_else(|e| e.into_inner());
            d.epoch += 1;
            d.transform = transform;
        }
        self.clear();
    }

    /// A folder opened: the last one's thumbnails go.
    pub fn set_folder(&mut self, folder: Option<PathBuf>) {
        if self.folder != folder {
            self.folder = folder;
            self.clear();
            self.ratios.clear();
            self.header_ratios.clear();
            self.headers_asked.clear();
            for pass in self.header_passes.drain(..) {
                pass.tasks.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }
            self.smalls.clear();
            self.smalls_bytes = 0;
            self.edited_ratios.clear();
            self.last_edited_ratios.clear();
            self.edited_headers_asked.clear();
            self.unreadable.clear();
            self.cloud_skipped.clear();
            self.header_cloud.clear();
            self.previews_asked.clear();
            self.stand_ins.clear();
            self.drawn_stand_ins.take();
            if let Some(queue) = &self.queue {
                queue.ahead.lock().unwrap_or_else(|e| e.into_inner()).clear();
            }
            self.ratio_revision += 1;
            self.folder_generation += 1;
        }
    }

    /// Takes what the workers finished.
    pub fn drain(&mut self) -> Drain {
        let arrived = std::mem::take(&mut *arrivals().lock().unwrap_or_else(|e| e.into_inner()));
        let mut out = Drain { any: !arrived.is_empty(), pump_freed: false };
        for a in arrived {
            let (_, pump_freed) = self.arrived(a);
            out.pump_freed |= pump_freed;
        }
        out
    }

    fn arrived(&mut self, arrived: Arrived) -> (bool, bool) {
        let now = display_epoch();
        let request_revision = self.request_revision;
        self.revision += 1;
        let (ratios_changed, pump_freed) = match arrived {
            Arrived::Headers { ratios, edited_ratios, cloud_placeholders, smalls } => {
                for (path, small) in smalls {
                    if self.in_folder(&path) && self.smalls_bytes + small.bytes() <= SMALLS_KEPT {
                        self.smalls_bytes += small.bytes();
                        if let Some(old) = self.smalls.insert(path, Arc::new(small)) {
                            self.smalls_bytes -= old.bytes();
                        }
                        // The views ask for those near them (`read_small`).
                        self.request_revision = request_revision + 1;
                    }
                }
                for p in cloud_placeholders {
                    if self.in_folder(&p) {
                        self.header_cloud.insert(p);
                    }
                }
                let mut changed = false;
                for (path, ratio) in ratios {
                    if !self.in_folder(&path) {
                        continue;
                    }
                    let prev = self.header_ratios.insert(path.clone(), ratio);
                    if !self.ratios.contains_key(&path) && prev != Some(ratio) {
                        changed = true;
                    }
                }
                for (item, key, ratio) in edited_ratios {
                    if !self.in_folder(&item.photo) {
                        continue;
                    }
                    let known = self.ratios.get(&item.photo).or_else(|| self.header_ratios.get(&item.photo)).copied();
                    let old = self.edited_ratio_for(&item, &key).map(|r| rules::kept_ratio(known, r)).or(known);
                    let new = rules::kept_ratio(known, ratio);
                    self.edited_ratios.insert(key, ratio);
                    self.last_edited_ratios.entry(item).or_insert(ratio);
                    if old != Some(new) {
                        changed = true;
                    }
                }
                (changed, false)
            }
            Arrived::StandIn { path, picture } => {
                if self.in_folder(&path) {
                    let bytes = picture.bgra.len();
                    self.stand_ins.insert(path, picture, bytes);
                }
                (false, false)
            }
            Arrived::Edited { item, key, thumb, read, epoch } => {
                let filed = read.is_none();
                if let Some(read) = read {
                    self.reading.remove(&read);
                }
                self.on_disk.insert(key.clone());
                self.filing.remove(&key);
                if filed {
                    self.stats.filed += 1;
                    self.failed.remove(&key);
                    self.redo.remove(&key);
                }
                if epoch != now || !self.in_folder(&item.photo) {
                    self.stats.dropped_stale += 1;
                    return (false, false);
                }
                self.stats.read += 1;
                let changed = self.insert_edited(item, key, thumb);
                (changed, false)
            }
            Arrived::Small { path, thumb, epoch } => {
                // One converted for another display was asked for anew since.
                if epoch == now {
                    self.small_asked.remove(&path);
                    match thumb {
                        Some(thumb) if self.in_folder(&path) => {
                            let bytes = thumb.bytes();
                            self.small.insert(path, thumb, bytes);
                        }
                        Some(_) => {}
                        None => {
                            self.smalls.remove(&path);
                        }
                    }
                }
                (false, false)
            }
            Arrived::Missed { path, size } => {
                self.reading.remove(&(path, size));
                (false, false)
            }
            Arrived::Embedded { path, size, thumb, epoch } => {
                self.reading.remove(&(path.clone(), size));
                match thumb {
                    Some(_) if epoch != now => {
                        self.stats.dropped_stale += 1;
                        (false, false)
                    }
                    Some(thumb) => {
                        // The header's shape, unless the thumbnail's differs by
                        // more than its rounding: frames don't move as they arrive.
                        let old = self.ratios.get(&path).or_else(|| self.header_ratios.get(&path)).copied();
                        let ratio = rules::kept_ratio(self.header_ratios.get(&path).copied(), thumb.ratio());
                        self.ratios.insert(path.clone(), ratio);
                        self.stats.read += 1;
                        let bytes = thumb.bytes();
                        self.embedded[slot(size)].insert(path, thumb, bytes);
                        (old != Some(ratio), false)
                    }
                    None => {
                        self.unreadable.insert(path);
                        (false, false)
                    }
                }
            }
            Arrived::Developed { item, key, thumb, found, epoch } => {
                self.busy = self.busy.saturating_sub(1);
                self.developing.remove(&key);
                self.redo.remove(&key);
                self.pump_exhausted = None;
                let mut changed = false;
                match thumb {
                    Some(thumb) => {
                        self.stats.developed += 1;
                        self.on_disk.insert(key.clone());
                        if epoch == now && self.in_folder(&item.photo) {
                            changed = self.insert_edited(item, key, thumb);
                        } else {
                            self.stats.dropped_stale += 1;
                        }
                    }
                    None if found => {
                        self.on_disk.insert(key);
                    }
                    None => {
                        self.failed.insert(key);
                    }
                }
                (changed, true)
            }
            Arrived::CloudSkipped { path, key } => {
                self.busy = self.busy.saturating_sub(1);
                self.developing.remove(&key);
                self.redo.remove(&key);
                self.pump_exhausted = None;
                self.cloud_skipped.insert(path, key);
                (false, true)
            }
        };
        if ratios_changed {
            self.ratio_revision += 1;
        }
        (ratios_changed, pump_freed)
    }

    /// Reads the shapes (and detects cloud-only placeholders) of `cells` not
    /// known yet from their headers — and for edited cells, from any cached
    /// developed thumbnail header on disk — nearest `centre` first, on a
    /// thread, a batch at a time (`PhotoAspects.read`).
    pub fn read_headers(&mut self, cells: &[crate::strip::Cell], centre: usize) {
        let mut missing: Vec<(usize, HeaderTask)> = Vec::new();
        for (i, c) in cells.iter().enumerate() {
            let path = &c.want.item.photo;
            // Its shape may be known from its preview, read first: its small
            // thumbnail is still wanted for when that has gone.
            let read_source = !self.headers_asked.contains(path) && !(self.ratios.contains_key(path) && self.smalls.contains_key(path));
            let edited = (c.summary.edited || c.want.item.variant.is_some())
                .then(|| c.want.key.as_ref())
                .flatten()
                .filter(|k| !self.edited.contains(*k) && !self.edited_ratios.contains_key(*k) && !self.edited_headers_asked.contains(*k))
                .map(|k| (c.want.item.clone(), k.clone(), c.want.loose.clone()));
            if read_source || edited.is_some() {
                missing.push((i, HeaderTask { path: path.clone(), read_source, edited }));
            }
        }
        if missing.is_empty() {
            return;
        }
        for (_, task) in &missing {
            if task.read_source {
                self.headers_asked.insert(task.path.clone());
            }
            if let Some((_, key, _)) = &task.edited {
                self.edited_headers_asked.insert(key.clone());
            }
        }
        let left = missing.iter().filter(|(_, t)| t.read_source).count();
        let pass = Arc::new(HeaderPass { tasks: Mutex::new(missing), centre: AtomicUsize::new(centre), left: AtomicUsize::new(left) });
        self.header_passes.retain(|p| p.left.load(Ordering::Relaxed) > 0);
        self.header_passes.push(pass.clone());
        for _ in 0..HEADER_READERS {
            let pass = pass.clone();
            let _ = std::thread::Builder::new().name("negs-headers".into()).spawn(move || {
                negs_app::thumbnail::com_thread();
                let store = edited_store::thumbnails();
                loop {
                    let batch = pass.next();
                    if batch.is_empty() {
                        break;
                    }
                    let mut ratios = Vec::new();
                    let mut edited_ratios = Vec::new();
                    let mut cloud_placeholders = Vec::new();
                    let mut smalls = Vec::new();
                    for task in &batch {
                        if task.read_source {
                            if negs_app::platform::is_cloud_placeholder(&task.path) {
                                cloud_placeholders.push(task.path.clone());
                            } else {
                                let (ratio, small) = negs_app::thumbnail::header(&task.path);
                                ratios.extend(ratio.map(|r| (task.path.clone(), r)));
                                smalls.extend(small.map(|s| (task.path.clone(), s)));
                            }
                        }
                        if let Some((item, key, loose)) = &task.edited {
                            let found = store.contains(key).then(|| key.clone()).or_else(|| loose.as_deref().and_then(|l| store.previous(l)));
                            if let Some(found) = found
                                && let Some(r) = negs_app::thumbnail::header_ratio(&store.path(&found))
                            {
                                edited_ratios.push((item.clone(), key.clone(), r));
                            }
                        }
                    }
                    deliver(Arrived::Headers { ratios, edited_ratios, cloud_placeholders, smalls });
                    pass.left.fetch_sub(batch.iter().filter(|t| t.read_source).count(), Ordering::Relaxed);
                }
            });
        }
    }

    /// The headers nearest `centre` are read next.
    pub fn headers_from(&self, centre: usize) {
        for pass in &self.header_passes {
            pass.centre.store(centre, Ordering::Relaxed);
        }
    }

    /// Whether a scroll does better to leave the card to the headers: they
    /// are still being read, and bring small thumbnails for most
    /// photographs, a hundred for the time ten previews take.
    pub fn headers_first(&self) -> bool {
        let left: usize = self.header_passes.iter().map(|p| p.left.load(Ordering::Relaxed)).sum();
        left > 0 && self.smalls.len() * 2 > self.headers_asked.len().saturating_sub(left)
    }

    /// Decodes the small thumbnails of `cells` within `SMALL_REACH` of
    /// `centre`, nearest first, replacing what was asked before.
    pub fn read_small(&mut self, cells: &[crate::strip::Cell], centre: usize) {
        if self.smalls.is_empty() || cells.is_empty() {
            return;
        }
        let queue = self.small_queue.get_or_insert_with(start_small_readers).clone();
        let mut queued = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
        for (path, _) in queued.drain(..) {
            self.small_asked.remove(&path);
        }
        let centre = centre.min(cells.len() - 1);
        let near = |d: usize| [centre.checked_sub(d), Some(centre + d).filter(|&i| d > 0 && i < cells.len())];
        for index in (0..=rules::SMALL_REACH).flat_map(near).flatten() {
            let path = &cells[index].want.item.photo;
            if self.small.contains(path) {
                self.small.touch(path);
            } else if let Some(small) = self.smalls.get(path)
                && self.small_asked.insert(path.clone())
            {
                queued.push_back((path.clone(), small.clone()));
            }
        }
        if !queued.is_empty() {
            queue.ready.notify_all();
        }
    }

    /// Room for the `on_screen` photographs of a grid at `size` and those
    /// read ahead of them, developed or not.
    pub fn make_room(&mut self, size: ThumbSize, on_screen: usize) {
        let (bytes, count) = size.cache_room(on_screen);
        self.embedded[slot(size)].set_limits(bytes, count);
        let kept = on_screen * size.screens().1;
        let (bytes, count) = (EDITED_ROOM.0.max(kept * rules::cost(rules::EDITED_LONG_SIDE)), EDITED_ROOM.1.max(kept));
        self.edited.set_limits(bytes, count);
        self.last_edited.set_limits(bytes, count);
    }

    /// What's asked for outlives everything else in the caches.
    fn keep(&mut self, wants: &[&Want]) {
        // At every size: another stands in until this one's read (`shown`).
        for lru in &mut self.embedded {
            lru.keep(wants.iter().map(|w| &w.item.photo));
        }
        let keys: Vec<&String> = wants.iter().filter_map(|w| w.key.as_ref()).collect();
        self.edited.keep(keys.into_iter());
        self.last_edited.keep(wants.iter().map(|w| &w.item));
    }

    /// Asks for `wants` at `size`, most wanted first (replacing what was
    /// asked before at this size but what's already being read).
    pub fn read(&mut self, wants: &[&Want], size: ThumbSize) {
        self.keep(wants);
        let queue = self.queue.get_or_insert_with(start_readers).clone();
        let mut queued = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
        let mut kept = Vec::with_capacity(queued.len());
        for job in queued.drain(..) {
            if job.size == size {
                // Not taken yet: asked for again below, in today's order.
                if let Some(key) = &job.key {
                    self.looked_up.remove(key);
                }
                self.reading.remove(&(job.item.photo, job.size));
            } else {
                kept.push(job);
            }
        }
        *queued = kept;
        // What's wanted goes last from the caches, the most wanted at the end.
        for want in wants.iter().rev() {
            for lru in &mut self.embedded {
                lru.touch(&want.item.photo);
            }
            if let Some(key) = &want.key {
                self.edited.touch(key);
                self.last_edited.touch(&want.item);
            }
        }
        for want in wants {
            let path = &want.item.photo;
            let has_edited = want.key.as_ref().is_some_and(|k| self.edited.contains(k));
            // The strip's (432) serves the grid's smaller size (384) as well;
            // a previous edited thumbnail for this item already covers it too.
            let covered = (want.key.is_some() && self.last_edited.contains(&want.item))
                || ThumbSize::ALL.iter().any(|s| s.pixels() >= size.pixels() && self.embedded[slot(*s)].contains(path));
            if has_edited || self.unreadable.contains(path) {
                continue;
            }
            // Covered by an embedded preview or a previous edited thumbnail:
            // only check for the new developed thumbnail on disk, once.
            let edited_only = covered;
            if edited_only {
                let Some(key) = &want.key else { continue };
                if self.looked_up.contains(key) || self.developing.contains(key) || self.failed.contains(key) {
                    continue;
                }
            }
            if !self.reading.insert((path.clone(), size)) {
                continue;
            }
            if let Some(key) = &want.key {
                self.looked_up.insert(key.clone());
            }
            let file = self.jpegs.get(path).unwrap_or(path).clone();
            queued.push(Job { item: want.item.clone(), file, size, edited_only, key: want.key.clone(), loose: want.loose.clone() });
        }
        queue.ready.notify_all();
    }

    /// A RAW with its camera JPEG shows that file, not the RAW's own preview:
    /// the two can differ.
    pub fn follow_jpegs<'a>(&mut self, model: &Model, photos: impl Iterator<Item = &'a PathBuf>) {
        let Some(library) = &model.shelf.library else { return };
        for photo in photos {
            let jpeg = library.camera_jpeg(photo);
            if self.jpegs.get(photo).map(PathBuf::as_path) == jpeg {
                continue;
            }
            match jpeg {
                Some(jpeg) => self.jpegs.insert(photo.clone(), jpeg.to_owned()),
                None => self.jpegs.remove(photo),
            };
            for lru in &mut self.embedded {
                lru.remove(photo);
            }
            self.previews_asked.remove(photo);
        }
    }

    /// Keeps a preview of each of `photos` on disk, and a stand-in in memory,
    /// in their order, whenever the readers have nothing else to do:
    /// scrolling to them then reads those and not the photographs. As many
    /// as the store holds.
    pub fn keep_previews<'a>(&mut self, photos: impl Iterator<Item = &'a PathBuf>) {
        let room = (rules::PREVIEWS_LIMIT / rules::PREVIEW_BYTES) as usize;
        let new: Vec<PathBuf> = photos.take(room).filter(|p| !self.previews_asked.contains(*p)).cloned().collect();
        if new.is_empty() {
            return;
        }
        self.previews_asked.extend(new.iter().cloned());
        let queue = self.queue.get_or_insert_with(start_readers);
        let _jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
        queue.ahead.lock().unwrap_or_else(|e| e.into_inner()).extend(new.into_iter().map(|p| {
            let file = self.jpegs.get(&p).unwrap_or(&p).clone();
            (p, file)
        }));
        queue.ready.notify_all();
    }

    /// Jobs not yet taken by a reader, and those being read.
    pub fn outstanding(&self) -> usize {
        self.reading.len() + self.busy
    }

    // MARK: Developing

    /// Develops what's missing within `on_screen` and `±DEVELOP_REACH`, in the
    /// exact order of `rules::pump_order`, without cloning or sorting all
    /// items. `on_screen` and `open` index `cells`. The open photograph's own
    /// thumbnail is filed from its settled preview when clean (costing no
    /// background develop), with the background pump as a fallback in the grid
    /// if no matching preview is kept.
    pub fn pump(&mut self, model: &mut Model, cells: &[crate::strip::Cell], on_screen: std::ops::Range<usize>, open: Option<usize>) {
        if self.held {
            return;
        }
        let low_power = machine::low_power();
        if self.pump_exhausted.as_ref().is_some_and(|(r, o, lp)| *r == on_screen && *o == open && *lp == low_power) {
            return;
        }
        let Some(paths) = model.engine_paths().cloned() else { return };
        if model.shelf.library.is_none() {
            return;
        }
        if edited_store::thumbnails().engine().is_none() {
            return edited_store::read_stamp(paths, |model| model.dirty |= dirty::STRIP);
        }
        // Nor beside a photograph developed ahead: its end pumps again.
        if !model.render_idle() || model.developing_ahead() {
            return;
        }
        // File the open photograph's thumbnail from its settled preview before
        // checking helper capacity: filing uses the preview already in memory,
        // so it shouldn't wait behind busy background helpers or stay stuck at
        // the camera preview when the grid opens early (or while in the strip).
        let mut open_pending = false;
        if let Some(open_idx) = open.filter(|&i| i < cells.len()) {
            let want = &cells[open_idx].want;
            if let Some(key) = want.key.as_ref() {
                let done = self.cloud_skipped.get(&want.item.photo).is_some_and(|skipped_key| skipped_key == key)
                    || self.edited.peek(key).is_some_and(|t| !t.stale && !self.redo.contains(key))
                    || self.on_disk.contains(key)
                    || self.developing.contains(key)
                    || self.filing.contains(key)
                    || self.failed.contains(key);
                if !done {
                    if let Some(filed_key) = model.file_settled_open_thumbnail() {
                        let matches = filed_key == *key;
                        self.filing.insert(filed_key);
                        if !matches {
                            open_pending = true;
                        }
                    } else if !model.render_failed {
                        open_pending = true;
                    }
                }
            }
        }
        let target = rules::helpers(machine::cores(), machine::memory(), low_power);
        if self.busy >= target {
            return;
        }
        let mut hit_target = false;
        for index in PumpCandidates::new(cells.len(), on_screen.clone(), open, low_power) {
            if self.busy >= target {
                hit_target = true;
                break;
            }
            if open == Some(index) && !model.shelf.in_grid {
                continue;
            }
            let want = &cells[index].want;
            let Some(key) = want.key.as_ref() else { continue };
            let done = self.cloud_skipped.get(&want.item.photo).is_some_and(|skipped_key| skipped_key == key)
                || self.edited.peek(key).is_some_and(|t| !t.stale && !self.redo.contains(key))
                || self.on_disk.contains(key)
                || self.developing.contains(key)
                || self.filing.contains(key)
                || self.failed.contains(key);
            if done {
                continue;
            }
            let key = key.clone();
            // Skip cloud placeholders already detected off the UI thread by
            // `negs-headers` without spawning helpers or develop jobs. Removing
            // from `header_cloud` here ensures that editing the photo later
            // (new key) still re-checks via the worker fallback.
            if self.header_cloud.remove(&want.item.photo) {
                self.cloud_skipped.insert(want.item.photo.clone(), key);
                if open == Some(index) {
                    open_pending = false;
                }
                continue;
            }
            self.cloud_skipped.remove(&want.item.photo);
            let Some(job) = develop_job(model, want, key.clone()) else {
                self.failed.insert(key);
                if open == Some(index) {
                    open_pending = false;
                }
                continue;
            };
            while self.helpers.len() < target {
                match EngineClient::start_thumbnails(paths.clone()) {
                    Ok(engine) => self.helpers.push(Arc::new(engine)),
                    Err(_) => return,
                }
            }
            let engine = self.helpers[self.busy % self.helpers.len()].clone();
            let plugin_pool = self.plugin_pool.clone();
            let plugin_idle = self.plugin_idle.clone();
            self.busy += 1;
            self.developing.insert(key);
            if open == Some(index) {
                open_pending = false;
            }
            let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1_000_000;
            let _ = std::thread::Builder::new().name("negs-develop".into()).spawn(move || run_develop(engine, plugin_pool, plugin_idle, job, generation));
        }
        if !hit_target && !open_pending && self.busy == 0 && !cells.is_empty() && (!on_screen.is_empty() || open.is_some()) {
            self.pump_exhausted = Some((on_screen, open, low_power));
        }
        // Fewer helpers in Low Power: the spare one goes once it's idle.
        if self.busy == 0 && self.helpers.len() > target {
            self.helpers.truncate(target);
        }
    }

    /// Develops `item` as it is now, `long_side` large, for Loupe: to be run
    /// on a thread of its own. It files the thumbnail too. None while there's
    /// no engine, or without a film.
    pub fn develop_large(&mut self, model: &Model, item: &Item, long_side: u32) -> Option<impl FnOnce() -> Option<Arc<Thumb>> + Send + use<>> {
        let paths = model.engine_paths()?.clone();
        let want = developed_want(model, item, unedited_look(model, &item.photo));
        if want.key.is_none() {
            edited_store::read_stamp(paths.clone(), |model| model.dirty |= dirty::STRIP);
        }
        let mut job = develop_job(model, &want, want.key.clone().unwrap_or_default())?;
        if job.external.is_none() {
            job.command["long_side"] = json!(long_side);
        }
        if self.large.is_none() {
            self.large = Some(Arc::new(EngineClient::start_ahead(paths).ok()?));
        }
        let engine = self.large.clone()?;
        let (pool, idle) = (self.plugin_pool.clone(), self.plugin_idle.clone());
        let generation = self.generation.fetch_add(1, Ordering::Relaxed) + 1_000_000;
        Some(move || {
            if negs_app::platform::is_cloud_placeholder(&job.source) {
                return None;
            }
            let image = develop(&engine, (&pool, &idle), &mut job, generation, long_side).ok()?;
            let (w, h) = image.dimensions();
            if !job.key.is_empty()
                && !edited_store::thumbnails().contains(&job.key)
                && let Some(jpeg) = edited_store::jpeg(image.as_raw(), w, h, rules::EDITED_LONG_SIDE)
                && edited_store::thumbnails().save(&jpeg, &job.key, job.loose.as_deref()).is_ok()
                && let Some((bgra, w, h)) = edited_store::decode(&jpeg)
            {
                filed_from_host(job.item, job.key, bgra, w, h);
            }
            let mut bgra = image.into_raw();
            bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            make_thumb(bgra, w, h, false, display().1.as_deref())
        })
    }

    /// Loupe closed: its helper's memory goes.
    pub fn end_large(&mut self) {
        if let Some(helper) = self.large.take() {
            helper.stop();
        }
    }

    /// Stops the developing helpers and external plugin thumbnail pool (at quit).
    pub fn shutdown(&mut self) {
        for helper in self.helpers.drain(..) {
            helper.stop();
        }
        self.end_large();
        self.plugin_pool.stop_all();
    }
}

/// Idle reaper matching `ahead::IDLE` (20 s): shuts down warm external plugin
/// thumbnail workers after 20 seconds without any external thumbnail running.
const PLUGIN_IDLE: Duration = Duration::from_secs(20);

#[derive(Default)]
struct PluginIdle {
    active: AtomicUsize,
    reaper_running: std::sync::atomic::AtomicBool,
    deadline: Mutex<Option<std::time::Instant>>,
}

impl PluginIdle {
    fn begin(&self) {
        self.active.fetch_add(1, Ordering::SeqCst);
        *self.deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn end(self: &Arc<Self>, pool: &Arc<negs_app::plugin::PluginPool>) {
        if self.active.fetch_sub(1, Ordering::SeqCst) > 1 {
            return;
        }
        *self.deadline.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now() + PLUGIN_IDLE);
        if self.reaper_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let idle = self.clone();
        let pool = pool.clone();
        let _ = std::thread::Builder::new().name("negs-plugin-idle".into()).spawn(move || {
            loop {
                let wait = {
                    let deadline = *idle.deadline.lock().unwrap_or_else(|e| e.into_inner());
                    match deadline {
                        Some(at) if idle.active.load(Ordering::SeqCst) == 0 => {
                            let now = std::time::Instant::now();
                            if now >= at {
                                None
                            } else {
                                Some(at - now)
                            }
                        }
                        _ => {
                            idle.reaper_running.store(false, Ordering::SeqCst);
                            return;
                        }
                    }
                };
                match wait {
                    Some(dur) => std::thread::sleep(dur),
                    None => {
                        if idle.active.load(Ordering::SeqCst) == 0 {
                            let still_due = idle
                                .deadline
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .is_some_and(|at| std::time::Instant::now() >= at);
                            if still_due {
                                *idle.deadline.lock().unwrap_or_else(|e| e.into_inner()) = None;
                                pool.stop_all();
                                idle.reaper_running.store(false, Ordering::SeqCst);
                                return;
                            }
                        }
                    }
                }
            }
        });
    }
}

/// The developing request for `want`, made on the UI thread from its
/// sidecar as it is now.
struct DevelopJob {
    item: Item,
    key: String,
    loose: Option<String>,
    source: PathBuf,
    command: Value,
    /// A brightness match to solve first: the prep exposure above it.
    solve: Option<f64>,
    raw: bool,
    /// Turned and bordered as the edit view shows it.
    finish: negs_app::thumb_compose::Finish,
    /// Present when the photograph uses an external developer plugin.
    external: Option<(negs_app::plugin::ExternalJob, negs_app::crop::CropSettings)>,
}

fn develop_job(model: &Model, want: &Want, key: String) -> Option<DevelopJob> {
    let library = model.shelf.library.as_ref()?;
    let (stored, solved) = library.thumbnail_state(&want.item).unwrap_or_else(|| (library.unedited_state_of(&want.item.photo), false));
    let mut state = negs_app::model::library_map::from_library(&stored, false).ok()?;
    if state.undeveloped {
        return None;
    }
    let source = want.item.photo.clone();
    let finish = negs_app::thumb_compose::Finish::of(
        &state,
        model.engine_paths().map(|p| p.data.clone()),
        spektrafilm_io::film120::seed_from_path(&source),
    );
    if let state::Development::External(dev) = state.development() {
        let job = model.external_job(&source, dev).ok()?;
        return Some(DevelopJob {
            item: want.item.clone(),
            key,
            loose: want.loose.clone(),
            source,
            command: Value::Null,
            solve: None,
            raw: true,
            finish,
            external: Some((job, state.crop)),
        });
    }
    js::set(&mut state.params, "io.output_color_space", Value::String("sRGB".into()));
    // A scanner's Auto balance leaves nothing to solve.
    let rested = (!solved).then(|| negs_app::batch::rested(&state)).flatten();
    let solved = solved || rested.is_some();
    if let Some(rested) = rested {
        state = rested;
    }
    let solve = (state.brightness_match.is_some() && !solved).then(|| {
        let ev = state.brightness_match.as_ref().and_then(|m| m.ev).unwrap_or(0.0);
        js::number(state.value(state::PREP_EXPOSURE)) - ev
    });
    let mut command = json!({
        "command": "thumbnail", "input": source, "film": state.film, "paper": state.paper,
        "params": state.params, "long_side": rules::EDITED_LONG_SIDE, "reduced_decode": true,
    });
    state.add_retouching(&mut command);
    if state.crop.cropped() {
        let r = state.crop.rect;
        command["crop"] = json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height, "angle": state.crop.angle});
    }
    Some(DevelopJob { item: want.item.clone(), key, loose: want.loose.clone(), source: source.clone(), command, solve, raw: negs_app::model::is_raw(&source), finish, external: None })
}

fn run_develop(
    engine: Arc<EngineClient>,
    plugin_pool: Arc<negs_app::plugin::PluginPool>,
    plugin_idle: Arc<PluginIdle>,
    mut job: DevelopJob,
    generation: u64,
) {
    let store = edited_store::thumbnails();
    let key = job.key.clone();
    let item = job.item.clone();
    let (epoch, cm) = display();
    let finish = move |thumb: Option<Arc<Thumb>>, found: bool| deliver(Arrived::Developed { item, key, thumb, found, epoch });
    if store.contains(&job.key) {
        return finish(None, true);
    }
    if negs_app::platform::is_cloud_placeholder(&job.source) {
        return deliver(Arrived::CloudSkipped { path: job.source, key: job.key });
    }
    let developed = develop(&engine, (&plugin_pool, &plugin_idle), &mut job, generation, rules::EDITED_LONG_SIDE).and_then(|image| {
        let (w, h) = image.dimensions();
        let jpeg = edited_store::jpeg(image.as_raw(), w, h, rules::EDITED_LONG_SIDE).ok_or_else(|| anyhow::anyhow!("encode"))?;
        let _ = store.save(&jpeg, &job.key, job.loose.as_deref());
        let (bgra, w, h) = edited_store::decode(&jpeg).ok_or_else(|| anyhow::anyhow!("decode"))?;
        make_thumb(bgra, w, h, false, cm.as_deref()).ok_or_else(|| anyhow::anyhow!("empty"))
    });
    negs_app::trace::event("thumbnail_developed", || match &developed {
        Ok(t) => json!({"key": job.key, "width": t.width, "height": t.height}),
        Err(error) => json!({"key": job.key, "error": format!("{error:#}")}),
    });
    match developed {
        Ok(thumb) => finish(Some(thumb), false),
        Err(_) => finish(None, false),
    }
}

/// Develops `job`, solving its brightness match first if it needs one.
fn develop(
    engine: &EngineClient,
    (pool, idle): (&Arc<negs_app::plugin::PluginPool>, &Arc<PluginIdle>),
    job: &mut DevelopJob,
    generation: u64,
    long_side: u32,
) -> anyhow::Result<image::RgbaImage> {
    if let Some((plugin, crop)) = &job.external {
        idle.begin();
        let developed = plugin.thumbnail_with(pool, generation, long_side);
        idle.end(pool);
        let (rgba, w, h, wide) = developed?;
        return negs_app::thumb_compose::from_preview(&rgba, w, h, wide, crop, &job.finish, long_side).ok_or_else(|| anyhow::anyhow!("short buffer"));
    }
    job.command["source_generation"] = json!(generation);
    // Every request names it, the decode and the solve's too.
    let buffer = spektrafilm_io::frame_buffer::FrameBuffer::new(engine.directory(), &format!("thumbnail-{generation}.rgba"));
    job.command["preview_path"] = json!(buffer.path());
    let ask = |command: Value| -> anyhow::Result<Value> {
        let (tx, rx) = std::sync::mpsc::channel();
        let timeout = engine::timeout_for("thumbnail");
        engine.request(command, timeout, move |r| {
            let _ = tx.send(r.map(|(_, v)| v));
        });
        rx.recv()?
    };
    if let Some(offset) = job.solve {
        // As opening solves it: the decoded source, the camera's preview
        // (or the file) as the reference, then the exposure.
        let mut decode = job.command.clone();
        decode["decode_only"] = json!(true);
        let (decoded, preview) = std::thread::scope(|scope| {
            let preview = job.raw.then(|| scope.spawn(|| negs_app::brightness::read_camera_preview(&job.source)));
            let decoded = ask(decode);
            (decoded, preview.map(|t| t.join().unwrap_or_else(|_| Err(anyhow::anyhow!("The camera preview couldn’t be read.")))))
        });
        let decoded = decoded?;
        let size = (js::number(&decoded["source_width"]) as u32, js::number(&decoded["source_height"]) as u32);
        if let Ok(png) = negs_app::brightness::reference(&job.source, job.raw, preview, size) {
            let reference = engine.directory().join(format!("thumbnail-reference-{generation}.png"));
            std::fs::write(&reference, png)?;
            let mut place = job.command.clone();
            place["command"] = json!("place_exposure");
            place["reference_path"] = json!(reference);
            js::set(&mut place["params"], state::PREP_EXPOSURE, json!(0.0));
            let placed = ask(place);
            let _ = std::fs::remove_file(&reference);
            if let Some(ev) = placed.ok().and_then(|r| r["exposure_ev"].as_f64()).filter(|ev| ev.is_finite()) {
                let (low, high) = state::PREP_EXPOSURE_RANGE;
                js::set(&mut job.command["params"], state::PREP_EXPOSURE, json!((ev + offset).clamp(low, high)));
            }
        }
    }
    let result = ask(job.command.clone());
    let rgba = buffer.take();
    let result = result?;
    let (w, h) = (js::number(&result["width"]) as u32, js::number(&result["height"]) as u32);
    let image = image::RgbaImage::from_raw(w, h, rgba?).ok_or_else(|| anyhow::anyhow!("short buffer"))?;
    Ok(negs_app::thumb_compose::finish(image, &job.finish))
}

// MARK: Reading

fn start_readers() -> Arc<Queue> {
    let queue = Arc::new(Queue::default());
    for n in 0..rules::readers(machine::cores()) {
        let queue = queue.clone();
        let _ = std::thread::Builder::new().name(format!("negs-thumbs-{n}")).spawn(move || {
            negs_app::thumbnail::com_thread();
            loop {
                let job = {
                    let mut jobs = queue.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if !jobs.is_empty() {
                            break Ok(jobs.remove(0));
                        }
                        // One reader: the others stay free for what's asked.
                        // In Low Power Mode too: once a photograph, and
                        // scrolling reads the photographs themselves without.
                        if n == 0
                            && let Some(ahead) = queue.ahead.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
                        {
                            break Err(ahead);
                        }
                        jobs = queue.ready.wait(jobs).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let job = match job {
                    Ok(job) => job,
                    Err((path, file)) => {
                        if !negs_app::platform::is_cloud_placeholder(&file) {
                            edited_store::keep_preview(&file);
                            let (_, cm) = display();
                            let tiny = edited_store::preview(&file, rules::STAND_IN_LONG_SIDE);
                            if let Some((mut bgra, width, height)) = tiny {
                                manage(&mut bgra, cm.as_deref());
                                deliver(Arrived::StandIn { path, picture: StandIn { bgra, width, height } });
                            }
                        }
                        continue;
                    }
                };
                deliver(read_one(job));
            }
        });
    }
    queue
}

/// Decoding one takes up to 2 ms where `image` does it (Linux), and a hard
/// fling passes 600 photographs a second: up to three threads.
fn start_small_readers() -> Arc<SmallQueue> {
    let queue = Arc::new(SmallQueue::default());
    for _ in 0..(machine::cores() / 3).clamp(1, 3) {
        let jobs = queue.clone();
        let _ = std::thread::Builder::new().name("negs-smalls".into()).spawn(move || {
            negs_app::thumbnail::com_thread();
            loop {
                let (path, small) = {
                    let mut waiting = jobs.jobs.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        match waiting.pop_front() {
                            Some(job) => break job,
                            None => waiting = jobs.ready.wait(waiting).unwrap_or_else(|e| e.into_inner()),
                        }
                    }
                };
                let (epoch, cm) = display();
                let thumb = small.decode().and_then(|(bgra, w, h)| make_thumb(bgra, w, h, false, cm.as_deref()));
                deliver(Arrived::Small { path, thumb, epoch });
            }
        });
    }
    queue
}

fn read_one(job: Job) -> Arrived {
    let (epoch, cm) = display();
    let store = edited_store::thumbnails();
    if let Some(key) = &job.key {
        let stand_in = || job.loose.as_deref().and_then(|l| store.previous(l)).map(|k| (k, true));
        if let Some((found, stale)) = store.contains(key).then(|| (key.clone(), false)).or_else(stand_in) {
            if let Some((bgra, w, h)) = std::fs::read(store.path(&found)).ok().and_then(|f| edited_store::decode(&f)) {
                if !stale {
                    store.touch(&found);
                }
                if let Some(thumb) = make_thumb(bgra, w, h, stale, cm.as_deref()) {
                    let path = job.item.photo.clone();
                    return Arrived::Edited { item: job.item, key: key.clone(), thumb, read: Some((path, job.size)), epoch };
                }
            }
        }
    }
    let path = job.item.photo;
    if job.edited_only {
        return Arrived::Missed { path, size: job.size };
    }
    if negs_app::platform::is_cloud_placeholder(&job.file) {
        return Arrived::Embedded { path, size: job.size, thumb: None, epoch };
    }
    let thumb = edited_store::preview(&job.file, job.size.pixels()).and_then(|(bgra, w, h)| make_thumb(bgra, w, h, false, cm.as_deref()));
    Arrived::Embedded { path, size: job.size, thumb, epoch }
}

/// Zero-allocation iterator yielding indices in the exact order of
/// `rules::pump_order`: `on_screen` ascending, then (unless `low_power`)
/// remaining indices outward from `centre`, tie-breaking lower index first.
struct PumpCandidates {
    len: usize,
    on_screen: std::ops::Range<usize>,
    next_on_screen: usize,
    low_power: bool,
    centre: usize,
    dist: usize,
    max_dist: usize,
    right_next: bool,
}

impl PumpCandidates {
    fn new(len: usize, on_screen: std::ops::Range<usize>, open: Option<usize>, low_power: bool) -> Self {
        let start = on_screen.start.min(len);
        let end = on_screen.end.min(len).max(start);
        let open = open.filter(|&o| o < len);
        let on_screen_not_open = (end - start) - usize::from(open.is_some_and(|o| o >= start && o < end));
        let centre = if on_screen_not_open == 0 {
            open.unwrap_or(0)
        } else {
            let raw = start + on_screen_not_open / 2;
            if open.is_some_and(|o| o >= start && o <= raw) { raw + 1 } else { raw }
        };
        let max_dist = if len == 0 {
            0
        } else {
            centre.max((len - 1).saturating_sub(centre)).min(rules::DEVELOP_REACH)
        };
        Self {
            len,
            on_screen: start..end,
            next_on_screen: start,
            low_power,
            centre,
            dist: 0,
            max_dist,
            right_next: false,
        }
    }
}

impl Iterator for PumpCandidates {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.len == 0 {
            return None;
        }
        if self.next_on_screen < self.on_screen.end {
            let i = self.next_on_screen;
            self.next_on_screen += 1;
            return Some(i);
        }
        if self.low_power {
            return None;
        }
        while self.dist <= self.max_dist {
            if self.dist == 0 {
                self.dist = 1;
                self.right_next = false;
                if self.centre < self.len && !self.on_screen.contains(&self.centre) {
                    return Some(self.centre);
                }
                continue;
            }
            let d = self.dist;
            if !self.right_next {
                self.right_next = true;
                if let Some(left) = self.centre.checked_sub(d)
                    && left < self.len
                    && !self.on_screen.contains(&left)
                {
                    return Some(left);
                }
            } else {
                self.right_next = false;
                self.dist += 1;
                let right = self.centre + d;
                if right < self.len && !self.on_screen.contains(&right) {
                    return Some(right);
                }
            }
        }
        None
    }
}

// MARK: The machine

pub mod machine {
    use std::sync::OnceLock;

    pub fn cores() -> usize {
        static CORES: OnceLock<usize> = OnceLock::new();
        *CORES.get_or_init(|| std::thread::available_parallelism().map_or(4, |n| n.get()))
    }

    #[cfg(target_os = "macos")]
    pub fn memory() -> u64 {
        static MEMORY: OnceLock<u64> = OnceLock::new();
        *MEMORY.get_or_init(|| {
            use std::ffi::{c_char, c_int, c_void};
            unsafe extern "C" {
                fn sysctlbyname(name: *const c_char, oldp: *mut c_void, oldlenp: *mut usize, newp: *mut c_void, newlen: usize) -> c_int;
            }
            let mut bytes: u64 = 0;
            let mut len = std::mem::size_of::<u64>();
            let ok = unsafe { sysctlbyname(c"hw.memsize".as_ptr(), (&mut bytes as *mut u64).cast(), &mut len, std::ptr::null_mut(), 0) } == 0;
            if ok && bytes > 0 { bytes } else { 8 << 30 }
        })
    }

    #[cfg(windows)]
    #[allow(non_snake_case)]
    #[repr(C)]
    struct MemoryStatusEx {
        dwLength: u32,
        dwMemoryLoad: u32,
        ullTotalPhys: u64,
        ullAvailPhys: u64,
        ullTotalPageFile: u64,
        ullAvailPageFile: u64,
        ullTotalVirtual: u64,
        ullAvailVirtual: u64,
        ullAvailExtendedVirtual: u64,
    }

    #[cfg(windows)]
    #[allow(non_snake_case)]
    #[repr(C)]
    #[derive(Default)]
    struct SystemPowerStatus {
        ACLineStatus: u8,
        BatteryFlag: u8,
        BatteryLifePercent: u8,
        SystemStatusFlag: u8,
        BatteryLifeTime: u32,
        BatteryFullLifeTime: u32,
    }

    #[cfg(windows)]
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
        fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    }

    #[cfg(windows)]
    pub fn memory() -> u64 {
        static MEMORY: OnceLock<u64> = OnceLock::new();
        *MEMORY.get_or_init(|| {
            let mut status = MemoryStatusEx {
                dwLength: std::mem::size_of::<MemoryStatusEx>() as u32,
                dwMemoryLoad: 0,
                ullTotalPhys: 0,
                ullAvailPhys: 0,
                ullTotalPageFile: 0,
                ullAvailPageFile: 0,
                ullTotalVirtual: 0,
                ullAvailVirtual: 0,
                ullAvailExtendedVirtual: 0,
            };
            if unsafe { GlobalMemoryStatusEx(&mut status) } != 0 { status.ullTotalPhys } else { 8 << 30 }
        })
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn memory() -> u64 {
        static MEMORY: OnceLock<u64> = OnceLock::new();
        *MEMORY.get_or_init(|| {
            std::fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|s| s.lines().find(|l| l.starts_with("MemTotal:")).and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok()))
                .map_or(8 << 30, |kb| kb * 1024)
        })
    }

    /// Windows' energy saver (battery saver) is on: Low Power, as the Mac's.
    #[cfg(windows)]
    pub fn low_power() -> bool {
        let mut status = SystemPowerStatus::default();
        unsafe { GetSystemPowerStatus(&mut status) != 0 && status.SystemStatusFlag == 1 }
    }

    /// Low Power Mode is on.
    #[cfg(target_os = "macos")]
    pub fn low_power() -> bool {
        use objc::runtime::{BOOL, NO, Object};
        use objc::{class, msg_send, sel, sel_impl};
        unsafe {
            let info: *mut Object = msg_send![class!(NSProcessInfo), processInfo];
            let low: BOOL = msg_send![info, isLowPowerModeEnabled];
            low != NO
        }
    }

    /// Calls `changed`, on any thread, whenever Low Power Mode turns on or
    /// off. Without it, thumbnails left for later would wait for the next
    /// click after it's off (a Mac turns it off by itself once charged).
    /// Call it once.
    #[cfg(target_os = "macos")]
    pub fn on_low_power_change(changed: fn()) {
        use objc::declare::ClassDecl;
        use objc::runtime::{Object, Sel};
        use objc::{class, msg_send, sel, sel_impl};

        static CHANGED: OnceLock<fn()> = OnceLock::new();
        extern "C" fn power_state_changed(_: &Object, _: Sel, _notification: *mut Object) {
            if let Some(changed) = CHANGED.get() {
                changed();
            }
        }
        if CHANGED.set(changed).is_err() {
            return;
        }
        let Some(mut decl) = ClassDecl::new("NegsPowerObserver", class!(NSObject)) else { return };
        unsafe {
            decl.add_method(sel!(powerStateChanged:), power_state_changed as extern "C" fn(&Object, Sel, *mut Object));
            // The centre doesn't keep its observers: this one is never released.
            let observer: *mut Object = msg_send![decl.register(), new];
            let name: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c"NSProcessInfoPowerStateDidChangeNotification".as_ptr()];
            let centre: *mut Object = msg_send![class!(NSNotificationCenter), defaultCenter];
            let nil: *mut Object = std::ptr::null_mut();
            let _: () = msg_send![centre, addObserver: observer selector: sel!(powerStateChanged:) name: name object: nil];
        }
    }

    /// The power saver profile (`powerprofilesctl`, a laptop's Fn key): the
    /// kernel's ACPI platform profile reads `low-power`.
    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn low_power() -> bool {
        std::fs::read("/sys/firmware/acpi/platform_profile").is_ok_and(|p| p.trim_ascii() == b"low-power")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Tests that read or bump the global display epoch run one at a time.
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn display_p3_transform() -> icc::Transform {
        let srgb_curve = icc::Curve::Parametric(3, vec![2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]);
        let profile = icc::MatrixProfile {
            colorants: [[0.5151, 0.2920, 0.1571], [0.2412, 0.6922, 0.0666], [-0.0011, 0.0419, 0.7841]],
            curves: [srgb_curve.clone(), srgb_curve.clone(), srgb_curve],
        };
        profile.transform(Path::new("Display P3")).expect("Display P3 transform")
    }

    /// A folder of `count` small files that list as photographs.
    struct Folder(PathBuf);

    impl Folder {
        fn new(tag: &str, count: usize) -> Folder {
            let dir = std::env::temp_dir().join(format!("negs-gpui-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("photos")).unwrap();
            for i in 0..count {
                std::fs::write(dir.join("photos").join(format!("DSC{i:05}.jpg")), b"jpg").unwrap();
            }
            Folder(dir)
        }

        fn model(&self) -> Model {
            let config = negs_library::Config {
                data: Path::new(env!("CARGO_MANIFEST_DIR")).join("../data"),
                app: "test".into(),
                bin: Box::new(negs_library::FolderBin::new(self.0.join("bin"))),
                pairing: true,
                jpeg_until_edited: true,
                sidecars: true,
                id_seed: Some(7),
            };
            let mut model = Model::new(negs_app::session::Preferences::default());
            model.shelf.library = Some(negs_library::Library::new(self.0.join("photos"), config).unwrap());
            model
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A RAW beside a JPEG of another shape, so it shows which was read.
    #[test]
    fn a_pair_shows_its_jpeg_and_develops_as_large_as_loupe() {
        let _serial = serial();
        negs_app::host::register(Arc::new(FilingTestHost));
        let folder = Folder::new("pair", 0);
        let photos = folder.0.join("photos");
        let raw = photos.join("DSC_2498.dng");
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/sample/DSC_2498.dng"), &raw).unwrap();
        image::RgbImage::from_pixel(1200, 400, image::Rgb([200, 40, 40])).save(photos.join("DSC_2498.JPG")).unwrap();
        let mut model = folder.model();
        let want = Want { item: Item::photo(&raw), key: None, loose: None };
        let mut thumbs = Thumbs::default();
        thumbs.follow_jpegs(&model, std::iter::once(&raw));
        thumbs.read(&[&want], ThumbSize::Medium);
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while thumbs.outstanding() > 0 && std::time::Instant::now() < deadline {
            thumbs.drain();
            std::thread::sleep(Duration::from_millis(5));
        }
        let shown = thumbs.shown(&want, ThumbSize::Medium).expect("read");
        assert!(shown.width > 2 * shown.height, "{} × {}", shown.width, shown.height);

        // Larger than any thumbnail of the grid's.
        model.shelf.enabled = true;
        model.launch();
        if model.engine_paths().is_none() {
            return;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !model.has_catalog() && std::time::Instant::now() < deadline {
            if !negs_app::host::testing::run_posted(&mut model) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        // Reading the engine's own stamp would turn the store of renders on
        // for the tests after this one.
        let store = edited_store::thumbnails();
        let old_engine = store.engine();
        store.set_engine(Some(format!("pair-test-{}", std::process::id())));
        let key = developed_want(&model, &want.item, unedited_look(&model, &raw)).key.expect("a key");
        let develop = thumbs.develop_large(&model, &want.item, 1600).expect("a film");
        let large = develop().expect("developed");
        // Its thumbnail was filed too: taken here, not by the next test.
        thumbs.drain();
        assert_eq!(thumbs.stats.filed, 1);
        let _ = std::fs::remove_file(store.path(&key));
        store.set_engine(old_engine);
        assert_eq!(large.width.max(large.height), 1600);
        thumbs.shutdown();
        model.shutdown();
        while negs_app::host::testing::run_posted(&mut model) {}
    }

    /// Issue #24: every strip and grid sync asks every cell's keys. A large
    /// folder's are hashed once, and again only when what they're made of
    /// changes (here the engine), not once per sync.
    #[test]
    fn a_picture_turns_as_its_edits_do() {
        // One value a pixel: 0 1 2 / 3 4 5.
        let picture: Vec<u8> = (0..6).flat_map(|v| [v; 4]).collect();
        let turned = |flip, turns| {
            let (out, w, h) = turn(&picture, 3, 2, flip, turns);
            (out.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), w, h)
        };
        assert_eq!(turned(false, 0), (vec![0, 1, 2, 3, 4, 5], 3, 2));
        assert_eq!(turned(false, 1), (vec![3, 0, 4, 1, 5, 2], 2, 3), "the left edge goes on top");
        assert_eq!(turned(false, 2), (vec![5, 4, 3, 2, 1, 0], 3, 2));
        assert_eq!(turned(false, 3), (vec![2, 5, 1, 4, 0, 3], 2, 3));
        assert_eq!(turned(true, 0), (vec![2, 1, 0, 5, 4, 3], 3, 2));
        // As the editor turns a point.
        for (flip, turns) in [(false, 1), (true, 1), (true, 2), (true, 3)] {
            let o = negs_app::crop::Orientation::new(turns, flip);
            let (out, w, h) = turned(flip, turns as u8);
            let p = o.shown(negs_app::crop::Point { x: 0.5 / 3., y: 0.25 });
            assert_eq!(out[(p.y * h as f64) as usize * w as usize + (p.x * w as f64) as usize], 0, "{flip} {turns}");
        }
    }

    /// Scrolls a Library of `count` slowly, with nothing developed: whatever
    /// arrives, a photograph on screen that was shown stays shown.
    fn scroll_slowly(count: usize, visible: usize, developed: bool) {
        let wants: Vec<Want> = (0..count)
            .map(|i| Want { item: Item::photo(format!("/roll/{i}.dng")), key: developed.then(|| format!("key {i}")), loose: None })
            .collect();
        // No readers: the test takes the jobs.
        let queue = Arc::new(Queue::default());
        let mut thumbs = Thumbs { queue: Some(queue.clone()), ..Thumbs::default() };
        let mut seen = HashSet::new();
        for first in (0..count - visible).chain((0..count - visible).rev()) {
            let shown: Vec<usize> = (first..first + visible).collect();
            let ahead = rules::prefetch_order(count, &shown, None);
            let asked: Vec<&Want> = shown.iter().chain(&ahead).map(|&i| &wants[i]).collect();
            thumbs.read(&asked, ThumbSize::Large);
            let jobs = std::mem::take(&mut *queue.jobs.lock().unwrap());
            for job in jobs {
                let epoch = display_epoch();
                thumbs.arrived(match job.key {
                    Some(key) => {
                        let thumb = Arc::new(Thumb::blank_for_tests(512, 512));
                        Arrived::Edited { read: Some((job.item.photo.clone(), job.size)), item: job.item, key, thumb, epoch }
                    }
                    None => Arrived::Embedded { path: job.item.photo, size: job.size, thumb: Some(Arc::new(Thumb::blank_for_tests(768, 512))), epoch },
                });
                for &i in &shown {
                    if thumbs.shown(&wants[i], ThumbSize::Large).is_some() {
                        seen.insert(i);
                    } else {
                        assert!(!seen.contains(&i), "{i} went grey while on screen from {first}");
                    }
                }
            }
            seen = shown.iter().copied().filter(|&i| thumbs.shown(&wants[i], ThumbSize::Large).is_some()).collect();
            assert_eq!(seen.len(), visible, "all read, from {first}");
            // Settled: asking again reads nothing, or it would never stop.
            thumbs.read(&asked, ThumbSize::Large);
            assert!(queue.jobs.lock().unwrap().is_empty(), "read again, from {first}");
        }
    }

    #[test]
    fn photographs_on_screen_never_go_grey_while_scrolling() {
        let _serial = serial();
        scroll_slowly(150, 24, false);
        // A large window of small pictures: more than the cache's usual share.
        scroll_slowly(150, 110, false);
        scroll_slowly(300, 200, true);
    }

    #[test]
    fn a_library_has_a_stand_in_for_each_photograph() {
        let _serial = serial();
        let dir = std::env::temp_dir().join(format!("negs-gpui-stand-ins-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let photos: Vec<PathBuf> = (0..3).map(|i| dir.join(format!("{i}.jpg"))).collect();
        for photo in &photos {
            image::RgbImage::from_pixel(900, 600, image::Rgb([90, 120, 60])).save(photo).unwrap();
        }
        let mut thumbs = Thumbs::default();
        thumbs.keep_previews(photos.iter());
        let wants: Vec<Want> = photos.iter().map(|p| Want { item: Item::photo(p), key: None, loose: None }).collect();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while wants.iter().any(|w| thumbs.shown(w, ThumbSize::Large).is_none()) && std::time::Instant::now() < deadline {
            thumbs.drain();
            std::thread::sleep(Duration::from_millis(5));
        }
        for want in &wants {
            assert_eq!(thumbs.shown(want, ThumbSize::Large).expect("a stand-in").width, rules::STAND_IN_LONG_SIDE);
        }
        // The picture itself takes its place.
        let thumb = Some(Arc::new(Thumb::blank_for_tests(768, 512)));
        thumbs.arrived(Arrived::Embedded { path: photos[0].clone(), size: ThumbSize::Large, thumb, epoch: display_epoch() });
        assert_eq!(thumbs.shown(&wants[0], ThumbSize::Large).unwrap().width, 768);
        // Another folder: none of them stays.
        thumbs.set_folder(Some(dir.join("other")));
        assert!(thumbs.shown(&wants[1], ThumbSize::Large).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_turned_photograph_shows_turned_until_developed() {
        let item = Item::photo("/roll/a.dng");
        let want = |key: &str| Want { item: item.clone(), key: Some(key.into()), loose: None };
        let mut thumbs = Thumbs::default();
        thumbs.insert_edited(item.clone(), "old".into(), Arc::new(Thumb::blank_for_tests(30, 20)));
        let was = thumbs.shown(&want("old"), ThumbSize::Medium).unwrap();
        thumbs.rotated(&want("new"), &was, true);
        assert_eq!(thumbs.shown(&want("new"), ThumbSize::Medium).unwrap().width, 20);
        assert!(thumbs.ratio(&want("new")).unwrap() < 1.);
        assert_eq!(thumbs.shown(&want("old"), ThumbSize::Medium).unwrap().width, 30, "undone");
        thumbs.insert_edited(item.clone(), "new".into(), Arc::new(Thumb::blank_for_tests(40, 60)));
        assert_eq!(thumbs.shown(&want("new"), ThumbSize::Medium).unwrap().width, 40);
        assert!(thumbs.turned.is_empty());
    }

    #[test]
    fn a_large_folders_keys_are_made_once_not_per_sync() {
        let _serial = serial();
        let folder = Folder::new("keys", 3000);
        let model = folder.model();
        let items = model.shown_items();
        assert_eq!(items.len(), 3000);
        let engine = edited_store::thumbnails().engine();
        edited_store::thumbnails().set_engine(Some("engine-a".into()));
        let made = || KEYS_MADE.with(|m| m.get());
        // What a sync asks: the strip's cells (the grid shows the same).
        let sync = || -> Vec<Want> { crate::strip::cells(&model, &[]).into_iter().map(|c| c.want).collect() };
        let before = made();
        let first = sync();
        assert!(first.iter().all(|w| w.key.is_some() && w.loose.is_some()));
        for _ in 0..10 {
            assert_eq!(sync(), first, "remembered keys are the keys");
        }
        assert_eq!(made() - before, 3000, "made once for 11 syncs");
        edited_store::thumbnails().set_engine(Some("engine-b".into()));
        let changed = sync();
        assert_eq!(made() - before, 6000, "made again under a new engine");
        assert_ne!(changed[0].key, first[0].key);
        assert_eq!(changed[0].loose, first[0].loose, "the loose key ignores the engine");
        edited_store::thumbnails().set_engine(engine);
    }

    /// Issue #24: thumbnails arriving together wake the UI thread once, not
    /// once each (every wake syncs the strip and grid).
    #[test]
    fn results_arriving_together_wake_the_ui_once() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        thumbs.drain();
        let wakes = WAKES.load(Ordering::Relaxed);
        let workers: Vec<_> = (0..4)
            .map(|_| std::thread::spawn(|| (0..50).for_each(|_| deliver(Arrived::Headers { ratios: vec![], edited_ratios: vec![], cloud_placeholders: vec![], smalls: vec![] }))))
            .collect();
        workers.into_iter().for_each(|w| w.join().unwrap());
        std::thread::sleep(DELIVERY_WAIT * 4);
        // One, or a few on a busy machine; not one per result.
        let woken = WAKES.load(Ordering::Relaxed) - wakes;
        assert!((1..=3).contains(&woken), "200 results, {woken} wakes");
        assert!(thumbs.drain().any, "all waiting");
        assert!(!thumbs.drain().any);
        // Taken in early (another update drained them): the next result
        // wakes the UI thread again.
        deliver(Arrived::Headers { ratios: vec![], edited_ratios: vec![], cloud_placeholders: vec![], smalls: vec![] });
        // The wake thread can be starved on a loaded CI runner: wait for it
        // (up to 5 s) rather than a fixed few delivery waits.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while WAKES.load(Ordering::Relaxed) - wakes < woken + 1 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(DELIVERY_WAIT * 2);
        assert_eq!(WAKES.load(Ordering::Relaxed) - wakes, woken + 1);
        thumbs.drain();
    }

    #[test]
    fn manage_matches_canvas_colour_path_within_a_code_value() {
        let cm = display_p3_transform();
        let mut worst = 0i32;
        let mut seed = 0x2545_f491_u32;
        for _ in 0..4000 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let rgb = [(seed & 255) as u8, ((seed >> 8) & 255) as u8, ((seed >> 16) & 255) as u8];
            let mut px = vec![rgb[2], rgb[1], rgb[0], 255];
            manage(&mut px, Some(&cm));
            let want = crate::color_display::color_manage_srgb_to_bgra(rgb, Some(&cm));
            for c in 0..4 {
                worst = worst.max((px[c] as i32 - want[c] as i32).abs());
            }
        }
        assert!(worst <= 1, "fast thumbnail path differs from the canvas path by {worst}");
    }

    #[test]
    fn manage_without_profile_leaves_srgb_untouched_and_p3_desaturates_red() {
        let mut px = vec![0, 0, 255, 255, 10, 200, 30, 255];
        let before = px.clone();
        manage(&mut px, None);
        assert_eq!(px, before);
        manage(&mut px, Some(&display_p3_transform()));
        assert!(px[2] < 255 && px[1] > 0, "sRGB red sits inside P3: R drops, G rises ({:?})", &px[..4]);
    }

    #[test]
    fn dropping_the_last_thumb_queues_its_image_for_the_atlas() {
        let _serial = serial();
        let before = pending_drops();
        let thumb = make_thumb(vec![128; 4 * 4 * 4], 4, 4, false, None).expect("thumb");
        let held = thumb.clone();
        drop(thumb);
        assert_eq!(pending_drops(), before, "a clone still holds it");
        drop(held);
        assert!(pending_drops() > before, "the image waits for window.drop_image");
        assert!(make_thumb(vec![0; 7], 4, 4, false, None).is_none(), "a short buffer makes nothing");
    }

    #[test]
    fn cache_eviction_and_clear_release_images() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        // Strip cache: 120 entries. Insert 130 tiny thumbs; 10 must be dropped.
        let before = pending_drops();
        for i in 0..130 {
            let path = PathBuf::from(format!("/scratch/{i}.jpg"));
            thumbs.arrived(Arrived::Embedded {
                path,
                size: ThumbSize::Strip,
                thumb: make_thumb(vec![9; 16], 2, 2, false, None),
                epoch: display_epoch(),
            });
        }
        assert!(pending_drops() >= before + 10, "LRU eviction releases images");
        let want = |i: usize| Want { item: Item::photo(Path::new(&format!("/scratch/{i}.jpg"))), key: None, loose: None };
        assert!(thumbs.shown(&want(129), ThumbSize::Strip).is_some());
        assert!(thumbs.shown(&want(0), ThumbSize::Strip).is_none(), "the oldest went");
        // A thumbnail for the strip also serves the grid's medium size.
        assert!(thumbs.shown(&want(129), ThumbSize::Medium).is_some());
        let mid = pending_drops();
        thumbs.set_folder(Some(PathBuf::from("/elsewhere")));
        assert!(pending_drops() >= mid + 120, "closing the folder releases the rest");
        assert!(thumbs.shown(&want(129), ThumbSize::Strip).is_none());
    }

    #[test]
    fn an_emptied_cache_keeps_showing_its_thumbnails_until_each_is_developed_again() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        let path = PathBuf::from("/nonexistent/negs-test/DSC_0002.NEF");
        let item = Item::photo(&path);
        thumbs.arrived(Arrived::Edited { item: item.clone(), key: "k2".into(), thumb: make_thumb(vec![5; 16], 2, 2, false, None).unwrap(), read: None, epoch: display_epoch() });
        assert!(thumbs.on_disk.contains("k2"));
        thumbs.emptied();
        let want = Want { item: item.clone(), key: Some("k2".into()), loose: None };
        assert!(thumbs.shown(&want, ThumbSize::Strip).is_some(), "still shown");
        assert!(!thumbs.on_disk.contains("k2") && thumbs.redo.contains("k2"), "and due again");
        thumbs.busy = 1;
        thumbs.arrived(Arrived::Developed { item, key: "k2".into(), thumb: make_thumb(vec![6; 16], 2, 2, false, None), found: false, epoch: display_epoch() });
        assert!(!thumbs.redo.contains("k2") && thumbs.on_disk.contains("k2"), "developed again");
    }

    #[test]
    fn a_small_thumbnail_stands_in_until_the_preview_is_read_and_after_it_goes() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        let path = PathBuf::from("/nonexistent/negs-test/DSC_0003.NEF");
        let want = Want { item: Item::photo(&path), key: None, loose: None };
        let small = |epoch| Arrived::Small { path: path.clone(), thumb: make_thumb(vec![1; 6 * 4 * 4], 6, 4, false, None), epoch };
        let ratio_revision = thumbs.ratio_revision;
        thumbs.arrived(small(display_epoch()));
        assert_eq!(thumbs.shown(&want, ThumbSize::Medium).map(|t| t.width), Some(6));
        assert_eq!(thumbs.ratio_revision, ratio_revision, "it says nothing of the photograph's shape");
        thumbs.read(&[&want], ThumbSize::Medium);
        assert_eq!(thumbs.outstanding(), 1, "the preview is still read");
        let preview = make_thumb(vec![2; 12 * 8 * 4], 12, 8, false, None);
        thumbs.arrived(Arrived::Embedded { path: path.clone(), size: ThumbSize::Medium, thumb: preview, epoch: display_epoch() });
        assert_eq!(thumbs.shown(&want, ThumbSize::Medium).map(|t| t.width), Some(12), "and shown instead");
        thumbs.embedded[slot(ThumbSize::Medium)].clear();
        assert_eq!(thumbs.shown(&want, ThumbSize::Medium).map(|t| t.width), Some(6), "the small one again, not a blank");
        // Another display: it goes, and one converted for the old one is dropped.
        let old = display_epoch();
        thumbs.set_display(None);
        assert!(thumbs.shown(&want, ThumbSize::Medium).is_none());
        thumbs.arrived(small(old));
        assert!(thumbs.shown(&want, ThumbSize::Medium).is_none());
        thumbs.shutdown();
    }

    #[test]
    fn the_header_pass_follows_the_view() {
        let task = |i: usize| (i, HeaderTask { path: PathBuf::from(format!("{i}")), read_source: true, edited: None });
        let pass = HeaderPass { tasks: Mutex::new((0..1000).map(task).collect()), centre: AtomicUsize::new(900), left: AtomicUsize::new(1000) };
        let names = |batch: Vec<HeaderTask>| batch.iter().map(|t| t.path.to_string_lossy().parse::<usize>().unwrap()).collect::<Vec<_>>();
        let first = names(pass.next());
        assert_eq!((first[..3].to_vec(), first.len()), (vec![900, 899, 901], rules::HEADER_BATCH));
        // Flung to the top: what's there comes next, not what's around 900.
        pass.centre.store(0, Ordering::Relaxed);
        assert_eq!(names(pass.next()), (0..rules::HEADER_BATCH).collect::<Vec<_>>());
        let mut read = first.len() + rules::HEADER_BATCH;
        loop {
            let batch = pass.next();
            if batch.is_empty() {
                break;
            }
            read += batch.len();
        }
        assert_eq!(read, 1000, "each once");
    }

    #[test]
    fn photographs_asked_for_again_outlast_those_that_arrive() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        thumbs.embedded[slot(ThumbSize::Medium)].set_limits(usize::MAX, 3);
        let want = |n: usize| Want { item: Item::photo(PathBuf::from(format!("/nonexistent/negs-test/{n}.NEF"))), key: None, loose: None };
        let arrive = |thumbs: &mut Thumbs, n: usize| {
            let thumb = make_thumb(vec![1; 16], 2, 2, false, None);
            thumbs.arrived(Arrived::Embedded { path: want(n).item.photo.clone(), size: ThumbSize::Medium, thumb, epoch: display_epoch() });
        };
        (0..3).for_each(|n| arrive(&mut thumbs, n));
        // The oldest is on screen; what arrives for further on takes another's place.
        thumbs.read(&[&want(0)], ThumbSize::Medium);
        (3..5).for_each(|n| arrive(&mut thumbs, n));
        assert!(thumbs.shown(&want(0), ThumbSize::Medium).is_some());
        assert!(thumbs.shown(&want(1), ThumbSize::Medium).is_none());
        thumbs.shutdown();
    }

    #[test]
    fn results_for_an_old_display_are_dropped() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        let old = display_epoch();
        thumbs.set_display(None);
        let path = PathBuf::from("/scratch/old-display.jpg");
        thumbs.reading.insert((path.clone(), ThumbSize::Strip));
        thumbs.arrived(Arrived::Embedded { path: path.clone(), size: ThumbSize::Strip, thumb: make_thumb(vec![1; 16], 2, 2, false, None), epoch: old });
        let want = Want { item: Item::photo(&path), key: None, loose: None };
        assert!(thumbs.shown(&want, ThumbSize::Strip).is_none(), "converted for the old display");
        assert!(!thumbs.reading.contains(&(path, ThumbSize::Strip)), "and no longer being read");
        assert_eq!(thumbs.stats.dropped_stale, 1);
    }

    #[test]
    fn a_key_learnt_after_the_embedded_preview_still_finds_the_developed_one() {
        let _guard = serial();
        let mut thumbs = Thumbs::default();
        let path = PathBuf::from("/nonexistent/negs-test/DSC_0001.NEF");
        thumbs.arrived(Arrived::Embedded { path: path.clone(), size: ThumbSize::Strip, thumb: make_thumb(vec![9; 16], 2, 2, false, None), epoch: display_epoch() });
        let unkeyed = Want { item: Item::photo(&path), key: None, loose: None };
        thumbs.read(&[&unkeyed], ThumbSize::Strip);
        assert_eq!(thumbs.outstanding(), 0, "covered, nothing more to read");
        // The store learnt the engine: the photograph has a key now.
        let keyed = Want { item: Item::photo(&path), key: Some("k1".into()), loose: None };
        thumbs.read(&[&keyed], ThumbSize::Strip);
        assert_eq!(thumbs.outstanding(), 1, "its developed thumbnail is looked for");
        thumbs.read(&[&keyed], ThumbSize::Strip);
        assert_eq!(thumbs.outstanding(), 1, "once");
        // The reader finds nothing on disk and says so.
        let started = std::time::Instant::now();
        while thumbs.outstanding() > 0 && started.elapsed() < std::time::Duration::from_secs(5) {
            thumbs.drain();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(thumbs.outstanding(), 0);
        thumbs.read(&[&keyed], ThumbSize::Strip);
        assert_eq!(thumbs.outstanding(), 0, "not on disk: left to the pump, not asked again");
        thumbs.shutdown();
    }

    #[test]
    fn developed_thumbnail_wins_and_keeps_the_known_shape() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        let path = PathBuf::from("/scratch/dev.jpg");
        let epoch = display_epoch();
        thumbs.arrived(Arrived::Embedded { path: path.clone(), size: ThumbSize::Strip, thumb: make_thumb(vec![1; 300 * 200 * 4], 300, 200, false, None), epoch });
        let want = Want { item: Item::photo(&path), key: Some("k".into()), loose: None };
        assert!((thumbs.ratio(&want).unwrap() - 1.5).abs() < 1e-9);
        // 512×341 rounds to 1.501…: the strip keeps 1.5, frames don't move.
        thumbs.arrived(Arrived::Developed { item: Item::photo(&path), key: "k".into(), thumb: make_thumb(vec![2; 512 * 341 * 4], 512, 341, false, None), found: false, epoch });
        assert_eq!(thumbs.shown(&want, ThumbSize::Strip).unwrap().width, 512);
        assert!((thumbs.ratio(&want).unwrap() - 1.5).abs() < 1e-9);
        assert_eq!(thumbs.busy, 0);
    }

    #[test]
    fn machine_reports_something_sane() {
        assert!(machine::cores() >= 1);
        assert!(machine::memory() >= 1 << 30);
    }

    /// Stands in for the system's notification, which only the setting posts.
    #[cfg(target_os = "macos")]
    #[test]
    fn low_power_changes_are_heard() {
        use objc::runtime::Object;
        use objc::{class, msg_send, sel, sel_impl};
        use std::sync::atomic::{AtomicUsize, Ordering};
        static HEARD: AtomicUsize = AtomicUsize::new(0);
        machine::on_low_power_change(|| {
            HEARD.fetch_add(1, Ordering::SeqCst);
        });
        unsafe {
            let name: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c"NSProcessInfoPowerStateDidChangeNotification".as_ptr()];
            let centre: *mut Object = msg_send![class!(NSNotificationCenter), defaultCenter];
            let nil: *mut Object = std::ptr::null_mut();
            let _: () = msg_send![centre, postNotificationName: name object: nil];
        }
        assert_eq!(HEARD.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn pump_candidates_matches_pump_order_exhaustively() {
        for len in 0..=8 {
            for start in 0..=len {
                for end in start..=len {
                    let opens: Vec<Option<usize>> = std::iter::once(None).chain((0..len).map(Some)).collect();
                    for open in opens {
                        for low_power in [false, true] {
                            let items: Vec<rules::PumpItem> = (0..len)
                                .map(|i| rules::PumpItem {
                                    look: i % 5 != 4,
                                    on_screen: (start..end).contains(&i),
                                    open: open == Some(i),
                                    done: i % 3 == 1,
                                })
                                .collect();
                            let expected = rules::pump_order(&items, low_power);
                            let actual: Vec<usize> = PumpCandidates::new(len, start..end, open, low_power)
                                .filter(|&i| items[i].look && !items[i].open && !items[i].done)
                                .collect();
                            assert_eq!(actual, expected, "len={len} on_screen={start}..{end} open={open:?} low_power={low_power}");
                        }
                    }
                }
            }
        }
        // Also verify bounded reach on a large folder (beyond DEVELOP_REACH).
        let len = 200;
        let items: Vec<rules::PumpItem> = (0..len)
            .map(|i| rules::PumpItem { look: true, on_screen: (100..104).contains(&i), open: i == 101, done: false })
            .collect();
        let expected = rules::pump_order(&items, false);
        let actual: Vec<usize> = PumpCandidates::new(len, 100..104, Some(101), false)
            .filter(|&i| items[i].look && !items[i].open && !items[i].done)
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(*actual.iter().min().unwrap(), 102 - rules::DEVELOP_REACH);
        assert_eq!(*actual.iter().max().unwrap(), 102 + rules::DEVELOP_REACH);
    }

    #[test]
    fn arrivals_only_bump_ratio_revision_when_effective_ratio_changes() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        let path = PathBuf::from("/scratch/ratio.jpg");
        let epoch = display_epoch();
        let rev0 = thumbs.ratio_revision;

        // Header introduces initial ratio: bumps ratio_revision.
        let (changed, freed) = thumbs.arrived(Arrived::Headers { ratios: vec![(path.clone(), 1.5)], edited_ratios: vec![], cloud_placeholders: vec![], smalls: vec![] });
        assert!(changed && !freed);
        assert_eq!(thumbs.ratio_revision, rev0 + 1);

        // Embedded preview matching header ratio: does NOT bump ratio_revision.
        let (changed, freed) = thumbs.arrived(Arrived::Embedded {
            path: path.clone(),
            size: ThumbSize::Strip,
            thumb: make_thumb(vec![1; 300 * 200 * 4], 300, 200, false, None),
            epoch,
        });
        assert!(!changed && !freed);
        assert_eq!(thumbs.ratio_revision, rev0 + 1);

        // Developed thumbnail within rounding of 1.5 (512×341): does NOT bump ratio_revision, DOES free pump.
        thumbs.busy = 1;
        thumbs.developing.insert("k1".into());
        let (changed, freed) = thumbs.arrived(Arrived::Developed {
            item: Item::photo(&path),
            key: "k1".into(),
            thumb: make_thumb(vec![2; 512 * 341 * 4], 512, 341, false, None),
            found: false,
            epoch,
        });
        assert!(!changed && freed);
        assert_eq!(thumbs.ratio_revision, rev0 + 1);
        assert_eq!(thumbs.busy, 0);

        // Cropped developed thumbnail (512×512 square): DOES bump ratio_revision AND frees pump.
        thumbs.busy = 1;
        thumbs.developing.insert("k2".into());
        let (changed, freed) = thumbs.arrived(Arrived::Developed {
            item: Item::photo(&path),
            key: "k2".into(),
            thumb: make_thumb(vec![3; 512 * 512 * 4], 512, 512, false, None),
            found: false,
            epoch,
        });
        assert!(changed && freed);
        assert_eq!(thumbs.ratio_revision, rev0 + 2);
        assert_eq!(thumbs.edited_ratios.get("k2").copied(), Some(1.0));

        // Evicting a cropped thumbnail's bitmap from `edited`/`last_edited` preserves its
        // remembered edited ratio and MUST NOT bump ratio_revision (no mid-scroll relayout).
        thumbs.edited = Lru::new(160 << 20, 2);
        thumbs.last_edited = Lru::new(160 << 20, 2);
        let rev_before_evict = thumbs.ratio_revision;
        let cropped_path = PathBuf::from("/scratch/cropped.jpg");
        let cropped_want = Want { item: Item::photo(&cropped_path), key: Some("crop".into()), loose: None };
        thumbs.header_ratios.insert(cropped_path.clone(), 1.5);
        thumbs.arrived(Arrived::Edited {
            item: Item::photo(&cropped_path),
            key: "crop".into(),
            thumb: make_thumb(vec![1; 4 * 4 * 4], 4, 4, false, None).unwrap(),
            read: Some((cropped_path, ThumbSize::Strip)),
            epoch,
        });
        assert_eq!(thumbs.ratio_revision, rev_before_evict + 1);
        assert_eq!(thumbs.ratio(&cropped_want), Some(1.0));
        let plain_a = PathBuf::from("/scratch/plain-a.jpg");
        let plain_b = PathBuf::from("/scratch/plain-b.jpg");
        let plain_c = PathBuf::from("/scratch/plain-c.jpg");
        for p in [&plain_a, &plain_b, &plain_c] {
            thumbs.header_ratios.insert(p.clone(), 1.5);
        }
        thumbs.arrived(Arrived::Edited {
            item: Item::photo(&plain_a),
            key: "pa".into(),
            thumb: make_thumb(vec![1; 6 * 4 * 4], 6, 4, false, None).unwrap(),
            read: Some((plain_a, ThumbSize::Strip)),
            epoch,
        });
        assert_eq!(thumbs.ratio_revision, rev_before_evict + 1, "uncropped insert does not change ratio");
        // Inserting `pb` evicts `crop`'s bitmap, but its ratio stays 1.0 without bumping ratio_revision.
        thumbs.arrived(Arrived::Edited {
            item: Item::photo(&plain_b),
            key: "pb".into(),
            thumb: make_thumb(vec![1; 6 * 4 * 4], 6, 4, false, None).unwrap(),
            read: Some((plain_b, ThumbSize::Strip)),
            epoch,
        });
        assert!(!thumbs.edited.contains(&"crop".to_string()), "cropped bitmap was evicted from LRU");
        assert_eq!(thumbs.ratio(&cropped_want), Some(1.0), "cropped ratio remembered across bitmap eviction");
        assert_eq!(thumbs.ratio_revision, rev_before_evict + 1, "evicting cropped bitmap does not trigger relayout");
        // Inserting `pc` evicts `pa` (uncropped) -> also does not bump ratio_revision.
        thumbs.arrived(Arrived::Edited {
            item: Item::photo(&plain_c),
            key: "pc".into(),
            thumb: make_thumb(vec![1; 6 * 4 * 4], 6, 4, false, None).unwrap(),
            read: Some((plain_c, ThumbSize::Strip)),
            epoch,
        });
        assert_eq!(thumbs.ratio_revision, rev_before_evict + 1, "evicting uncropped thumb does not bump ratio_revision");

        // CloudSkipped frees pump, clears developing, records cloud_skipped, does NOT bump ratio_revision.
        let rev_before_cloud = thumbs.ratio_revision;
        thumbs.busy = 1;
        thumbs.developing.insert("k3".into());
        let (changed, freed) = thumbs.arrived(Arrived::CloudSkipped { path: path.clone(), key: "k3".into() });
        assert!(!changed && freed);
        assert_eq!(thumbs.busy, 0);
        assert!(!thumbs.developing.contains("k3"));
        assert_eq!(thumbs.cloud_skipped.get(&path).map(String::as_str), Some("k3"));
        assert_eq!(thumbs.ratio_revision, rev_before_cloud);
    }

    #[test]
    fn header_cloud_placeholders_skip_without_spawning_helpers_and_exhaust_pump() {
        let _serial = serial();
        let folder = Folder::new("cloud-skip", 5);
        let mut model = folder.model();
        let engine = edited_store::thumbnails().engine();
        edited_store::thumbnails().set_engine(Some("engine-cloud-test".into()));
        let cells = crate::strip::cells(&model, &[]);
        let mut thumbs = Thumbs::default();
        let cloud_paths: Vec<PathBuf> = cells.iter().map(|c| c.want.item.photo.clone()).collect();
        thumbs.arrived(Arrived::Headers { ratios: vec![], edited_ratios: vec![], cloud_placeholders: cloud_paths.clone(), smalls: vec![] });
        assert_eq!(thumbs.header_cloud.len(), 5);
        if model.engine_paths().is_some() {
            thumbs.pump(&mut model, &cells, 0..5, None);
            assert_eq!(thumbs.busy, 0, "cloud placeholders must not spawn develop jobs");
            assert!(thumbs.helpers.is_empty(), "cloud-only folder must not start helper processes");
            assert_eq!(thumbs.cloud_skipped.len(), 5);
            assert!(thumbs.header_cloud.is_empty());
            assert!(thumbs.pump_exhausted.is_some());
            // Scrolling to a different viewport clears the exhausted fast path.
            thumbs.pump(&mut model, &cells, 1..5, None);
            assert_eq!(thumbs.pump_exhausted.as_ref().map(|(r, _, _)| r.clone()), Some(1..5));
            thumbs.reset_pump();
            assert!(thumbs.pump_exhausted.is_none());
        }
        edited_store::thumbnails().set_engine(engine);
    }

    /// Minimal test host forwarding `thumbnail_filed` into `thumbs::filed_from_host`,
    /// mirroring `GpuiHost` for end-to-end thumbnail pump tests.
    struct FilingTestHost;

    impl negs_app::host::Host for FilingTestHost {
        fn post(&self, task: negs_app::host::ModelTask) {
            negs_app::host::TestHost.post(task);
        }

        fn after(&self, delay: Duration, task: negs_app::host::TimedModelTask) {
            negs_app::host::TestHost.after(delay, task);
        }

        fn thumbnail_filed(&self, item: Item, key: String, bgra: Vec<u8>, width: u32, height: u32) {
            filed_from_host(item, key, bgra, width, height);
        }
    }

    /// Regression test: editing a cropped or rotated negative changes its
    /// thumbnail key on save. Until the new key's thumbnail is filed, the strip
    /// and grid must keep showing the previous edited thumbnail and its cropped
    /// aspect ratio rather than flashing back to the raw uncropped embedded
    /// preview and jumping in width.
    #[test]
    fn editing_a_cropped_negative_keeps_its_previous_thumbnail_and_width_until_filed() {
        let _serial = serial();
        let mut thumbs = Thumbs::default();
        let folder = PathBuf::from("/scratch/negatives");
        let path = folder.join("DSC_0001.NEF");
        let item = Item::photo(&path);
        let duplicate = Item { photo: path.clone(), variant: Some("dup".into()) };
        let epoch = display_epoch();
        thumbs.set_folder(Some(folder.clone()));

        // Raw 3:2 landscape DSLR scan of a vertical negative (embedded preview is 300×200).
        thumbs.arrived(Arrived::Headers { ratios: vec![(path.clone(), 1.5)], edited_ratios: vec![], cloud_placeholders: vec![], smalls: vec![] });
        thumbs.arrived(Arrived::Embedded {
            path: path.clone(),
            size: ThumbSize::Strip,
            thumb: make_thumb(vec![10; 300 * 200 * 4], 300, 200, false, None),
            epoch,
        });

        // Negative is auto-cropped & rotated 90° to 2:3 portrait (340×512) under key `k1`.
        thumbs.arrived(Arrived::Edited {
            item: item.clone(),
            key: "k1".into(),
            thumb: make_thumb(vec![20; 340 * 512 * 4], 340, 512, false, None).unwrap(),
            read: None,
            epoch,
        });
        let want_k1 = Want { item: item.clone(), key: Some("k1".into()), loose: None };
        let portrait_ratio = 340.0 / 512.0;
        assert_eq!(thumbs.shown(&want_k1, ThumbSize::Strip).unwrap().width, 340);
        assert!((thumbs.ratio(&want_k1).unwrap() - portrait_ratio).abs() < 1e-9);
        let rev_before_edit = thumbs.ratio_revision;

        // User edits exposure -> sidecar saves -> key changes from `k1` to `k2`.
        // Before `k2` is filed, `shown` and `ratio` must keep `k1` (NOT fall back to 300×200 / 1.5).
        let want_k2 = Want { item: item.clone(), key: Some("k2".into()), loose: None };
        let shown_mid_edit = thumbs.shown(&want_k2, ThumbSize::Strip).unwrap();
        assert_eq!((shown_mid_edit.width, shown_mid_edit.height), (340, 512), "must not flash back to uncropped embedded preview");
        assert!((thumbs.ratio(&want_k2).unwrap() - portrait_ratio).abs() < 1e-9, "strip width must not jump to raw scan aspect ratio");
        assert_eq!(
            rules::frame_width(thumbs.ratio(&want_k2)),
            rules::frame_width(thumbs.ratio(&want_k1)),
        );

        // A duplicate of the same negative file has independent `last_edited` state.
        let want_dup = Want { item: duplicate.clone(), key: Some("dup-k1".into()), loose: None };
        assert_eq!(thumbs.shown(&want_dup, ThumbSize::Strip).unwrap().width, 300, "duplicate still uses embedded preview until its own edit is filed");
        assert!((thumbs.ratio(&want_dup).unwrap() - 1.5).abs() < 1e-9);

        // New edited thumbnail `k2` arrives with the same portrait crop: ratio_revision does not bump.
        let (changed, _) = thumbs.arrived(Arrived::Edited {
            item: item.clone(),
            key: "k2".into(),
            thumb: make_thumb(vec![30; 340 * 512 * 4], 340, 512, false, None).unwrap(),
            read: None,
            epoch,
        });
        assert!(!changed, "same crop aspect ratio after edit must not trigger strip relayout");
        assert_eq!(thumbs.ratio_revision, rev_before_edit);
        assert_eq!(thumbs.shown(&want_k2, ThumbSize::Strip).unwrap().width, 340);

        // An actual crop change (to 1:1 square under `k3`) bumps ratio_revision once when filed.
        let want_k3 = Want { item: item.clone(), key: Some("k3".into()), loose: None };
        assert!((thumbs.ratio(&want_k3).unwrap() - portrait_ratio).abs() < 1e-9, "holds old ratio while k3 is filing");
        let (changed, _) = thumbs.arrived(Arrived::Edited {
            item: item.clone(),
            key: "k3".into(),
            thumb: make_thumb(vec![40; 512 * 512 * 4], 512, 512, false, None).unwrap(),
            read: None,
            epoch,
        });
        assert!(changed, "new crop aspect ratio updates layout once");
        assert_eq!(thumbs.ratio_revision, rev_before_edit + 1);
        assert!((thumbs.ratio(&want_k3).unwrap() - 1.0).abs() < 1e-9);

        // Switching folders clears `last_edited` and ignores stale arrivals from the old folder.
        thumbs.set_folder(Some(PathBuf::from("/scratch/other-roll")));
        assert!(thumbs.shown(&want_k3, ThumbSize::Strip).is_none());
        thumbs.arrived(Arrived::Edited {
            item: item.clone(),
            key: "k4".into(),
            thumb: make_thumb(vec![50; 512 * 512 * 4], 512, 512, false, None).unwrap(),
            read: None,
            epoch,
        });
        assert!(thumbs.shown(&Want { item, key: Some("k4".into()), loose: None }, ThumbSize::Strip).is_none());
    }

    /// Reproduces opening a folder of photographs: the first photograph is open
    /// and selected (`open = Some(0)`). As thumbnails develop one by one, the
    /// open/selected photograph must ALSO get a developed thumbnail — filed
    /// from its settled preview rather than staying at its camera preview —
    /// both in the strip and in the grid (including with brightness match on,
    /// mid-edit unsaved changes, emptied cache, and grid fallback when no
    /// matching preview is kept).
    #[test]
    fn opening_a_folder_also_develops_the_selected_open_photograph() {
        let _serial = serial();
        negs_app::host::register(Arc::new(FilingTestHost));
        let dir = std::env::temp_dir().join(format!("negs-gpui-open-thumb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img = image::RgbImage::from_fn(96, 64, |x, y| image::Rgb([(x * 2) as u8, (y * 3) as u8, 120]));
        let mut photos = Vec::new();
        for i in 0..4 {
            let p = dir.join(format!("DSC{i:04}.png"));
            img.save(&p).unwrap();
            photos.push(p);
        }

        let wait_idle = |model: &mut Model| {
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while !model.render_idle() && std::time::Instant::now() < deadline {
                if !negs_app::host::testing::run_posted(model) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            assert!(model.render_idle() && model.preview_current, "open photo settled");
        };

        let pump_until = |model: &mut Model, thumbs: &mut Thumbs, cells: &[crate::strip::Cell]| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                while negs_app::host::testing::run_posted(model) {}
                thumbs.drain();
                thumbs.pump(model, cells, 0..cells.len(), Some(0));
                let all_done = cells.iter().all(|c| {
                    let key = c.want.key.as_ref().unwrap();
                    thumbs.edited.peek(key).is_some_and(|t| !t.stale && !thumbs.redo.contains(key))
                });
                if all_done || std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };

        // Use real defaults including brightness matching (`match_new_photos = true`).
        let mut prefs = negs_app::session::Preferences::default();
        prefs.match_new_photos = true;
        let mut model = Model::new(prefs);
        model.shelf.enabled = true;
        model.launch();
        if model.engine_paths().is_none() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while !model.has_catalog() && std::time::Instant::now() < deadline {
            if !negs_app::host::testing::run_posted(&mut model) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        assert!(model.has_catalog(), "helper catalog loaded");

        let old_engine = edited_store::thumbnails().engine();
        let stamp = format!("open-thumb-test-{}", std::process::id());
        edited_store::thumbnails().set_engine(Some(stamp));

        // 1. Open folder, press G early (or already in grid) before photos[0] finishes developing.
        assert!(model.open_folder(&dir));
        model.shelf.in_grid = true;
        assert!(model.file_open_thumbnail().is_none(), "not settled yet when grid opened early");
        wait_idle(&mut model);

        let cells = crate::strip::cells(&model, &[]);
        assert_eq!(cells.len(), 4);
        assert!(cells[0].open, "first photo is the open/selected one");
        let mut thumbs = Thumbs::default();
        thumbs.drain();

        pump_until(&mut model, &mut thumbs, &cells);
        let developed: Vec<bool> = cells.iter().map(|c| thumbs.edited.contains(c.want.key.as_ref().unwrap())).collect();
        assert_eq!(developed, vec![true, true, true, true], "grid: every thumbnail including the selected open photo must develop");
        assert_eq!(thumbs.stats.filed, 1, "open photo was filed from its settled preview, not re-developed");
        assert_eq!(thumbs.stats.developed, 3, "only the other 3 photos used background helpers");

        // 2. Edit view (strip): after emptying the cache, the open photo is re-filed
        //    alongside the rest, and cleared from `redo`.
        model.shelf.in_grid = false;
        let mut cleanup_keys: Vec<String> = cells.iter().filter_map(|c| c.want.key.clone()).collect();
        for key in &cleanup_keys {
            let _ = std::fs::remove_file(edited_store::thumbnails().path(key));
        }
        thumbs.emptied();
        pump_until(&mut model, &mut thumbs, &cells);
        assert!(!thumbs.redo.contains(cells[0].want.key.as_ref().unwrap()), "re-filed open photo cleared from redo");
        assert_eq!(thumbs.stats.filed, 2, "strip: open photo re-filed from settled preview");

        // 3. Mid-edit in strip: unsaved edits must NOT trigger a sidecar write or
        //    file under the stale look; once saved, the new thumbnail is filed.
        let prev_key = cells[0].want.key.clone().unwrap();
        let other_film = if model.state.film == "kodak_gold_200" { "kodak_portra_400" } else { "kodak_gold_200" };
        model.choose_film(other_film);
        wait_idle(&mut model);
        assert!(model.file_settled_open_thumbnail().is_none(), "unsaved edit must not file or force-save");
        assert!(model.shelf.library.as_ref().unwrap().unsaved(), "sidecar still unsaved");

        model.library_save();
        assert!(!model.shelf.library.as_ref().unwrap().unsaved());
        let cells_after_edit = crate::strip::cells(&model, &[]);
        let new_key = cells_after_edit[0].want.key.clone().unwrap();
        assert_ne!(new_key, prev_key);
        cleanup_keys.push(new_key.clone());
        thumbs.reset_pump();
        pump_until(&mut model, &mut thumbs, &cells_after_edit);
        assert!(thumbs.edited.contains(&new_key), "saved edit filed for open photo in strip");
        assert_eq!(thumbs.stats.filed, 3);

        // 4. Grid fallback when the settled preview doesn't match the new key (e.g.
        //    default film stock changed while in grid on an unedited photo): the
        //    background pump still develops the open photo instead of leaving it stuck.
        let _ = std::fs::remove_file(negs_library::sidecar::sidecar_path(&photos[0]));
        assert!(model.open_folder(&dir));
        wait_idle(&mut model);
        model.shelf.in_grid = true;
        // Change the library's unedited default film without re-rendering the open photo.
        let alt_film = if model.state.film == "kodak_gold_200" { "kodak_portra_400" } else { "kodak_gold_200" };
        {
            let library = model.shelf.library.as_mut().unwrap();
            let mut defaults = library.defaults().clone();
            defaults.new_photo_film = alt_film.into();
            library.set_defaults(defaults);
        }
        assert!(model.file_settled_open_thumbnail().is_none(), "mismatched default must not file old preview");
        let cells_mismatch = crate::strip::cells(&model, &[]);
        let mismatch_key = cells_mismatch[0].want.key.clone().unwrap();
        cleanup_keys.push(mismatch_key.clone());
        let _ = std::fs::remove_file(edited_store::thumbnails().path(&mismatch_key));
        thumbs.reset_pump();
        pump_until(&mut model, &mut thumbs, &cells_mismatch);
        assert!(thumbs.edited.contains(&mismatch_key), "grid fallback developed open photo when kept preview couldn't be reused");

        thumbs.shutdown();
        model.shutdown();
        for key in &cleanup_keys {
            let _ = std::fs::remove_file(edited_store::thumbnails().path(key));
        }
        edited_store::thumbnails().set_engine(old_engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder whose photographs have no film shows their embedded previews
    /// and develops nothing; the one given a film gets its key, and after a
    /// reset its embedded preview is read again.
    #[test]
    fn a_folder_without_films_develops_nothing() {
        let _serial = serial();
        negs_app::host::register(Arc::new(FilingTestHost));
        let dir = std::env::temp_dir().join(format!("negs-gpui-no-film-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..3 {
            image::RgbImage::from_fn(96, 64, |x, y| image::Rgb([(x * 2) as u8, (y * 3) as u8, 120])).save(dir.join(format!("DSC{i:04}.png"))).unwrap();
        }
        let mut prefs = negs_app::session::Preferences::default();
        prefs.library.new_photos_without_film = true;
        let mut model = Model::new(prefs);
        model.shelf.enabled = true;
        model.launch();
        if model.engine_paths().is_none() {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let wait = |model: &mut Model, what: &str, done: &dyn Fn(&Model) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while !done(model) {
                assert!(std::time::Instant::now() < deadline, "{what}");
                if !negs_app::host::testing::run_posted(model) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        };
        wait(&mut model, "the catalog", &|m| m.has_catalog());
        // Keys need an engine's stamp.
        let old_engine = edited_store::thumbnails().engine();
        edited_store::thumbnails().set_engine(Some(format!("no-film-test-{}", std::process::id())));
        assert!(model.open_folder(&dir));
        wait(&mut model, "the camera's picture", &|m| m.shows_camera_picture() && m.placeholder.is_some());

        let mut thumbs = Thumbs::default();
        let size = ThumbSize::ALL[0];
        let read = |thumbs: &mut Thumbs, cells: &[crate::strip::Cell]| {
            thumbs.read(&cells.iter().map(|c| &c.want).collect::<Vec<_>>(), size);
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while thumbs.outstanding() > 0 && std::time::Instant::now() < deadline {
                thumbs.drain();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let cells = crate::strip::cells(&model, &[]);
        assert!(cells.len() == 3 && cells.iter().all(|c| c.want.key.is_none()));
        thumbs.pump(&mut model, &cells, 0..3, Some(0));
        assert_eq!(thumbs.outstanding(), 0, "nothing to develop");
        read(&mut thumbs, &cells);
        assert!(cells.iter().all(|c| thumbs.embedded[slot(size)].contains(&c.want.item.photo)));

        let film = model.state.film.clone();
        model.choose_film(&film);
        model.library_save();
        let cells = crate::strip::cells(&model, &[]);
        assert_eq!(cells.iter().filter(|c| c.want.key.is_some()).count(), 1);
        let item = cells[0].want.item.clone();
        thumbs.last_edited.insert(item.clone(), make_thumb(vec![20; 96 * 64 * 4], 96, 64, false, None).unwrap(), 1);
        thumbs.embedded[slot(size)].clear();
        model.reset_photo_edits();
        let cells = crate::strip::cells(&model, &[]);
        assert!(cells[0].want.key.is_none() && thumbs.edited_for(&cells[0].want).is_none());
        read(&mut thumbs, &cells);
        assert!(thumbs.embedded[slot(size)].contains(&item.photo), "read again after the reset");

        thumbs.shutdown();
        model.shutdown();
        while negs_app::host::testing::run_posted(&mut model) {}
        edited_store::thumbnails().set_engine(old_engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_headers_reads_cached_edited_thumbnail_ratio_upfront() {
        let _serial = serial();
        let dir = std::env::temp_dir().join(format!("negs-gpui-edited-headers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("DSC0001.jpg");
        // Source photo is 3:2 landscape (90×60).
        image::RgbImage::from_pixel(90, 60, image::Rgb([128, 128, 128])).save(&photo).unwrap();

        // Its cached developed thumbnail is cropped to 1:1 square (64×64).
        let key = format!("test-edited-hdr-{}", std::process::id());
        let square = image::RgbaImage::from_pixel(64, 64, image::Rgba([128, 128, 128, 255]));
        let jpeg = edited_store::jpeg(square.as_raw(), 64, 64, 512).unwrap();
        edited_store::thumbnails().save(&jpeg, &key, None).unwrap();

        let item = Item::photo(&photo);
        let want = Want { item: item.clone(), key: Some(key.clone()), loose: None };
        let cell = crate::strip::Cell {
            want: want.clone(),
            name: "DSC0001.jpg".into(),
            summary: negs_library::Summary { edited: true, ..Default::default() },
            open: false,
            pair: false,
            version: None,
            lone: None,
        };

        let mut thumbs = Thumbs::default();
        thumbs.drain();
        thumbs.set_folder(Some(dir.clone()));
        thumbs.read_headers(&[cell], 0);

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while thumbs.ratio(&want).is_none_or(|r| (r - 1.0).abs() > 1e-3) && std::time::Instant::now() < deadline {
            thumbs.drain();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            thumbs.ratio(&want).is_some_and(|r| (r - 1.0).abs() < 1e-3),
            "read_headers must learn cropped ratio upfront from cached edited thumbnail, got {:?}",
            thumbs.ratio(&want)
        );
        // Once the actual edited bitmap arrives later, ratio_revision must NOT bump again.
        let rev_before = thumbs.ratio_revision;
        let (changed, _) = thumbs.arrived(Arrived::Edited {
            item,
            key: key.clone(),
            thumb: make_thumb(vec![1; 64 * 64 * 4], 64, 64, false, None).unwrap(),
            read: Some((photo, ThumbSize::Medium)),
            epoch: display_epoch(),
        });
        assert!(!changed, "loading cached edited bitmap after read_headers must not relayout");
        assert_eq!(thumbs.ratio_revision, rev_before);

        let _ = std::fs::remove_file(edited_store::thumbnails().path(&key));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
