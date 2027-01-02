//! `NEGS_FRAME_BENCH=<out.json>`: the app drives itself through the
//! library's motion and writes how its frames went, then quits. Open a
//! folder (the photograph or folder argument) of 60 or more photographs:
//!
//! 1. waits for the library and the strip's thumbnails to settle;
//! 2. marks a few photographs (on a scratch copy only!) so the strip and
//!    grid draw stars, picks, rejects and a selection;
//! 3. **strip**: flings the strip back and forth for 4 s;
//! 4. **flight**: opens and folds the grid five times (`SheetFlight`);
//! 5. **grid**: flings the open grid down and up for 6 s (four flings each
//!    way from 8000 DIP/s, as `windows/src/ui/grid_bench.rs`);
//!
//! each with every frame asked for, and writes per phase the frame
//! intervals' and the render passes' median, p95, p99 and max (ms) and the
//! frames over 1.5 refresh intervals of 60 Hz.
//!
//! `NEGS_BENCH_TOUR=large` is the pre-release check for large folders
//! (`scripts/prerelease_bench.py`, issue #24): open a folder of thousands of
//! photographs and, while their thumbnails are still being read and
//! developed, it sits idle for 10 s without asking for frames, flings the
//! strip, opens, flings and folds the grid, opens three photographs, and
//! sits idle again. Per phase it adds the UI thread's CPU (% of one core)
//! and its strip and grid syncs (count, median, p95, max ms) to the frame
//! numbers: long syncs and a busy idle UI thread are what made the window
//! sluggish and the CPU busy when nothing happened.
//!
//! `NEGS_BENCH_TOUR=library` starts without a photograph, on the saved Library
//! (`imports.json` in the profile): it flings the grid, then scrolls it down
//! and back up at a steady pace, twice, and adds how many of the photographs on
//! screen were still grey (`blank_cells_percent`).
//!
//! `NEGS_BENCH_TOUR=scroll` opens the grid at the photograph given and
//! scrolls up from it and back down, slowly, fast and flung. Per phase it
//! counts the frames with a photograph on screen that had no picture yet
//! (`blank_frames`), the most at once, and the pictures that went again
//! after they'd been shown (`lost`): a folder on a slow card showed whole
//! rows of blanks. Nothing is marked or edited. `scroll-long` goes up and
//! down the whole folder four times; `scroll-early` starts as soon as the
//! folder's open.
//!
//! `NEGS_BENCH_TOUR=print` instead walks the photograph view for its
//! pictures (no timings): the print on its sheet in three themes, a black
//! border on a black sheet (the light table), cropping and straightening,
//! Image Only and upside down.
//!
//! `NEGS_BENCH_TOUR=guides` shows each of View › Guides over the photograph,
//! then one with a border, in Crop and in Compare.
//!
//! `NEGS_BENCH_TOUR=retouch` works the healing brush on the open photograph
//! with events of its own (a speck, a drag, a source, the keys), and notes
//! the repairs after each: `NEGS_BENCH_SPECKS` gives the specks as
//! `x,y;x,y` fractions of the photograph shown. A scratch copy only.
//!
//! `NEGS_BENCH_TOUR=burn` works Dodge & Burn the same way: a stroke, one
//! added to it, one rubbed out, dodge, the mask, a gradient, an oval,
//! before, and the keys, noting the adjustments after each.
//!
//! `NEGS_BENCH_TOUR=ratios` works the crop panel's saved ratios by keys:
//! saves two, edits and deletes one, noting the list and the crop after each.
//!
//! `NEGS_BENCH_TOUR=order` puts the grid by date and back with its
//! sentence's order menu, noting the photographs' order after each.
//!
//! `NEGS_BENCH_TOUR=lens` walks Prep › Lens on a folder of four RAWs: two made
//! with a lens the database doesn't have, one that names none, and one it has.
//! What the rows say and what is remembered goes to the notes.
//!
//! `NEGS_BENCH_TOUR=browse` steps through the photographs with the arrow keys:
//! looked at for a while, quickly, back again, and with the key held down
//! (issue #40). What each step showed and when is in the render trace
//! (`NEGS_RENDER_TRACE`; `scripts/browse_bench.py` runs and reads it).
//!
//! `NEGS_BENCH_SHOTS=<dir>`: at named moments (the strip, the grid with
//! its marks and selection, filtered, halfway through an opening and a
//! fold held still, other themes) it writes `<dir>/<name>.ready` and holds
//! until `<name>.done` appears (or 6 s), for a script outside to capture
//! the window.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{Context, Window};
use negs_app::model::{LibraryKey, dirty};
use negs_app::theme::ThemeName;
use negs_library::{Filter, FlagFilter, Item};

use crate::NegsApp;
use crate::grid;

#[derive(Clone, Debug)]
enum Step {
    WaitLoaded,
    /// Until nothing is read or developed for a second (at most `secs`).
    WaitThumbs(f64),
    Mark,
    Shot(&'static str),
    /// Flings the strip for `secs`, measured as `phase`.
    StripFling(f64, &'static str),
    /// The strip back on the open photograph (where the fling left it is
    /// nowhere near the grid's cells, so nothing would fly).
    CentreStrip,
    OpenGrid(Option<&'static str>),
    CloseGrid(Option<&'static str>),
    WaitFlight,
    /// Holds a flight at `fraction` of its run.
    Freeze(f64),
    Unfreeze,
    Hold(u64),
    Select,
    Filtered(bool),
    Theme(ThemeName),
    /// Flings the open grid for `secs`, measured as `phase`.
    GridFling(f64, &'static str),
    /// Touchpad swipes down the open grid and back for `secs`, as `phase`:
    /// scroll events at the touchpad's pace, and only the frames they ask for.
    Swipes(f64, &'static str),
    /// The open grid down for half of `secs`, then back up, as `phase`.
    GridPass(f64, &'static str),
    /// Until the saved Library shows.
    WaitLibrary,
    /// Scrolls the open grid by DIP/s (up is negative) for `secs`, as `phase`.
    GridScroll(f64, f64, &'static str),
    /// No frames asked for `secs`: the UI thread's own work, as `phase`.
    Idle(f64, &'static str),
    /// Frames measured as `phase` from here (None stops).
    Measure(Option<&'static str>),
    /// Until the open photograph is developed and nothing's updating.
    WaitDeveloped,
    /// The viewer sheet, by its stored key ("" for the theme's own).
    Sheet(&'static str),
    Guide(&'static str),
    /// A black border, or none.
    BlackBorder(bool),
    /// Begin cropping, or end it (applying or not).
    Crop(Option<bool>),
    Straighten(f64),
    /// Notes the saved crop ratios and which the crop uses.
    Ratios(&'static str),
    /// Clicks one of the crop panel's controls.
    ClickCrop(crate::focus::Stop),
    /// Clicks the saved ratios' row (None), or right-clicks the `n`th in its
    /// open list.
    ClickRatio(Option<usize>),
    /// Clicks the grid sentence's order word.
    ClickOrder,
    /// Notes the photographs in the order shown.
    Order(&'static str),
    ImageOnly(bool),
    UpsideDown(bool),
    /// Compares the first two photographs (or the open one with its
    /// original), side by side or as a slider; None leaves.
    Compare(Option<(bool, negs_app::compare::Layout)>),
    ZoomActual(bool),
    /// A parameter switched on or off (grain, glare: off for pixel compares).
    Param(&'static str, bool),
    /// The edits written to the photograph's sidecar now.
    SaveLibrary,
    /// The export card opened (File › Export: a batch in the grid), or closed.
    Card(bool),
    /// Exports the open photograph with the remembered choices into
    /// `NEGS_BENCH_EXPORT_DIR` under its default name, and waits for it.
    ExportHere,
    /// Opens the `n`th photograph shown.
    OpenItem(usize),
    /// A number parameter of the open photograph.
    Num(&'static str, f64),
    /// Crops the open photograph square and applies it.
    CropSquare,
    /// Rates or flags the open photograph.
    Key(LibraryKey),
    /// Notes what the first `n` photographs carry: marks, exposure, crop.
    Report(usize),
    /// Opens Settings at a page, or closes it.
    Settings(Option<crate::settings_window::Tab>),
    /// Opens a menu of the in-window menu bar (by title) and a submenu.
    MenuBar(Option<(&'static str, Option<usize>)>),
    /// Tiles off and the film's stock menu open, or tiles back on.
    StockMenu(bool),
    /// The film (false) or paper (true) tray opened, or closed (None).
    Tray(Option<bool>),
    /// The lens list opened, or closed keeping (true) what is tried.
    LensList(Option<bool>),
    /// Notes the lens picked, those remembered, and what Prep › Lens says.
    LensNote(&'static str),
    /// A lab scanner chosen (`Some`), or printing again on the paper before it.
    Scanner(Option<&'static str>),
    /// The inspector on this tab.
    InspectorTab(negs_app::edits::Tab),
    /// An inspector module opened or folded, by its title.
    Expand(&'static str, bool),
    /// Every module and every extra control open, or all of them folded.
    ExpandAll(bool),
    /// A text parameter of the open photograph.
    Text(&'static str, &'static str),
    /// The open photograph on this film.
    Film(&'static str),
    /// A border in this style, or none.
    Border(Option<negs_app::border::BorderStyle>),
    /// The inspector's rows scrolled down by this much.
    ScrollRows(f32),
    /// The inspector's Adjustments or Presets pane.
    Pane(negs_app::model::Pane),
    /// Applies the `n`th preset.
    ApplyPreset(usize),
    /// A small state for its picture: 1 Updating, 2 a failed develop,
    /// 3 the empty window (the photograph only hidden), 0 back to normal.
    Small(u8),
    /// The pointer, at fractions of the photograph as it lies.
    Pointer(Pointer, f64, f64),
    /// ⌥-scroll over the middle of the photograph.
    AltScroll(f32),
    /// A key down and up, as `Keystroke::parse` has it; or only down, or up.
    Press(&'static str),
    Down(&'static str),
    Up(&'static str),
    /// Notes the open photograph's repairs and the pane, as this.
    Repairs(&'static str),
    /// Notes its dodging and burning, as this.
    Burn(&'static str),
    /// Dodge & Burn's shape, as if its word were clicked.
    BurnShape(negs_app::dodge_burn::Tool),
    /// Dodge & Burn's Keep to edges tick box.
    BurnEdges(bool),
    /// Reads the open photograph as a scan of a colour negative.
    Negative,
    /// The status bar's Original, pressed or let go.
    HoldOriginal(bool),
    /// Marks a phase in the render trace.
    Trace(&'static str),
    Write,
}

#[derive(Clone, Copy, Debug)]
enum Pointer {
    Move,
    Drag,
    Down,
    /// Down with ⌥ (Alt) held.
    AltDown,
    Up,
}

/// DIP a second: a steady drag of two fingers.
const PASS_SPEED: f64 = 1500.0;

pub fn library_tour() -> bool {
    std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "library")
}

pub struct Bench {
    out: PathBuf,
    shots: Option<PathBuf>,
    steps: Vec<Step>,
    at: usize,
    /// The photograph hidden for the empty window's picture.
    hidden_source: Option<PathBuf>,
    step_started: Instant,
    step_frames: u32,
    /// The phase frames are being measured for, and the last frame's time.
    phase: Option<&'static str>,
    last_frame: Option<Instant>,
    frame_started: Option<Instant>,
    intervals: BTreeMap<&'static str, Vec<f64>>,
    builds: BTreeMap<&'static str, Vec<f64>>,
    quiet_since: Option<Instant>,
    started: Instant,
    notes: Vec<String>,
    export_started: Option<Instant>,
    theme_before: Option<ThemeName>,
    /// The strip's scroll as a fling began.
    origin: f64,
    /// The phase whose UI-thread CPU and syncs are being counted: since
    /// when, and the thread's CPU seconds then.
    window: Option<(&'static str, Instant, Option<f64>)>,
    /// Per phase: seconds, the UI thread's CPU seconds, syncs.
    windows: BTreeMap<&'static str, (f64, Option<f64>, Vec<Sync>)>,
    /// Per phase: what the grid's frames showed.
    blanks: BTreeMap<&'static str, Blanks>,
    /// The load average as the bench began.
    load_before: Option<f64>,
}

/// A strip and grid sync: seconds of wall time and of the UI thread's CPU.
/// The CPU is what the sync costs; the wall time also counts the thread
/// waiting for a core when the machine is busy.
#[derive(Clone, Copy)]
struct Sync {
    wall: f64,
    cpu: f64,
}

thread_local! {
    /// Strip and grid syncs since the counted phase began, while one is.
    static SYNCS: std::cell::RefCell<Option<Vec<Sync>>> = const { std::cell::RefCell::new(None) };
}

/// Whether syncs are being counted (a bench phase is running).
pub fn counting() -> bool {
    SYNCS.with(|s| s.borrow().is_some())
}

/// A strip and grid sync took `wall` seconds, `cpu` of them on the CPU
/// (`NegsApp::after_model_update`).
pub fn note_sync(wall: f64, cpu: f64) {
    SYNCS.with(|s| {
        if let Some(syncs) = s.borrow_mut().as_mut() {
            syncs.push(Sync { wall, cpu });
        }
    });
}

/// What the grid's frames showed while a phase was counted.
#[derive(Default)]
struct Blanks {
    frames: u64,
    blank_frames: u64,
    cells: u64,
    blank_cells: u64,
    /// Those showing the camera's small thumbnail meanwhile.
    small_cells: u64,
    most: usize,
    lost: u64,
    /// The photographs on screen last frame that had a picture.
    pictured: std::collections::HashSet<usize>,
}

thread_local! {
    static BLANKS: std::cell::RefCell<Option<Blanks>> = const { std::cell::RefCell::new(None) };
}

/// A grid frame: each photograph on screen and its picture's long side, if it has one.
pub fn note_pictures(cells: impl Iterator<Item = (usize, Option<u32>)>) {
    BLANKS.with(|b| {
        let mut b = b.borrow_mut();
        let Some(b) = b.as_mut() else { return };
        let (mut blank, mut pictured) = (0, std::collections::HashSet::new());
        for (index, has) in cells {
            b.cells += 1;
            if let Some(pixels) = has {
                b.small_cells += u64::from(pixels <= 320);
                pictured.insert(index);
            } else {
                blank += 1;
                b.lost += u64::from(b.pictured.contains(&index));
            }
        }
        b.frames += 1;
        b.blank_frames += u64::from(blank > 0);
        b.blank_cells += blank as u64;
        b.most = b.most.max(blank);
        b.pictured = pictured;
    });
}

/// The one-minute load average (Mac and Linux).
fn load_average() -> Option<f64> {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn getloadavg(loads: *mut f64, count: i32) -> i32;
        }
        let mut load = 0.0;
        (unsafe { getloadavg(&mut load, 1) } == 1).then_some(load)
    }
    #[cfg(not(unix))]
    None
}

/// The calling thread's CPU time so far, seconds.
pub fn thread_cpu() -> Option<f64> {
    #[cfg(unix)]
    {
        #[repr(C)]
        struct Timespec {
            sec: i64,
            nsec: i64,
        }
        unsafe extern "C" {
            fn clock_gettime(clock: i32, time: *mut Timespec) -> i32;
        }
        #[cfg(target_os = "macos")]
        const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
        #[cfg(not(target_os = "macos"))]
        const CLOCK_THREAD_CPUTIME_ID: i32 = 3;
        let mut t = Timespec { sec: 0, nsec: 0 };
        (unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut t) } == 0).then(|| t.sec as f64 + t.nsec as f64 * 1e-9)
    }
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::FILETIME;
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        unsafe { GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) }.ok()?;
        let ticks = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 * 1e-7;
        Some(ticks(kernel) + ticks(user))
    }
    #[cfg(not(any(unix, windows)))]
    None
}

fn pointer(what: Pointer, position: gpui::Point<gpui::Pixels>) -> gpui::PlatformInput {
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
    let modifiers = gpui::Modifiers::default();
    match what {
        Pointer::Move => PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }),
        Pointer::Drag => PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button: Some(MouseButton::Left), modifiers }),
        Pointer::Down => PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position, modifiers, click_count: 1, first_mouse: false }),
        Pointer::AltDown => {
            let modifiers = gpui::Modifiers { alt: true, ..Default::default() };
            PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Left, position, modifiers, click_count: 1, first_mouse: false })
        }
        Pointer::Up => PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Left, position, modifiers, click_count: 1 }),
    }
}

/// Events as if from the system, once this frame is done.
fn send(window: &mut Window, cx: &mut Context<NegsApp>, events: Vec<gpui::PlatformInput>) {
    window.defer(cx, move |window, cx| {
        for event in events {
            window.dispatch_event(event, cx);
        }
    });
}

fn is_lens_row(kind: negs_app::inspector_view::Kind) -> bool {
    use negs_app::inspector_view::{Kind, schema::LENS_AMOUNTS};
    match kind {
        Kind::Lens | Kind::LensNote | Kind::LensAperture | Kind::LensFocal => true,
        Kind::Slider(a) => LENS_AMOUNTS.iter().any(|l| l.path() == a.path()),
        _ => false,
    }
}

impl Bench {
    pub fn from_env() -> Option<Bench> {
        let out = PathBuf::from(std::env::var_os("NEGS_FRAME_BENCH")?);
        let shots = std::env::var_os("NEGS_BENCH_SHOTS").map(PathBuf::from);
        if let Some(dir) = &shots {
            let _ = std::fs::create_dir_all(dir);
        }
        use Step::*;
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "hold") {
            // The window idle for 20 s, for checks from outside (hit tests).
            return Some(Bench::with_steps(out, shots, vec![WaitLoaded, WaitDeveloped, Hold(20_000), Write]));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "retouch") {
            let specks: Vec<(f64, f64)> = std::env::var("NEGS_BENCH_SPECKS")
                .unwrap_or_default()
                .split(';')
                .filter_map(|p| p.split_once(',').and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?))))
                .collect();
            let (x, y) = specks.first().copied().unwrap_or((0.5, 0.5));
            let mut steps = vec![WaitLoaded, WaitDeveloped, WaitThumbs(30.0), Hold(400)];
            if std::env::var_os("NEGS_BENCH_NEGATIVE").is_some() {
                steps.extend([Negative, Hold(500), WaitDeveloped, Hold(1500), WaitDeveloped]);
            }
            steps.extend([Shot("adjustments"), Repairs("start")]);
            steps.extend([Press("h"), Hold(300), Shot("retouch-empty"), Pointer(self::Pointer::Move, x, y), Hold(100), Shot("brush")]);
            for &(x, y) in &specks {
                steps.extend([Pointer(self::Pointer::Move, x, y), Pointer(self::Pointer::Down, x, y), Pointer(self::Pointer::Up, x, y), Hold(60)]);
            }
            steps.extend([WaitDeveloped, Hold(300), Repairs("clicked"), Shot("healed")]);
            // The last one's source dragged off, another asked for, nudged.
            steps.extend([Press("r"), WaitDeveloped, Repairs("another")]);
            let (x, y) = specks.last().copied().unwrap_or((0.5, 0.5));
            steps.extend([Pointer(self::Pointer::Move, x, y), Pointer(self::Pointer::Down, x, y)]);
            steps.extend((1..=8).map(|i| Pointer(self::Pointer::Drag, x + 0.004 * f64::from(i), y)));
            steps.extend([Hold(100), Shot("dragging"), Pointer(self::Pointer::Up, x + 0.032, y), WaitDeveloped, Repairs("dragged")]);
            steps.extend([Press("right"), Press("right"), WaitDeveloped, Repairs("nudged"), AltScroll(60.0), Repairs("scrolled")]);
            steps.extend([Press(","), Press("."), Press("."), WaitDeveloped, Repairs("sized"), Press("delete"), WaitDeveloped, Repairs("deleted")]);
            // A hair; then Show dust, and before.
            steps.extend([Pointer(self::Pointer::Move, 0.3, 0.3), Pointer(self::Pointer::Down, 0.3, 0.3)]);
            steps.extend((1..=20).map(|i| Pointer(self::Pointer::Drag, 0.3 + 0.008 * f64::from(i), 0.3 + 0.05 * (f64::from(i) * 0.35).sin())));
            steps.extend([Hold(100), Shot("hair-drawing"), Pointer(self::Pointer::Up, 0.46, 0.33), WaitDeveloped, Hold(300), Repairs("hair"), Shot("hair")]);
            steps.extend([Press("d"), Hold(1500), Shot("dust"), Down("\\"), Hold(2500), Shot("dust-before"), Up("\\"), Press("d"), Hold(500)]);
            steps.extend([Down("\\"), Hold(2500), Shot("before"), Up("\\"), Hold(500), Repairs("after-before")]);
            steps.extend([HoldOriginal(true), Hold(2000), Shot("original"), HoldOriginal(false), WaitDeveloped, Hold(300), Repairs("after-original")]);
            steps.extend([Press("escape"), Repairs("escape-once"), ZoomActual(true), Hold(1500), Shot("actual"), ZoomActual(false), Hold(500)]);
            for theme in ThemeName::ALL {
                steps.extend([Theme(theme), Hold(700), Shot(Box::leak(format!("theme-{}", theme.key()).into_boxed_str()))]);
            }
            steps.extend([Press("escape"), Hold(200), Repairs("escape-twice"), Press("f9"), Repairs("f9"), Press("enter"), Repairs("return")]);
            steps.extend([SaveLibrary, Hold(500), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "burn") {
            use self::Pointer::{AltDown, Down, Drag, Move, Up};
            use negs_app::dodge_burn::Tool;
            let line = |from: (f64, f64), to: (f64, f64), down: self::Pointer| {
                let mut s = vec![Pointer(Move, from.0, from.1), Pointer(down, from.0, from.1)];
                s.extend((1..=12).map(|i| {
                    let t = f64::from(i) / 12.0;
                    Pointer(Drag, from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t)
                }));
                s.extend([Hold(80), Pointer(Up, to.0, to.1), WaitDeveloped, Hold(200)]);
                s
            };
            let mut steps = vec![WaitLoaded, WaitDeveloped, WaitThumbs(30.0), Hold(400), Shot("adjustments"), Burn("start")];
            steps.extend([Press("b"), Hold(300), Burn("b"), Shot("burn-empty"), Pointer(Move, 0.3, 0.3), Hold(100), Shot("burn-brush")]);
            steps.extend(line((0.2, 0.3), (0.6, 0.4), Down));
            steps.extend([Burn("painted"), Shot("painted")]);
            steps.extend(line((0.25, 0.6), (0.55, 0.65), Down));
            steps.extend([Burn("added")]);
            steps.extend(line((0.38, 0.32), (0.45, 0.36), AltDown));
            steps.extend([Burn("rubbed"), Press("d"), WaitDeveloped, Burn("dodge"), Press("d"), WaitDeveloped]);
            steps.extend([Press("."), Press("<"), Burn("keys"), Press("m"), Hold(800), Shot("mask"), Burn("mask")]);
            steps.extend([BurnEdges(true), WaitDeveloped, Hold(800), Shot("mask-edges"), Burn("mask-edges"), Press("m")]);
            steps.extend([Press("n"), BurnShape(Tool::Gradient), Hold(100)]);
            steps.extend(line((0.5, 0.05), (0.5, 0.4), Down));
            steps.extend([Burn("gradient"), Shot("gradient"), BurnShape(Tool::Ellipse), Hold(100)]);
            steps.extend(line((0.75, 0.6), (0.85, 0.7), Down));
            steps.extend([Burn("oval"), Shot("oval"), Press("right"), Press("right"), WaitDeveloped, Burn("nudged")]);
            steps.extend([Step::Down("\\"), Hold(2500), Shot("before"), Step::Up("\\"), Hold(500), Burn("after-before")]);
            steps.extend([Press("delete"), WaitDeveloped, Burn("deleted"), Press("h"), Hold(200), Burn("h"), Press("b"), Hold(200), Burn("b-again")]);
            for theme in ThemeName::ALL {
                steps.extend([Theme(theme), Hold(700), Shot(Box::leak(format!("burn-theme-{}", theme.key()).into_boxed_str()))]);
            }
            // Escape leaves Retouch when nothing is selected; F9 returns; Return leaves too.
            steps.extend([Press("escape"), Hold(200), Burn("escape"), Press("f9"), Hold(200), Burn("f9"), Press("enter"), Hold(200), Burn("return"), SaveLibrary, Hold(500), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "order") {
            let mut steps = vec![WaitLoaded, WaitDeveloped, WaitThumbs(20.0), OpenGrid(None), WaitFlight, Hold(300), Order("at first"), Shot("order-first")];
            steps.extend([ClickOrder, Hold(200), Shot("order-menu"), Press("down"), Press("down"), Press("enter"), Hold(800), Order("oldest first"), Shot("order-oldest")]);
            steps.extend([ClickOrder, Hold(200), Press("down"), Press("down"), Press("down"), Press("enter"), Hold(800), Order("newest first"), Shot("order-newest")]);
            steps.extend([Filtered(true), Hold(300), Shot("order-filtered"), Filtered(false), CloseGrid(None), WaitFlight, Hold(800), Shot("order-strip")]);
            steps.extend([OpenGrid(None), WaitFlight, ClickOrder, Hold(200), Press("down"), Press("enter"), Hold(800), Order("name"), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "ratios") {
            let mut steps = vec![WaitLoaded, WaitDeveloped];
            // After a click, Return applies the crop ("done").
            use crate::focus::Stop;
            for (stop, when) in [(Stop::CropAspect(4), "3:2, Return"), (Stop::CropOrient(1), "Portrait, Return"), (Stop::CropFlip, "Flip, Return")] {
                steps.extend([Crop(None), Hold(200), ClickCrop(stop), Hold(200), Press("enter"), Hold(200), Ratios(when), Crop(Some(false)), Hold(200)]);
            }
            // As it was.
            steps.extend([Crop(None), Hold(200), ClickCrop(Stop::CropFlip), Hold(100), ClickCrop(Stop::CropAspect(0)), Hold(100), Crop(Some(true)), WaitDeveloped]);
            steps.extend([Crop(None), Hold(500), Shot("ratios-none")]);
            let press = |steps: &mut Vec<Step>, keys: &[&'static str]| {
                for key in keys {
                    steps.extend([Press(key), Hold(60)]);
                }
            };
            // Back from the last control: Flip, Angle, Portrait, Landscape, Custom.
            press(&mut steps, &["shift-tab", "shift-tab", "shift-tab", "shift-tab", "shift-tab", "enter", "tab", "enter", "cmd-a", "6", "9", ".", "5", "tab", "5", "6", "tab"]);
            steps.extend([Hold(300), Ratios("custom"), Shot("ratios-custom")]);
            press(&mut steps, &["enter", "R", "B", "6", "7"]);
            steps.extend([Hold(300), Shot("ratios-naming")]);
            press(&mut steps, &["enter"]);
            steps.extend([Hold(300), Ratios("saved"), Shot("ratios-saved")]);
            // Custom again (its numbers stay), and a name that's taken.
            press(&mut steps, &["shift-tab", "shift-tab", "shift-tab", "shift-tab", "shift-tab", "shift-tab", "enter", "tab", "tab", "tab", "enter", "r", "b", "6", "7", "enter"]);
            steps.extend([Hold(300), Ratios("taken"), Shot("ratios-taken")]);
            press(&mut steps, &["cmd-a", "R", "Z", "6", "7", "enter"]);
            steps.extend([Hold(300), Ratios("two of a shape"), Crop(Some(true)), WaitDeveloped, SaveLibrary, Crop(None), Hold(300), Ratios("reopened"), Shot("ratios-reopened")]);
            // F2 on the second, the one in use: its name kept, its width changed.
            press(&mut steps, &["shift-tab", "shift-tab", "shift-tab", "shift-tab", "shift-tab", "f2", "tab", "7", "0"]);
            steps.extend([Hold(300), Shot("ratios-editing")]);
            press(&mut steps, &["enter"]);
            steps.extend([Hold(300), Ratios("edited"), Crop(Some(false)), Hold(300), Crop(None), Hold(300), Ratios("not applied"), Shot("ratios-not-applied")]);
            // By mouse: the first moved down, then back up in the list that reopens.
            steps.extend([ClickRatio(None), Hold(300), ClickRatio(Some(0)), Hold(300), Shot("ratios-menu")]);
            press(&mut steps, &["down", "down", "enter"]);
            steps.extend([Hold(300), Ratios("moved down"), Shot("ratios-moved"), ClickRatio(Some(1)), Hold(300)]);
            press(&mut steps, &["down", "down", "enter", "escape"]);
            steps.extend([Hold(300), Ratios("moved up")]);
            // The list: the other one taken, then the first deleted from it.
            press(&mut steps, &["shift-tab", "shift-tab", "shift-tab", "shift-tab", "shift-tab", "enter"]);
            steps.extend([Hold(300), Shot("ratios-list")]);
            press(&mut steps, &["down", "enter"]);
            steps.extend([Hold(300), Ratios("picked"), Theme(ThemeName::PlainDark), Hold(300)]);
            press(&mut steps, &["enter"]);
            steps.extend([Hold(300), Shot("ratios-list-plain-dark"), Theme(ThemeName::Darkroom)]);
            press(&mut steps, &["up", "delete"]);
            steps.extend([Hold(400), Shot("ratios-delete")]);
            press(&mut steps, &["enter"]);
            steps.extend([Hold(400), Ratios("deleted"), Shot("ratios-deleted")]);
            // By mouse and Return: the first Return takes the lit row, the
            // second applies the crop.
            steps.extend([ClickRatio(None), Hold(300)]);
            press(&mut steps, &["enter", "enter"]);
            steps.extend([Hold(300), Ratios("applied"), Crop(None), Hold(300)]);
            press(&mut steps, &["shift-tab", "shift-tab", "shift-tab", "shift-tab", "shift-tab"]);
            // The last, in use, deleted: the row goes and the crop is Custom's.
            press(&mut steps, &["delete"]);
            steps.push(Hold(400));
            press(&mut steps, &["enter"]);
            steps.extend([Hold(400), Ratios("none left"), Shot("ratios-none-left"), Crop(Some(false)), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "look") {
            // The look-parity states in every theme (`NEGS_BENCH_THEMES`,
            // comma-separated keys, or all six): the photograph, both trays,
            // Presets, the grid, Compare and Crop.
            use negs_app::compare::Layout;
            use negs_app::model::Pane;
            let themes: Vec<ThemeName> = match std::env::var("NEGS_BENCH_THEMES") {
                Ok(list) => list.split(',').filter_map(|k| ThemeName::parse(k.trim())).collect(),
                Err(_) => ThemeName::ALL.to_vec(),
            };
            let only: Option<Vec<String>> = std::env::var("NEGS_BENCH_STATES").ok().map(|l| l.split(',').map(|s| s.trim().to_string()).collect());
            let want = |state: &str| only.as_ref().is_none_or(|o| o.iter().any(|s| s == state));
            let mut steps = vec![WaitLoaded, WaitDeveloped, WaitThumbs(30.0), Hold(400)];
            for theme in themes {
                let key = theme.key();
                let name = |state: &str| -> &'static str { Box::leak(format!("{state}-{key}").into_boxed_str()) };
                steps.extend([Theme(theme), Hold(400)]);
                if want("photo") {
                    steps.extend([Shot(name("photo"))]);
                }
                if want("tray-film") {
                    steps.extend([Tray(Some(false)), WaitThumbs(20.0), Hold(800), Shot(name("tray-film")), Tray(None), Hold(200)]);
                }
                if want("tray-paper") {
                    steps.extend([Tray(Some(true)), WaitThumbs(20.0), Hold(800), Shot(name("tray-paper")), Tray(None), Hold(200)]);
                }
                if want("scan") {
                    use negs_app::edits::Tab as T;
                    steps.extend([Scanner(Some("noritsu")), WaitDeveloped, InspectorTab(T::Scan), Hold(600), Shot(name("scan-tab"))]);
                    steps.extend([InspectorTab(T::Lab), Hold(400), Shot(name("scan-lab")), Tray(Some(true)), WaitThumbs(20.0), Hold(800), Shot(name("scan-paper-list")), Tray(None)]);
                    // Edited, with its module open: marks, resets, an end of the range.
                    steps.extend([InspectorTab(T::Scan), Num("lab_scan.keys.c", 3.0), Num("lab_scan.keys.d", -10.0), Num("lab_scan.contrast", 2.0), Num("lab_scan.midtone_contrast", -5.0), Num("lab_scan.hypertone", 0.4), Num("lab_scan.highlights", -1.0)]);
                    steps.extend([Expand("Tone & Tuning", true), WaitDeveloped, Hold(400), Shot(name("scan-tab-edited")), ScrollRows(330.0), Hold(400), Shot(name("scan-tab-tuning")), Expand("Tone & Tuning", false)]);
                    steps.extend([Scanner(None), InspectorTab(T::Prep), WaitDeveloped, Hold(200)]);
                }
                // Every inspector row, page by page: only when asked for (it
                // leaves its edits behind).
                if only.is_some() && want("rows") {
                    use negs_app::border::BorderStyle;
                    use negs_app::edits::Tab as T;
                    let pages = |steps: &mut Vec<Step>, what: &str, n: usize| {
                        for i in 0..n {
                            steps.extend([ScrollRows(i as f32 * 420.0), Hold(300), Shot(name(&format!("rows-{what}-{i}")))]);
                        }
                        steps.push(ScrollRows(0.0));
                    };
                    steps.extend([ExpandAll(true), Num("prep.contrast", 0.2), Num("prep.warmth", -0.1), Num("camera.exposure_compensation_ev", 0.5), Num("print_render.density_curves_morph.gamma_factor", 1.2)]);
                    steps.extend([Text("io.input_interpretation.mode", "assume"), Num("io.photo_long_side_px", 3000.0), Border(Some(BorderStyle::Keyline)), InspectorTab(T::Prep), WaitDeveloped]);
                    pages(&mut steps, "prep", 3);
                    steps.push(InspectorTab(T::Lab));
                    pages(&mut steps, "lab", 9);
                    steps.push(InspectorTab(T::Scan));
                    pages(&mut steps, "scan", 2);
                    steps.push(InspectorTab(T::Output));
                    pages(&mut steps, "output", 2);
                    steps.extend([Scanner(Some("noritsu")), Num("lab_scan.contrast", 2.0), Num("lab_scan.hypertone", 0.4), InspectorTab(T::Scan), WaitDeveloped]);
                    pages(&mut steps, "labscan", 3);
                    steps.extend([Text(negs_app::negative::ROUTE_PATH, negs_app::negative::ROUTE), InspectorTab(T::Prep), WaitDeveloped]);
                    pages(&mut steps, "negative", 2);
                    steps.extend([ExpandAll(false), InspectorTab(T::Lab), Hold(300)]);
                    pages(&mut steps, "folded", 2);
                    // Black and white: the colour filters.
                    steps.extend([Text(negs_app::negative::ROUTE_PATH, negs_app::negative::SCENE_ROUTE), Film("ilford_hp5_plus"), Expand("Color Filter", true), Text("camera.color_filter", "yellow"), WaitDeveloped]);
                    pages(&mut steps, "bw", 1);
                }
                if want("presets") {
                    steps.extend([Pane(Pane::Presets), WaitThumbs(20.0), Hold(600), Shot(name("presets")), ApplyPreset(1), WaitDeveloped, Hold(600), Shot(name("presets-applied")), Pane(Pane::Adjustments), Hold(200)]);
                }
                if want("grid") {
                    steps.extend([OpenGrid(None), WaitFlight, Select, WaitThumbs(20.0), Hold(500), Shot(name("grid")), CloseGrid(None), WaitFlight, Hold(300)]);
                }
                if want("compare") {
                    steps.extend([Compare(Some((false, Layout::SideBySide))), Hold(2500), Shot(name("compare")), Compare(None), Compare(Some((false, Layout::Slider))), Hold(1500), Shot(name("compare-slider")), Compare(None), Hold(300)]);
                }
                if want("crop") {
                    steps.extend([Crop(None), Hold(800), Shot(name("crop")), Crop(Some(false)), WaitDeveloped, Hold(200)]);
                }
                if want("states") {
                    steps.extend([Small(1), Hold(400), Shot(name("updating")), Small(0), Small(2), Hold(400), Shot(name("failed")), Small(0), WaitDeveloped, Small(3), Hold(500), Shot(name("empty")), Small(0), Hold(400)]);
                }
                if want("settings") {
                    use crate::settings_window::Tab;
                    for (tab, t) in [(Tab::Photographs, "settings-photographs"), (Tab::Speed, "settings-speed"), (Tab::Upkeep, "settings-upkeep"), (Tab::Look, "settings-look")] {
                        steps.extend([Settings(Some(tab)), Hold(700), Shot(name(t))]);
                    }
                    steps.extend([Settings(Some(Tab::Photographs)), Settings(None), Hold(400)]);
                }
                if want("export") {
                    steps.extend([Card(true), Hold(500), Shot(name("export-card")), Card(false), Hold(200)]);
                }
            }
            steps.extend([Theme(ThemeName::Darkroom), Hold(200), Write]);
            if shots.is_none() {
                steps.retain(|s| !matches!(s, Shot(_)));
            }
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "lens") {
            // Prep › Lens on the open RAW: its rows, the list, a lens tried
            // with the keys, a search, one kept, and the next photograph's.
            use negs_app::edits::Tab as T;
            let mut steps = vec![WaitLoaded, WaitDeveloped, InspectorTab(T::Prep), Hold(500), LensNote("lens-rows"), Shot("lens-rows")];
            steps.extend([LensList(None), Hold(1500), LensNote("lens-list"), Shot("lens-list")]);
            steps.extend(["down", "down"].map(Press));
            steps.extend([WaitDeveloped, Hold(400), LensNote("lens-tried"), Shot("lens-tried")]);
            steps.extend(["a", "r", "t"].map(Press));
            steps.extend([Hold(400), LensNote("lens-search"), Shot("lens-search")]);
            steps.extend(["down", "enter"].map(Press));
            steps.extend([WaitDeveloped, Hold(400), LensNote("lens-kept"), Shot("lens-kept"), Num(negs_app::model::lens::VIGNETTING, 50.0), WaitDeveloped, Hold(300), LensNote("lens-half"), Shot("lens-half"), SaveLibrary]);
            steps.extend([OpenItem(1), WaitDeveloped, Hold(400), LensNote("lens-next"), Shot("lens-next")]);
            // One without its lens's name, and one with a lens of its own.
            steps.extend([OpenItem(2), WaitDeveloped, Hold(400), LensNote("lens-nameless"), Shot("lens-nameless"), OpenItem(3), WaitDeveloped, Hold(400), LensNote("lens-own"), Shot("lens-own"), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "settings") {
            // Settings' four pages, two themes on Look, and (off the Mac)
            // the in-window menu bar's Photo › Rating open.
            use crate::settings_window::Tab;
            let mut steps = vec![WaitLoaded, WaitDeveloped, Hold(400)];
            for (tab, name) in [(Tab::Photographs, "settings-photographs"), (Tab::Speed, "settings-speed"), (Tab::Upkeep, "settings-upkeep"), (Tab::Look, "settings-look")] {
                steps.extend([Settings(Some(tab)), Hold(700), Shot(name)]);
            }
            steps.extend([Theme(ThemeName::LightTable), Hold(500), Shot("settings-look-light-table"), Theme(ThemeName::PlainDark), Hold(500), Shot("settings-look-plain-dark"), Theme(ThemeName::Darkroom)]);
            steps.extend([Settings(Some(Tab::Photographs)), Settings(None), Hold(400)]);
            // With the tiles off, the film's name opens the stock menu.
            steps.extend([StockMenu(true), Hold(500), Shot("stock-menu-tiles-off"), StockMenu(false)]);
            if !cfg!(target_os = "macos") {
                steps.extend([MenuBar(Some(("Photo", Some(2)))), Hold(500), Shot("menu-photo-rating"), MenuBar(Some(("File", None))), Hold(400), Shot("menu-file"), MenuBar(None)]);
            }
            steps.push(Write);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "sidecar") {
            // The sidecar round trip (`NEGS_BENCH_SIDE`): mac1 edits, crops
            // and rates; pc reads that, then edits two others; mac2 reads.
            const EV: &str = "camera.exposure_compensation_ev";
            let side = std::env::var("NEGS_BENCH_SIDE").unwrap_or_default();
            let mut steps = vec![WaitLoaded, WaitDeveloped, Report(6)];
            match side.as_str() {
                "mac1" => steps.extend([OpenItem(0), WaitDeveloped, Num(EV, 0.7), CropSquare, OpenItem(1), WaitDeveloped, Key(LibraryKey::Rate(3)), OpenItem(2), WaitDeveloped, Key(LibraryKey::Pick)]),
                "pc" => steps.extend([OpenItem(3), WaitDeveloped, Key(LibraryKey::Rate(5)), OpenItem(4), WaitDeveloped, Num(EV, -0.3), Key(LibraryKey::Reject)]),
                _ => {}
            }
            steps.extend([SaveLibrary, OpenItem(0), WaitDeveloped, Report(6), OpenItem(4), WaitDeveloped, Report(6), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "export") {
            // The export card, single and batch, then a real export of the
            // open photograph with grain and glare off (pixel compares).
            let mut steps = vec![WaitLoaded, WaitDeveloped, Param("film_render.grain.active", false), Param("print_render.glare.active", false), WaitDeveloped, SaveLibrary, Hold(400)];
            steps.extend([Card(true), Hold(500), Shot("export-card"), Card(false)]);
            steps.extend([Theme(ThemeName::LightTable), Card(true), Hold(400), Shot("export-card-light-table"), Card(false), Theme(ThemeName::PlainDark), Card(true), Hold(400), Shot("export-card-plain-dark"), Card(false), Theme(ThemeName::Darkroom)]);
            steps.extend([OpenGrid(None), WaitFlight, Select, Hold(300), Card(true), Hold(500), Shot("export-card-batch"), Card(false), CloseGrid(None), WaitFlight, Hold(300)]);
            steps.extend([ExportHere, Hold(300), Write]);
            if shots.is_none() {
                steps.retain(|s| !matches!(s, Shot(_)));
            }
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "print") {
            let mut steps = vec![WaitLoaded, WaitDeveloped, Hold(600), Shot("print-darkroom")];
            steps.extend([Theme(ThemeName::LightTable), Hold(400), Shot("print-light-table"), Theme(ThemeName::PlainDark), Hold(400), Shot("print-plain-dark")]);
            steps.extend([Theme(ThemeName::Darkroom), Sheet("black"), BlackBorder(true), WaitDeveloped, Hold(600), Shot("print-black-border-on-black")]);
            steps.extend([BlackBorder(false), Sheet(""), WaitDeveloped, Crop(None), Hold(800), Shot("crop"), Straighten(4.5), Hold(800), Shot("crop-straighten"), Crop(Some(false)), WaitDeveloped]);
            steps.extend([ImageOnly(true), Hold(500), Shot("image-only"), ImageOnly(false), UpsideDown(true), Hold(500), Shot("upside-down"), UpsideDown(false), Hold(200)]);
            use negs_app::compare::Layout;
            steps.extend([Compare(Some((false, Layout::SideBySide))), Hold(2500), Shot("compare-side-by-side"), Compare(None), Compare(Some((false, Layout::Slider))), Hold(1500), Shot("compare-slider")]);
            steps.extend([ZoomActual(true), Hold(1500), Shot("compare-slider-100"), ZoomActual(false), Compare(None), Compare(Some((true, Layout::SideBySide))), Hold(3000), Shot("compare-original"), Compare(None), Hold(300)]);
            // Crop and Compare in the other two themes the gate asks for.
            for (theme, crop, compare) in [(ThemeName::LightTable, "crop-light-table", "compare-light-table"), (ThemeName::PlainDark, "crop-plain-dark", "compare-plain-dark")] {
                steps.extend([Theme(theme), Hold(300), Crop(None), Straighten(4.5), Hold(800), Shot(crop), Crop(Some(false)), WaitDeveloped]);
                steps.extend([Compare(Some((false, Layout::SideBySide))), Hold(2500), Shot(compare), Compare(None), Hold(300)]);
            }
            steps.extend([Theme(ThemeName::Darkroom), Hold(300), Write]);
            if shots.is_none() {
                steps.retain(|s| !matches!(s, Shot(_)));
            }
            return Some(Bench::with_steps(out, shots, steps));
        }
        if library_tour() {
            let steps = vec![WaitLibrary, GridFling(6.0, "library_fling"), GridPass(12.0, "library_first"), GridPass(12.0, "library_again"), Swipes(9.0, "library_swipes"), Idle(3.0, "library_idle"), Write];
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "guides") {
            use negs_app::compare::Layout;
            let mut steps = vec![WaitLoaded, WaitDeveloped, Hold(600)];
            for (key, shot) in [("thirds", "guide-thirds"), ("golden", "guide-golden"), ("centre", "guide-centre"), ("diagonals", "guide-diagonals"), ("squares", "guide-squares")] {
                steps.extend([Guide(key), Hold(300), Shot(shot)]);
            }
            steps.extend([Guide("diagonals"), ZoomActual(true), Hold(1500), Shot("guide-diagonals-100"), Guide("squares"), Hold(300), Shot("guide-squares-100"), ZoomActual(false), Hold(600)]);
            steps.extend([Guide("golden"), BlackBorder(true), WaitDeveloped, Hold(600), Shot("guide-border"), BlackBorder(false), WaitDeveloped]);
            steps.extend([Crop(None), Hold(800), Shot("guide-crop"), Straighten(4.5), Hold(800), Shot("guide-crop-turned"), Crop(Some(false)), WaitDeveloped]);
            steps.extend([Compare(Some((false, Layout::SideBySide))), Hold(2500), Shot("guide-compare"), Compare(None), Compare(Some((false, Layout::Slider))), Hold(1500), Shot("guide-compare-slider"), Compare(None)]);
            steps.extend([Guide(""), Hold(300), Shot("guide-none"), Write]);
            if shots.is_none() {
                steps.retain(|s| !matches!(s, Shot(_)));
            }
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "browse") {
            let mut steps = vec![WaitLoaded, WaitDeveloped, WaitThumbs(15.0), Trace("dwell")];
            for _ in 0..4 {
                steps.extend([Press("right"), Hold(5000)]);
            }
            // Over those just looked at, then on past them.
            steps.push(Trace("back"));
            for _ in 0..4 {
                steps.extend([Press("left"), Hold(700)]);
            }
            steps.push(Trace("quick"));
            for _ in 0..8 {
                steps.extend([Press("right"), Hold(700)]);
            }
            steps.extend([WaitDeveloped, Hold(1500), Trace("held")]);
            for _ in 0..16 {
                steps.extend([Press("right"), Hold(40)]);
            }
            steps.extend([WaitDeveloped, Hold(2500), Trace("end"), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "large") {
            // Nothing waits for thumbnails: the point is how the window does
            // while they're coming. Nothing is marked either.
            let mut steps = vec![WaitLoaded, Hold(1000), Idle(10.0, "large_idle"), StripFling(4.0, "large_strip"), CentreStrip, Hold(300)];
            // The first opening (unmeasured) lays the grid out; a measured
            // fling, then a measured fold and opening.
            steps.extend([OpenGrid(None), WaitFlight, Hold(300), GridFling(6.0, "large_grid"), CloseGrid(Some("large_flight_fold")), WaitFlight, Hold(300)]);
            steps.extend([OpenGrid(Some("large_flight_open")), WaitFlight, Hold(300), CloseGrid(None), WaitFlight, Hold(300)]);
            steps.push(Measure(Some("large_open")));
            for n in [1, 2, 3] {
                steps.extend([OpenItem(n), WaitDeveloped]);
            }
            steps.extend([Measure(None), Idle(10.0, "large_idle_after"), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "scroll-early") {
            // At once, while the folder's headers are still being read.
            let mut steps = vec![WaitLoaded, OpenGrid(None), WaitFlight];
            for (speed, secs, phase) in [(-3000.0, 2.0, "early_up"), (-6000.0, 1.0, "early_fling"), (6000.0, 1.5, "early_down")] {
                steps.extend([GridScroll(speed, secs, phase), Hold(300)]);
            }
            steps.extend([Measure(Some("early_still")), Hold(3000), Measure(None), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "scroll-long") {
            // Up and down the whole folder, for its memory from outside.
            let mut steps = vec![WaitLoaded, WaitDeveloped, OpenGrid(None), WaitFlight, Hold(2000)];
            for (speed, phase) in [(-5000.0, "long_1"), (5000.0, "long_2"), (-5000.0, "long_3"), (5000.0, "long_4")] {
                steps.extend([GridScroll(speed, 8.0, phase), Hold(1500)]);
            }
            steps.push(Write);
            return Some(Bench::with_steps(out, shots, steps));
        }
        if std::env::var("NEGS_BENCH_TOUR").is_ok_and(|t| t == "scroll") {
            let mut steps = vec![WaitLoaded, WaitDeveloped, OpenGrid(None), WaitFlight, Hold(3000)];
            for (speed, secs, phase) in [
                (-600.0, 5.0, "up_slow"),
                (-2000.0, 4.0, "up_fast"),
                (-6000.0, 1.0, "up_fling"),
                (2000.0, 4.0, "down_again"),
                (6000.0, 1.0, "down_fling"),
                (-2000.0, 4.0, "up_again"),
            ] {
                steps.extend([GridScroll(speed, secs, phase), Hold(1500)]);
            }
            steps.extend([Measure(Some("still")), Hold(3000), Measure(None), WaitThumbs(6.0), Write]);
            return Some(Bench::with_steps(out, shots, steps));
        }
        let mut steps = vec![WaitLoaded, WaitThumbs(150.0), Mark, Hold(400), Shot("strip"), StripFling(4.0, "strip"), CentreStrip, Hold(300)];
        // A first opening to warm the grid's thumbnails, then settle.
        steps.extend([OpenGrid(None), WaitFlight, WaitThumbs(150.0), CloseGrid(None), WaitFlight, Hold(500)]);
        for _ in 0..5 {
            steps.extend([OpenGrid(Some("flight_open")), WaitFlight, Hold(250), CloseGrid(Some("flight_fold")), WaitFlight, Hold(250)]);
        }
        steps.extend([OpenGrid(None), WaitFlight, Select, Hold(400), Shot("grid"), GridFling(6.0, "grid"), Hold(300)]);
        steps.extend([Filtered(true), Hold(400), Shot("grid-filtered"), Filtered(false), Hold(200)]);
        steps.extend([Theme(ThemeName::ContactSheet), Hold(400), Shot("grid-contact-sheet"), Theme(ThemeName::LightTable), Hold(400), Shot("grid-light-table")]);
        steps.extend([Theme(ThemeName::Darkroom), Hold(300), CloseGrid(None), Freeze(0.45), Hold(300), Shot("fold-midflight"), Unfreeze, WaitFlight, Hold(300)]);
        steps.extend([OpenGrid(None), Freeze(0.4), Hold(300), Shot("open-midflight"), Unfreeze, WaitFlight, Hold(200), CloseGrid(None), WaitFlight, Hold(300), Write]);
        if shots.is_none() {
            steps.retain(|s| !matches!(s, Shot(_)));
        }
        Some(Bench::with_steps(out, shots, steps))
    }

    fn with_steps(out: PathBuf, shots: Option<PathBuf>, steps: Vec<Step>) -> Bench {
        let now = Instant::now();
        Bench {
            out,
            shots,
            steps,
            at: 0,
            hidden_source: None,
            step_started: now,
            step_frames: 0,
            phase: None,
            last_frame: None,
            frame_started: None,
            intervals: BTreeMap::new(),
            builds: BTreeMap::new(),
            quiet_since: None,
            started: now,
            notes: vec![],
            export_started: None,
            theme_before: None,
            origin: 0.0,
            window: None,
            windows: BTreeMap::new(),
            blanks: BTreeMap::new(),
            load_before: load_average(),
        }
    }

    /// A render pass starts: its interval from the last one, if measured.
    pub fn frame_start(&mut self) {
        let now = Instant::now();
        if let (Some(phase), Some(last)) = (self.phase, self.last_frame) {
            self.intervals.entry(phase).or_default().push((now - last).as_secs_f64() * 1000.0);
        }
        self.last_frame = self.phase.map(|_| now);
        self.frame_started = Some(now);
    }

    /// The render pass is built.
    pub fn frame_end(&mut self) {
        if let (Some(phase), Some(start)) = (self.phase, self.frame_started.take()) {
            self.builds.entry(phase).or_default().push(start.elapsed().as_secs_f64() * 1000.0);
        }
    }

    fn measure(&mut self, phase: Option<&'static str>) {
        self.phase = phase;
        self.last_frame = phase.map(|_| Instant::now());
        self.count(phase);
    }

    /// Ends the counted phase, if one is, and begins `phase`'s.
    fn count(&mut self, phase: Option<&'static str>) {
        let syncs = SYNCS.with(|s| s.borrow_mut().take()).unwrap_or_default();
        let blanks = BLANKS.with(|b| b.borrow_mut().take()).unwrap_or_default();
        if let Some((name, since, cpu)) = self.window.take() {
            let entry = self.windows.entry(name).or_insert((0.0, Some(0.0), vec![]));
            entry.0 += since.elapsed().as_secs_f64();
            entry.1 = match (entry.1, cpu, thread_cpu()) {
                (Some(sum), Some(then), Some(now)) => Some(sum + now - then),
                _ => None,
            };
            entry.2.extend(syncs);
            if blanks.frames > 0 {
                self.blanks.insert(name, blanks);
            }
        }
        if let Some(name) = phase {
            SYNCS.with(|s| *s.borrow_mut() = Some(vec![]));
            BLANKS.with(|b| *b.borrow_mut() = Some(Blanks::default()));
            self.window = Some((name, Instant::now(), thread_cpu()));
        }
    }

    fn next(&mut self) {
        self.at += 1;
        self.step_started = Instant::now();
        self.step_frames = 0;
        self.quiet_since = None;
    }

    /// Runs the current step; called at the start of every render.
    pub fn tick(&mut self, app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
        self.step_frames += 1;
        // Timed from the step's first frame, which may come late after an
        // idle phase (a covered window draws nothing): a fling timed from
        // the step before would end at once.
        if self.step_frames == 1 {
            self.step_started = Instant::now();
        }
        let in_step = self.step_started.elapsed();
        let Some(step) = self.steps.get(self.at).cloned() else { return };
        if !matches!(step, Step::Idle(..) | Step::Swipes(..)) {
            window.request_animation_frame();
        }
        if self.step_frames % 120 == 1 {
            eprintln!(
                "bench: step {} {:?} frame {} library {} source {} first_render {} failed {} strip {} outstanding {} in_grid {}",
                self.at, step, self.step_frames, app.model.shelf.library.is_some(), app.model.source.is_some(), app.model.first_render_shown,
                app.model.render_failed, app.strip.cells.len(), app.thumbs.outstanding(), app.model.shelf.in_grid
            );
        }
        if self.started.elapsed() > Duration::from_secs(600) {
            self.notes.push(format!("timed out at step {} ({step:?})", self.at));
            return self.write(app, cx);
        }
        match step {
            Step::WaitLoaded => {
                if app.model.shelf.library.is_some() && app.model.source.is_some() && (app.model.first_render_shown || app.model.render_failed) && !app.strip.cells.is_empty() {
                    self.notes.push(format!("loaded in {:.1} s, {} photographs", self.started.elapsed().as_secs_f64(), app.strip.cells.len()));
                    self.next();
                }
            }
            Step::WaitThumbs(max) => {
                let quiet = app.thumbs.outstanding() == 0;
                match (quiet, self.quiet_since) {
                    (true, None) => self.quiet_since = Some(Instant::now()),
                    (false, _) => self.quiet_since = None,
                    _ => {}
                }
                let settled = self.quiet_since.is_some_and(|t| t.elapsed() > Duration::from_secs(1));
                if settled || in_step.as_secs_f64() > max {
                    self.notes.push(format!("thumbnails {} after {:.1} s", if settled { "settled" } else { "still coming" }, in_step.as_secs_f64()));
                    self.next();
                }
            }
            Step::Mark => {
                mark(app);
                app.after_model_update(cx);
                self.next();
            }
            Step::Select => {
                let items: Vec<Item> = app.model.shown_items();
                let open = app.model.library_item();
                let selection = &mut app.model.shelf.selection;
                if let Some(open) = open {
                    selection.select(&open);
                }
                for i in [8usize, 9, 10] {
                    if let Some(item) = items.get(i) {
                        selection.toggle(item, Some(&items));
                    }
                }
                app.model.dirty |= dirty::STRIP | dirty::CHROME;
                app.after_model_update(cx);
                self.next();
            }
            Step::Shot(name) => {
                let Some(dir) = self.shots.clone() else { return self.next() };
                // Set aside by Stage Manager, the window is captured small.
                if self.step_frames == 1 {
                    cx.activate(true);
                }
                // A few frames on screen first.
                if self.step_frames == 4 {
                    let _ = std::fs::write(dir.join(format!("{name}.ready")), b"");
                }
                if dir.join(format!("{name}.done")).exists() || in_step > Duration::from_secs(6) {
                    if in_step > Duration::from_secs(6) {
                        self.notes.push(format!("shot {name} not taken"));
                    }
                    self.next();
                }
            }
            Step::StripFling(secs, phase) => {
                if self.step_frames == 1 {
                    self.origin = app.strip.scroll;
                    self.measure(Some(phase));
                }
                let t = in_step.as_secs_f64();
                // Back and forth over the row at 2400 DIP/s.
                let span = (app.strip.layout.width - app.strip.visible_width()).max(1.0);
                let travel = (2400.0 * t) % (2.0 * span);
                let x = if travel < span { travel } else { 2.0 * span - travel };
                app.strip.set_scroll(x);
                crate::strip::request_now(app);
                if t >= secs {
                    self.measure(None);
                    self.next();
                }
            }
            Step::CentreStrip => {
                crate::strip::centre_open(app);
                crate::strip::request_now(app);
                self.next();
            }
            Step::OpenGrid(phase) => {
                grid::open(app);
                app.after_model_update(cx);
                self.measure(phase);
                self.next();
            }
            Step::CloseGrid(phase) => {
                grid::close(app, true);
                app.after_model_update(cx);
                self.measure(phase);
                self.next();
            }
            Step::WaitFlight => {
                if app.grid.flight.is_none() {
                    self.measure(None);
                    self.next();
                }
            }
            Step::Freeze(fraction) => {
                if let Some(f) = app.grid.flight.as_mut() {
                    f.freeze(Some(fraction * grid::DURATION));
                }
                self.next();
            }
            Step::Unfreeze => {
                if let Some(f) = app.grid.flight.as_mut() {
                    f.freeze(None);
                }
                self.next();
            }
            Step::Idle(secs, phase) => {
                if self.step_frames == 1 {
                    self.count(Some(phase));
                    // Frames come only from the model's own updates now
                    // (maybe none): a timer ends the phase and asks for one.
                    let wait = Duration::from_secs_f64(secs);
                    let at = self.at;
                    cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(wait).await;
                        let _ = this.update_in(cx, |app, window, _| {
                            if let Some(bench) = app.bench.as_mut().filter(|b| b.at == at) {
                                bench.count(None);
                                bench.next();
                            }
                            window.refresh();
                        });
                    })
                    .detach();
                }
            }
            Step::Measure(phase) => {
                self.measure(phase);
                self.next();
            }
            Step::Hold(ms) => {
                if in_step >= Duration::from_millis(ms) {
                    self.next();
                }
            }
            Step::Filtered(on) => {
                let mut filter = Filter::default();
                if on {
                    filter.toggle_flag(FlagFilter::Pick);
                    filter.toggle_flag(FlagFilter::Unflagged);
                }
                app.model.set_library_filter(filter);
                app.after_model_update(cx);
                self.next();
            }
            Step::Theme(name) => {
                self.theme_before.get_or_insert(app.theme.name);
                app.theme = crate::theme_gpui::GpuiTheme::from_name(name);
                self.next();
            }
            Step::WaitLibrary => {
                if app.model.browsing_imports() && app.grid.shown && !app.grid.cells.is_empty() {
                    self.notes.push(format!("library in {:.1} s, {} photographs", self.started.elapsed().as_secs_f64(), app.grid.cells.len()));
                    self.next();
                }
            }
            Step::Swipes(secs, phase) => {
                if self.step_frames == 1 {
                    self.measure(Some(phase));
                    let started = Instant::now();
                    let position = gpui::point(window.viewport_size().width * 0.6, window.viewport_size().height * 0.5);
                    cx.spawn_in(window, async move |this, cx| {
                        let mut last = 0.0;
                        loop {
                            cx.background_executor().timer(Duration::from_millis(8)).await;
                            let t = started.elapsed().as_secs_f64();
                            let y = flung(t, f64::MAX);
                            let delta = gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px((last - y) as f32)));
                            last = y;
                            let sent = cx.update(|window, cx| {
                                window.dispatch_event(gpui::PlatformInput::Scroll(gpui::ScrollEvent { position, delta, ..Default::default() }), cx);
                            });
                            if t >= secs || sent.is_err() {
                                break;
                            }
                        }
                        let _ = this.update_in(cx, |app, window, _| {
                            if let Some(bench) = app.bench.as_mut() {
                                bench.measure(None);
                                bench.next();
                            }
                            window.refresh();
                        });
                    })
                    .detach();
                }
            }
            Step::GridPass(secs, phase) => {
                if self.step_frames == 1 {
                    self.measure(Some(phase));
                }
                let t = in_step.as_secs_f64();
                let max = (app.grid.layout.height - app.grid.viewport()).max(0.0);
                app.grid.set_scroll((PASS_SPEED * t.min(secs - t)).clamp(0.0, max));
                grid::request_now(app);
                if t >= secs {
                    self.measure(None);
                    self.next();
                }
            }
            Step::GridFling(secs, phase) => {
                if self.step_frames == 1 {
                    self.measure(Some(phase));
                }
                let t = in_step.as_secs_f64();
                let max = (app.grid.layout.height - app.grid.viewport()).max(0.0);
                app.grid.set_scroll(flung(t, max));
                grid::request_now(app);
                if t >= secs {
                    self.measure(None);
                    self.next();
                }
            }
            Step::GridScroll(speed, secs, phase) => {
                if self.step_frames == 1 {
                    self.origin = app.grid.scroll;
                    self.measure(Some(phase));
                }
                let t = in_step.as_secs_f64();
                app.grid.set_scroll(self.origin + speed * t);
                grid::request_now(app);
                if t >= secs {
                    self.measure(None);
                    self.next();
                }
            }
            Step::WaitDeveloped => {
                if (app.model.image.is_some() && app.model.badge().is_none() && in_step > Duration::from_millis(300)) || app.model.render_failed || in_step > Duration::from_secs(60) {
                    self.next();
                }
            }
            Step::Sheet(key) => {
                app.model.prefs.viewer_sheet = key.to_string();
                app.model.dirty |= dirty::CANVAS;
                self.next();
            }
            Step::Guide(key) => {
                app.model.prefs.guides = key.to_string();
                app.model.dirty |= dirty::CANVAS;
                self.next();
            }
            Step::BlackBorder(on) => {
                app.model.set_border(
                    |b| {
                        b.enabled = on;
                        b.style = negs_app::border::BorderStyle::Solid;
                        b.color = negs_app::border::BorderColor::BLACK;
                    },
                    "Border",
                );
                app.after_model_update(cx);
                self.next();
            }
            Step::Crop(end) => {
                match end {
                    None => app.model.begin_crop(),
                    Some(apply) => app.model.end_crop(apply),
                }
                app.after_model_update(cx);
                self.next();
            }
            Step::ClickCrop(stop) => {
                if let Some(b) = app.inspector.focus.bounds_of(stop) {
                    let at = b.center();
                    send(window, cx, vec![pointer(Pointer::Down, at), pointer(Pointer::Up, at)]);
                }
                self.next();
            }
            Step::ClickRatio(row) => {
                if let Some(b) = app.inspector.focus.bounds_of(crate::focus::Stop::CropSaved) {
                    use crate::widgets::menu as dress;
                    let down = row.map_or(-f32::from(b.size.height) / 2.0, |n| 1.0 + dress::PAD + dress::ROW * (n as f32 + 0.5));
                    let position = gpui::point(b.origin.x + gpui::px(60.0), b.origin.y + b.size.height + gpui::px(down));
                    let button = if row.is_some() { gpui::MouseButton::Right } else { gpui::MouseButton::Left };
                    let modifiers = gpui::Modifiers::default();
                    let events = vec![
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }),
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position, modifiers, click_count: 1 }),
                    ];
                    send(window, cx, events);
                }
                self.next();
            }
            Step::ClickOrder => {
                if let Some((x, y)) = app.grid.order_word() {
                    let (position, button, modifiers) = (gpui::point(gpui::px(x as f32), gpui::px(y as f32)), gpui::MouseButton::Left, gpui::Modifiers::default());
                    let events = vec![
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }),
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent { button, position, modifiers, click_count: 1 }),
                    ];
                    send(window, cx, events);
                }
                self.next();
            }
            Step::Order(when) => {
                let names: Vec<&str> = app.grid.cells.iter().map(|c| c.name.as_str()).collect();
                self.notes.push(format!("order {when}: {} (scrolled {:.0})", names.join(" "), app.grid.scroll));
                self.next();
            }
            Step::Ratios(when) => {
                let ratios = &app.model.prefs.crop_ratios;
                let list: Vec<_> = ratios.iter().map(|r| format!("{} {}×{}", r.name, r.width, r.height)).collect();
                let crop = app.model.crop_session.as_ref().map(|s| {
                    let shown = s.shown();
                    let used = s.saved(ratios).map_or(s.aspect.title(), |i| ratios[i].name.as_str());
                    format!("{used} {}×{}, {:.4}", s.custom.width, s.custom.height, shown.width / shown.height)
                });
                self.notes.push(format!("ratios {when}: [{}] crop {}", list.join(", "), crop.unwrap_or("done".into())));
                self.next();
            }
            Step::Straighten(angle) => {
                if let Some(s) = app.model.crop_session.as_mut() {
                    s.begin_straightening();
                    s.straighten(angle);
                    s.end_straightening();
                }
                app.model.crop_changed();
                self.next();
            }
            Step::ImageOnly(on) => {
                app.canvas.image_only = on;
                self.next();
            }
            Step::UpsideDown(on) => {
                app.canvas.upside_down = on;
                self.next();
            }
            Step::Compare(how) => {
                match how {
                    None => crate::compare_view::leave(app),
                    Some((true, layout)) => app.model.compare_with_original(layout),
                    Some((false, layout)) => {
                        let items = app.model.shown_items();
                        if let (Some(a), Some(b)) = (items.first(), items.get(1)) {
                            app.model.compare(a.clone(), b.clone(), negs_app::compare::Origin::Photo);
                            app.model.set_compare_layout(layout);
                        }
                    }
                }
                app.after_model_update(cx);
                self.next();
            }
            Step::ZoomActual(on) => {
                app.model.zoom(!on);
                app.after_model_update(cx);
                self.next();
            }
            Step::Param(path, on) => {
                app.model.set(path, serde_json::Value::Bool(on));
                app.after_model_update(cx);
                self.next();
            }
            Step::SaveLibrary => {
                if let Err(error) = app.model.library_save_now() {
                    self.notes.push(format!("library save: {error}"));
                }
                self.next();
            }
            Step::Card(open) => {
                if open {
                    crate::export_card::open(app, true, cx);
                } else {
                    crate::export_card::close(app, cx);
                }
                self.next();
            }
            Step::ExportHere => {
                if self.step_frames == 1 {
                    match std::env::var_os("NEGS_BENCH_EXPORT_DIR") {
                        Some(dir) => {
                            let choices = crate::export_card::Choices::from_prefs(&app.model.prefs);
                            let path = std::path::PathBuf::from(dir).join(app.model.default_name(choices.format));
                            self.notes.push(format!("export {} with {:?}", path.display(), choices.engine));
                            self.export_started = Some(Instant::now());
                            app.model.export(path, choices.engine, choices.size(), choices.settings());
                            app.after_model_update(cx);
                        }
                        None => self.notes.push("ExportHere: NEGS_BENCH_EXPORT_DIR unset".into()),
                    }
                } else if (!app.model.exporting && !app.model.saving && in_step > Duration::from_millis(500)) || in_step > Duration::from_secs(600) {
                    if let Some(started) = self.export_started.take() {
                        self.notes.push(format!("export ended after {:.1} s: {}", started.elapsed().as_secs_f64(), app.model.status));
                    }
                    self.next();
                }
            }
            Step::Trace(phase) => {
                negs_app::trace::event("bench_phase", || serde_json::json!({"phase": phase}));
                self.next();
            }
            Step::OpenItem(n) => {
                if let Some(item) = app.model.shown_items().get(n).cloned() {
                    app.model.open_item(item);
                    app.after_model_update(cx);
                }
                self.next();
            }
            Step::Num(path, v) => {
                app.model.set(path, serde_json::json!(v));
                app.after_model_update(cx);
                self.next();
            }
            Step::CropSquare => {
                app.model.begin_crop();
                if let Some(session) = app.model.crop_session.as_mut() {
                    session.choose(negs_app::crop::CropAspect::Square);
                }
                app.model.crop_changed();
                app.model.end_crop(true);
                app.after_model_update(cx);
                self.next();
            }
            Step::Key(key) => {
                app.model.library_key(key);
                app.after_model_update(cx);
                self.next();
            }
            Step::Report(n) => {
                let open = app.model.library_item();
                let items = app.model.shown_items();
                for item in items.iter().take(n) {
                    let name = item.photo.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    let Some(library) = app.model.shelf.library.as_ref() else { break };
                    let summary = library.summary(item);
                    let mut line = format!("{name}: rating {} flag {:?} edited {}", summary.rating, summary.flag, summary.edited);
                    if open.as_ref() == Some(item) {
                        let c = app.model.state.crop;
                        line += &format!(" (open: ev {} crop {:.3},{:.3} {:.3}×{:.3})", app.model.value("camera.exposure_compensation_ev"), c.rect.x, c.rect.y, c.rect.width, c.rect.height);
                    }
                    self.notes.push(line);
                }
                self.next();
            }
            Step::Settings(tab) => {
                match tab {
                    Some(tab) => {
                        app.model.prefs.settings_tab = tab.title().into();
                        crate::settings_window::open(app, cx);
                    }
                    None => {
                        if let Some(handle) = app.settings_window.take() {
                            let _ = handle.update(cx, |_, window, _| window.remove_window());
                        }
                    }
                }
                cx.notify();
                self.next();
            }
            Step::Scanner(scanner) => {
                match scanner {
                    Some(id) => app.model.choose_lab_scanner(id),
                    // The edits made while scanning go too.
                    None => {
                        while app.model.lab_scan_active() && app.model.undo_title().is_some() {
                            app.model.perform_undo();
                        }
                    }
                }
                app.after_model_update(cx);
                cx.notify();
                self.next();
            }
            Step::InspectorTab(tab) => {
                crate::inspector::choose_tab(app, tab, cx);
                self.next();
            }
            Step::Expand(title, open) => {
                app.model.prefs.set_expanded(title, open);
                cx.notify();
                self.next();
            }
            Step::ExpandAll(open) => {
                let prefs = &mut app.model.prefs;
                prefs.lab_all_controls = open;
                let own = ["Color Filter", "Tone & Tuning", "Output", "Input Colour"];
                for title in negs_app::state::ADJUSTMENT_GROUPS.iter().map(|g| g.title).chain(own) {
                    prefs.set_expanded(title, open);
                }
                cx.notify();
                self.next();
            }
            Step::Text(path, v) => {
                app.model.set(path, serde_json::json!(v));
                app.after_model_update(cx);
                self.next();
            }
            Step::Film(stock) => {
                app.model.choose_film(stock);
                app.after_model_update(cx);
                self.next();
            }
            Step::Border(style) => {
                app.model.set_border(
                    |b| {
                        b.enabled = style.is_some();
                        b.style = style.unwrap_or(b.style);
                    },
                    "Border",
                );
                app.after_model_update(cx);
                self.next();
            }
            Step::ScrollRows(y) => {
                app.inspector.scroll_handle.set_offset(gpui::point(gpui::px(0.0), gpui::px(-y)));
                cx.notify();
                self.next();
            }
            Step::LensNote(when) => {
                let lens = &app.model.lens;
                let view = crate::inspector::build_inspector_view(&app.model);
                let rows: Vec<String> = view.rows.iter().filter(|r| r.visible && r.kind.is_some_and(is_lens_row)).map(|r| format!("{}={}{}", r.title, r.value, r.hint)).collect();
                let list = lens.list.as_ref().map(|v| (v.at, v.query.clone(), app.model.lens_groups().iter().map(|g| (g.title.clone(), g.rows.len())).collect::<Vec<_>>()));
                self.notes.push(format!("{when}: file {:?}, remembered {:?}, list {list:?}, rows {rows:?}", lens.file, app.model.prefs.lenses));
                self.next();
            }
            Step::LensList(how) => {
                match how {
                    None => app.model.toggle_lens_list(),
                    Some(keep) => app.model.end_lens_list(keep),
                }
                app.after_model_update(cx);
                cx.notify();
                self.next();
            }
            Step::Tray(how) => {
                match how {
                    Some(paper) => {
                        if app.model.tray_shown() != Some(paper) {
                            app.model.open_tray(paper);
                        }
                    }
                    None => {
                        if app.model.tray_shown().is_some() {
                            app.model.end_tray(false);
                        }
                    }
                }
                app.after_model_update(cx);
                cx.notify();
                self.next();
            }
            Step::Small(n) => {
                let m = &mut app.model;
                match n {
                    1 => m.shows_activity = true,
                    2 => {
                        m.render_failed = true;
                        m.develop_error = Some("The RAW file couldn’t be read: it ends early.".to_string());
                    }
                    3 => self.hidden_source = m.source.take(),
                    _ => {
                        m.shows_activity = false;
                        if let Some(source) = self.hidden_source.take() {
                            m.source = Some(source);
                        }
                        if m.render_failed {
                            m.retry_develop();
                        }
                    }
                }
                app.after_model_update(cx);
                cx.notify();
                self.next();
            }
            Step::ApplyPreset(n) => {
                if let Some(file) = app.model.presets.get(n).cloned() {
                    app.model.apply_preset(&file);
                }
                app.after_model_update(cx);
                cx.notify();
                self.next();
            }
            Step::Pane(pane) => {
                if app.model.pane() != pane {
                    app.toggle_pane(pane, cx);
                }
                cx.notify();
                self.next();
            }
            Step::StockMenu(open) => {
                if open {
                    app.model.set_previews(false);
                    app.open_stock_menu(false, false, gpui::point(gpui::px(320.0), gpui::px(120.0)), cx);
                } else {
                    app.close_menu();
                    app.model.set_previews(true);
                }
                app.after_model_update(cx);
                cx.notify();
                self.next();
            }
            Step::MenuBar(open) => {
                app.menu_bar = open.and_then(|(title, sub)| {
                    let menu = cx.get_menus()?.iter().position(|m| crate::menu_bar::plain(m.name.as_ref()).0 == title)?;
                    Some(crate::menu_bar::Open { menu, sub, hot: sub, ..crate::menu_bar::Open::mouse(menu) })
                });
                cx.notify();
                self.next();
            }
            Step::Pointer(what, x, y) => {
                let rect = app.canvas.last_image_rect;
                let position = gpui::point(gpui::px((rect.x + x * rect.width) as f32), gpui::px((rect.y + y * rect.height) as f32));
                send(window, cx, vec![pointer(what, position)]);
                self.next();
            }
            Step::AltScroll(dy) => {
                let rect = app.canvas.last_image_rect;
                let position = gpui::point(gpui::px(rect.mid_x() as f32), gpui::px(rect.mid_y() as f32));
                let modifiers = gpui::Modifiers { alt: true, ..Default::default() };
                let delta = gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(dy)));
                send(window, cx, vec![gpui::PlatformInput::Scroll(gpui::ScrollEvent { position, delta, modifiers, ..Default::default() })]);
                self.next();
            }
            Step::Press(key) | Step::Down(key) | Step::Up(key) => {
                if let Ok(keystroke) = gpui::Keystroke::parse(key) {
                    let keystroke = keystroke.with_simulated_ime();
                    let mut events = vec![];
                    if !matches!(step, Step::Up(_)) {
                        events.push(gpui::PlatformInput::KeyDown(gpui::KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false }));
                    }
                    if !matches!(step, Step::Down(_)) {
                        events.push(gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }));
                    }
                    send(window, cx, events);
                }
                self.next();
            }
            Step::Repairs(when) => {
                let (model, pane) = (&app.model, app.model.pane());
                let repairs: Vec<String> = model
                    .repairs()
                    .iter()
                    .map(|r| format!("{}p at {:.4},{:.4} r{:.5} from {:+.4},{:+.4}", r.points.len(), r.middle().x, r.middle().y, r.radius, r.source[0], r.source[1]))
                    .collect();
                self.notes.push(format!("{when}: {pane:?}, selected {:?}, brush {:.5}, {repairs:?}", model.selected_repair(), model.brush_radius()));
                self.next();
            }
            Step::Burn(when) => {
                let model = &app.model;
                let adjustments: Vec<String> = model
                    .adjustments()
                    .iter()
                    .map(|a| {
                        let strokes = match &a.shape {
                            negs_app::dodge_burn::Shape::Brush { strokes } => format!(" {} strokes ({} rubbing out)", strokes.len(), strokes.iter().filter(|s| s.erase).count()),
                            _ => String::new(),
                        };
                        format!(
                            "{} {}{}{strokes}{}",
                            a.label(),
                            a.tool().word(),
                            if a.edges { " edges" } else { "" },
                            if a.on { "" } else { " off" }
                        )
                    })
                    .collect();
                self.notes.push(format!(
                    "{when}: {:?} {:?}, selected {:?}, {} {:?}, brush {:.4} soft {:.2}, mask {}, {adjustments:?}",
                    model.pane(),
                    model.retouch_tab(),
                    model.selected_adjustment(),
                    if model.burns() { "burn" } else { "dodge" },
                    model.burn_tool(),
                    model.burn_radius(),
                    model.brush_softness(),
                    model.shows_mask(),
                ));
                self.next();
            }
            Step::BurnShape(tool) => {
                app.model.choose_burn_tool(tool);
                app.after_model_update(cx);
                self.next();
            }
            Step::BurnEdges(on) => {
                app.model.set_burn_edges(on);
                app.after_model_update(cx);
                self.next();
            }
            Step::Negative => {
                app.model.choose_negative();
                app.after_model_update(cx);
                self.next();
            }
            Step::HoldOriginal(held) => {
                app.set_hold_original(held, cx);
                self.next();
            }
            Step::Write => self.write(app, cx),
        }
    }

    fn write(&mut self, app: &mut NegsApp, cx: &mut Context<NegsApp>) {
        if let Some(theme) = self.theme_before.take() {
            app.theme = crate::theme_gpui::GpuiTheme::from_name(theme);
        }
        self.count(None);
        let refresh = 1000.0 / 60.0;
        let mut phases = serde_json::Map::new();
        for (phase, values) in &self.intervals {
            let over = values.iter().filter(|v| **v > refresh * 1.5).count();
            let mut v = values.clone();
            let mut b = self.builds.get(phase).cloned().unwrap_or_default();
            phases.insert(
                phase.to_string(),
                serde_json::json!({
                    "frames": v.len(),
                    "interval_ms": summary(&mut v),
                    "render_ms": summary(&mut b),
                    "over_25ms": over,
                    "fps": if values.is_empty() { 0.0 } else { 1000.0 * values.len() as f64 / values.iter().sum::<f64>() },
                }),
            );
        }
        for (phase, (secs, cpu, syncs)) in &self.windows {
            let mut wall: Vec<f64> = syncs.iter().map(|s| s.wall * 1000.0).collect();
            let mut on_cpu: Vec<f64> = syncs.iter().map(|s| s.cpu * 1000.0).collect();
            let counted = serde_json::json!({
                "seconds": secs,
                "ui_cpu_percent": cpu.map(|c| 100.0 * c / secs.max(1e-9)),
                "syncs": syncs.len(),
                "syncs_per_s": syncs.len() as f64 / secs.max(1e-9),
                "sync_ms": summary(&mut wall),
                "sync_cpu_ms": summary(&mut on_cpu),
            });
            let entry = phases.entry(phase.to_string()).or_insert_with(|| serde_json::json!({}));
            if let (Some(entry), serde_json::Value::Object(counted)) = (entry.as_object_mut(), counted) {
                entry.extend(counted);
            }
        }
        for (phase, b) in &self.blanks {
            let counted = serde_json::json!({
                "grid_frames": b.frames,
                "blank_frames": b.blank_frames,
                "blank_cells_percent": 100.0 * b.blank_cells as f64 / b.cells.max(1) as f64,
                "small_cells_percent": 100.0 * b.small_cells as f64 / b.cells.max(1) as f64,
                "cells_on_screen": b.cells as f64 / b.frames as f64,
                "most_blank": b.most,
                "lost": b.lost,
            });
            let entry = phases.entry(phase.to_string()).or_insert_with(|| serde_json::json!({}));
            if let (Some(entry), serde_json::Value::Object(counted)) = (entry.as_object_mut(), counted) {
                entry.extend(counted);
            }
        }
        let report = serde_json::json!({
            "os": std::env::consts::OS,
            "tour": std::env::var("NEGS_BENCH_TOUR").unwrap_or_default(),
            "version": env!("CARGO_PKG_VERSION"),
            "thumbs_outstanding": app.thumbs.outstanding(),
            "cores": crate::thumbs::machine::cores(),
            "load_average": [self.load_before, load_average()],
            "photographs": app.strip.cells.len(),
            "grid_viewport_and_strip_width": [app.grid.viewport(), app.strip.visible_width()],
            "scale": f64::from(app.canvas.scale_factor),
            "thumbs": {"read": app.thumbs.stats.read, "developed": app.thumbs.stats.developed, "filed": app.thumbs.stats.filed, "dropped_stale": app.thumbs.stats.dropped_stale},
            "mark_sprites_made": app.sprites.made,
            "notes": self.notes,
            "phases": phases,
        });
        let _ = std::fs::write(&self.out, serde_json::to_string_pretty(&report).unwrap_or_default());
        self.at = self.steps.len();
        app.shutdown_cleanly();
        cx.quit();
    }
}

fn summary(values: &mut [f64]) -> serde_json::Value {
    values.sort_by(f64::total_cmp);
    let at = |q: f64| values.get(((values.len() as f64 - 1.0) * q).round() as usize).copied().unwrap_or(0.0);
    serde_json::json!({"median": at(0.5), "p95": at(0.95), "p99": at(0.99), "max": at(1.0)})
}

/// Where the grid is scrolled `t` seconds in: four flings down, four back
/// up, each from 8000 DIP/s easing off as a touchpad's inertia does.
fn flung(t: f64, max: f64) -> f64 {
    const FLING: f64 = 0.75;
    let tau = 0.35;
    let distance = |dt: f64| 8000.0 * tau * (1.0 - (-dt / tau).exp());
    let mut y: f64 = 0.0;
    let mut start = 0.0;
    for fling in 0..8 {
        let dt = (t - start).clamp(0.0, FLING);
        let d = distance(dt);
        let next = if fling < 4 { (y + d).min(max) } else { (y - d).max(0.0) };
        if t < start + FLING {
            return next;
        }
        y = if fling < 4 { (y + distance(FLING)).min(max) } else { (y - distance(FLING)).max(0.0) };
        start += FLING;
    }
    y
}

/// Stars, picks, rejects on a few photographs of the (scratch!) folder.
fn mark(app: &mut NegsApp) {
    let items = app.model.shown_items();
    let in_grid = app.model.shelf.in_grid;
    app.model.shelf.in_grid = true;
    let marks: [(usize, &[LibraryKey]); 7] = [
        (0, &[LibraryKey::Rate(3)]),
        (1, &[LibraryKey::Pick]),
        (2, &[LibraryKey::Reject]),
        (3, &[LibraryKey::Rate(5), LibraryKey::Pick]),
        (5, &[LibraryKey::Rate(2)]),
        (6, &[LibraryKey::Rate(4), LibraryKey::Pick]),
        (7, &[LibraryKey::Reject]),
    ];
    let advance = app.model.prefs.library.advance_after_rating;
    app.model.prefs.library.advance_after_rating = false;
    for (index, keys) in marks {
        let Some(item) = items.get(index) else { continue };
        app.model.shelf.selection.select(item);
        for key in keys {
            app.model.library_key(*key);
        }
    }
    app.model.prefs.library.advance_after_rating = advance;
    app.model.shelf.in_grid = in_grid;
    if let Some(open) = app.model.library_item() {
        app.model.shelf.selection.select(&open);
    }
    app.model.dirty |= dirty::STRIP | dirty::CHROME;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flings_go_down_then_back_up_within_the_sheet() {
        let max = 5000.0;
        assert_eq!(flung(0.0, max), 0.0);
        let mut last = 0.0;
        for i in 1..=30 {
            let y = flung(i as f64 * 0.1, max);
            assert!((0.0..=max).contains(&y));
            if i as f64 * 0.1 < 3.0 {
                assert!(y >= last - 1e-9, "down: {y} after {last}");
            }
            last = y;
        }
        assert_eq!(flung(1.6, max), max, "reaches the end");
        assert!(flung(6.0, max) < 1.0, "and comes back up");
    }
}
