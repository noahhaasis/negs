//! Negs — cross-platform GPUI desktop application.
//!
//! Phase 2 + 3a: GPUI shell, Newsreader typography, 6 themes, `Host` bridge to
//! `negs_app::model::Model`, exact-fit Lanczos + monitor ICC / macOS Display P3
//! photo canvas, vector `negs-marks` overlay, native Open/Save dialogs,
//! drag-and-drop, keyboard shortcuts, `NEGS_STARTUP_REPORT` instrumentation,
//! custom darkroom widgets, and the complete Prep / Lab / Output Inspector.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod alert;
mod bench;
mod canvas;
mod color_display;
mod batch_view;
mod compare_view;
mod export_card;
mod crop_view;
mod facts;
mod dust;
mod focus;
mod drag;
mod folders;
mod grid;
mod guides;
mod host_gpui;
mod inspector;
mod library_menu;
mod library_view;
mod loupe;
mod import_card;
#[cfg(target_os = "macos")]
mod mac_defaults;
mod marks_gpui;
mod marks_raster;
mod motion;
mod pinch;
mod place;
mod plugin_inspector;
mod gpui_os;
mod preset_sheet_view;
mod presets;
mod print;
mod rail;
mod retouch_view;
mod sampler_view;
mod dodge_burn_view;
mod menu_bar;
mod menu_state;
mod settings_window;
mod sheet;
mod status;
mod strip;
mod theme_gpui;
mod trace_ui;
mod updates;
mod welcome;
mod win;
#[cfg(target_os = "linux")]
mod wayland_cm;
mod thumbs;
mod tile_cache;
mod titlebar;
mod tooltip;
mod stock_cards;
mod lens_view;
mod tray;
mod widgets;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext, Context, FocusHandle, Focusable, IntoElement, KeyBinding,
    KeyDownEvent, Menu, MenuItem, MouseButton, MouseMoveEvent, MouseUpEvent, PathPromptOptions,
    Pixels, Point, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, div,
    prelude::*, px, size,
};
use negs_app::host;
use negs_app::model::{LibraryKey, Model, Pane};
use negs_app::platform;
use negs_app::session::{Preferences, SessionStore};
use negs_app::theme::ThemeName;
use negs_library::{Flag, Version};

use crate::canvas::{CanvasState, render_canvas};
use crate::color_display::active_display_profile;
use negs_app::display_profile;

/// `NEGS_LOG_ICC=1`: what the canvas converts to, and why.
fn log_display_profile(profile: &color_display::DisplayColorProfile) {
    if std::env::var_os("NEGS_LOG_ICC").is_some() {
        eprintln!(
            "negs-icc: display_key={} label={:?} note={:?} active_transform={}",
            profile.display_key,
            profile.label,
            profile.note,
            profile.transform.is_some()
        );
    }
}
use crate::host_gpui::{GpuiHost, HostChannels};
use crate::inspector::{
    InspectorState, build_inspector_view, handle_root_mouse_move, handle_root_mouse_up,
    render_inspector_column,
};
use crate::export_card::ExportCard;
use crate::grid::GridState;
use crate::library_menu::MenuState;
use crate::marks_raster::MarkSprites;
use crate::presets::PresetsState;
use crate::strip::StripState;
use crate::thumbs::Thumbs;
use crate::status::render_status_bar;
use crate::theme_gpui::{GpuiTheme, initial_theme, next_theme, register_fonts, sync_window_appearance};
use crate::titlebar::render_titlebar;
use crate::tray::{TrayState, render_stock_list};
use crate::widgets::text_input::{InlineTextState, TextEditOp};

actions!(
    negs,
    [
        OpenPhoto,
        OpenFolder,
        SavePreview,
        ExportPhoto,
        ExportContactSheet,
        ExportLut,
        OpenSettings,
        AboutNegs,
        CopyEdits,
        CopyEditsChoosing,
        PasteEdits,
        PastePrevious,
        DuplicatePhoto,
        ResetEdits,
        TrashPhoto,
        TrashRejected,
        ToggleAdvance,
        ClearFilter,
        OrderByFolder,
        OrderByName,
        OrderByNameReversed,
        OrderOldestFirst,
        OrderNewestFirst,
        OrderHighestRated,
        OrderLowestRated,
        RaiseRating,
        LowerRating,
        OpenInLightroom,
        OpenInLightroomClassic,
        NewPreset,
        ImportPresets,
        PastePresetLink,
        ShowPresetsFolder,
        ToggleFullScreen,
        Recent0,
        Recent1,
        Recent2,
        Recent3,
        Recent4,
        Recent5,
        Recent6,
        Recent7,
        Recent8,
        Recent9,
        UndoAction,
        RedoAction,
        EditCut,
        EditCopy,
        EditPaste,
        EditDelete,
        EditSelectAll,
        DeselectAll,
        WindowMinimize,
        WindowZoom,
        ToggleOriginal,
        ToggleSplit,
        ToggleSample,
        ToggleZoomFit,
        ZoomIn,
        ZoomOut,
        ZoomFit,
        Rate0,
        Rate1,
        Rate2,
        Rate3,
        Rate4,
        Rate5,
        FlagPick,
        FlagReject,
        FlagUnflag,
        ToggleVersion,
        KeepRaw,
        KeepJpeg,
        KeepBoth,
        CycleTheme,
        ToggleInspector,
        ShowAdjustments,
        ShowPresets,
        ShowRetouch,
        HealTool,
        BurnTool,
        ToggleGrid,
        ToggleFolders,
        ToggleFilmstrip,
        ToggleCrop,
        RotatePhoto,
        RotateCounterclockwise,
        FindPhotos,
        FlipPhoto,
        ToggleImageOnly,
        ToggleCompare,
        ZoomActual,
        SheetTheme,
        SheetDarkroom,
        SheetBlack,
        SheetCharcoal,
        SheetGrey22,
        SheetMiddleGrey,
        SheetLightGrey,
        SheetPaper,
        GuideNone,
        GuideThirds,
        GuideGolden,
        GuideCentre,
        GuideDiagonals,
        GuideSquares,
        ThemeDarkroom,
        ThemeContactSheet,
        ThemeLightTable,
        ThemeDaylight,
        ThemePlain,
        ThemePlainDark,
        QuitApp,
        CheckForUpdates,
        ToggleAllControls,
    ]
);

/// Monotonic tick logger for `NEGS_STARTUP_REPORT` (matching `windows/src/ui/mod.rs`).
pub struct StartupReport {
    file: Option<std::fs::File>,
    seen: Vec<&'static str>,
    /// Ticks from the launch to `main` (`NEGS_LAUNCH_MONOTONIC_US`, Linux),
    /// added to every stamp so they count from the launch as the GTK app's
    /// do; 0 otherwise.
    launch_offset: i64,
}

impl StartupReport {
    fn new() -> Self {
        // Prime the monotonic clock epoch at process startup so all subsequent
        // timestamps measure elapsed time since main() entry.
        let _ = platform::monotonic_ticks();
        let file = std::env::var_os("NEGS_STARTUP_REPORT").and_then(|p| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .ok()
        });
        let mut report = Self {
            file,
            seen: Vec::new(),
            launch_offset: launch_offset_ticks(),
        };
        if report.launch_offset > 0 {
            report.stamp("main_entered");
        }
        report
    }

    pub fn stamp(&mut self, name: &'static str) {
        if self.seen.contains(&name) {
            return;
        }
        self.seen.push(name);
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{name} {}", platform::monotonic_ticks() + self.launch_offset);
            let _ = f.flush();
        }
    }
}

/// How long ago (in `platform` ticks) a harness started Negs: it passes
/// `CLOCK_MONOTONIC` in µs at the `exec` as `NEGS_LAUNCH_MONOTONIC_US`.
#[cfg(target_os = "linux")]
fn launch_offset_ticks() -> i64 {
    let Some(launch) = std::env::var("NEGS_LAUNCH_MONOTONIC_US").ok().and_then(|v| v.parse::<i64>().ok()) else { return 0 };
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid timespec out-pointer.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) } != 0 {
        return 0;
    }
    let now_us = now.tv_sec as i64 * 1_000_000 + now.tv_nsec as i64 / 1000;
    let since = (now_us - launch).max(0);
    // Ticks count from `platform`'s epoch, which `new` has just set.
    since * (platform::ticks_per_second() / 1_000_000) - platform::monotonic_ticks()
}

#[cfg(not(target_os = "linux"))]
fn launch_offset_ticks() -> i64 {
    0
}

/// Root GPUI view owning the pure-Rust `Model`, canvas state, inspector state,
/// active theme, and host handle.
pub struct NegsApp {
    pub model: Model,
    pub host: Arc<GpuiHost>,
    pub theme: GpuiTheme,
    /// Resizable inspector column width (`390..=490 DIP`, `L6`).
    pub inspector_width: f32,
    /// Active drag on the inspector's left splitter: `(start_x, start_width)`.
    pub inspector_resize: Option<(f32, f32)>,
    /// Last synced macOS `NSAppearance` dark flag so we only call AppKit on change.
    last_appearance_dark: Option<bool>,
    pub canvas: CanvasState,
    pub inspector: InspectorState,
    pub presets: PresetsState,
    pub preset_sheet: preset_sheet_view::PresetSheetUi,
    pub tray: TrayState,
    pub lens_view: lens_view::LensView,
    /// The strip's and grid's thumbnails, their frames, and the marks' sprites.
    pub thumbs: Thumbs,
    pub strip: StripState,
    pub grid: GridState,
    library_view: library_view::LibraryView,
    pub folders: folders::FoldersState,
    pub drag: drag::DragState,
    pub sprites: MarkSprites,
    /// The camera's facts, for the caption.
    pub facts: facts::Facts,
    /// The crop panel's fields, and the angle slider's track.
    pub crop_panel: crop_view::CropPanel,
    pub crop_panel_track: (f32, f32),
    /// Compare's pictures, frames and words.
    pub compare: compare_view::CompareView,
    pub export_card: Option<export_card::ExportCard>,
    /// A one-second tick runs while an export or a batch does (its seconds, its rule).
    ticking: bool,
    pub menu_bar: Option<menu_bar::Open>,
    /// Alt held on its own (the menu bar's access keys show, off the Mac).
    pub alt: menu_bar::AltState,
    /// The window's place, written to the preferences on quitting.
    window_place: Option<(gpui::WindowBounds, f32)>,
    /// An export or batch was running at the last frame (to flash the taskbar when it ends).
    was_exporting: bool,
    updates_scheduled: bool,
    /// Offer to resume an unfinished batch once the window can ask.
    resume_offer: bool,
    /// The Lightroom kinds File lists.
    menu_lightroom: Vec<negs_app::lightroom::Kind>,
    menu_recent: Vec<PathBuf>,
    menu_library: bool,
    pub settings_window: Option<gpui::WindowHandle<settings_window::SettingsView>>,
    /// The library's context or filter menu, when open.
    pub menu: Option<MenuState>,
    /// The alert sheet and the alerts waiting (L40).
    pub alerts: alert::Alerts,
    /// The first-run welcome card, while it shows (ticket 56).
    pub welcome: Option<welcome::Welcome>,
    /// The editing window: an alert asked from Settings brings it forward.
    pub main_window: gpui::AnyWindowHandle,
    /// Status-bar `Original ⌄` upward mode/reference menu (`L27`).
    pub original_menu_open: bool,
    /// The key holding the original in Original ⌄'s Hold (`\`, or O off
    /// the Mac), let go by its key up.
    original_key: Option<String>,
    /// Retouch's brush, on the photograph and in its pane.
    pub retouch: retouch_view::RetouchState,
    /// Colour sampler tool state (active toggle, menu, up to 4 pins, hover).
    pub sampler: sampler_view::SamplerState,
    /// Dodge & Burn's tool, on the photograph and in its pane.
    pub dodge_burn: dodge_burn_view::DodgeBurnState,
    /// `NEGS_FRAME_BENCH`: the app driving itself and timing its frames.
    bench: Option<bench::Bench>,
    pub startup: StartupReport,
    focus_handle: FocusHandle,
    last_zoom_command: u64,
    last_source: Option<PathBuf>,
    last_window_title: String,
    shut_down: bool,
}

impl Focusable for NegsApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl NegsApp {
    fn new(
        host: Arc<GpuiHost>,
        channels: HostChannels,
        cli_path: Option<PathBuf>,
        startup: StartupReport,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = Preferences::load();
        let initial_scope_height = prefs.scope_height;
        let initial_inspector_width = (prefs.inspector_width as f32)
            .clamp(inspector::INSPECTOR_MIN_WIDTH, inspector::INSPECTOR_MAX_WIDTH);
        let theme_name =
            initial_theme((!prefs.app_theme.is_empty()).then_some(prefs.app_theme.as_str()));
        let theme = GpuiTheme::from_name(theme_name);
        sync_window_appearance(window, theme.tokens.dark);
        let focus_handle = cx.focus_handle();

        // Record native HWND on Windows so `negs_app::icc` & `platform` know the owner window.
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(handle) = HasWindowHandle::window_handle(window) {
                if let RawWindowHandle::Win32(win) = handle.as_raw() {
                    host.set_owner_hwnd(win.hwnd.get());
                }
            }
        }

        let display_profile = active_display_profile(window, cx, &display_profile::Choice::from_pref(&prefs.display_profile));
        log_display_profile(&display_profile);
        let mut thumbs = Thumbs::default();
        thumbs.set_display(display_profile.transform.clone());
        let mut model = Model::new(prefs);
        // The film and paper are cards over the inspector's tabs, the
        // scanner has its own tab, and the lists open beside them.
        model.scan_tab = true;
        model.set_preview_color(display_profile.transform.clone());
        model.launch();

        let library_view = library_view::LibraryView::new(cli_path.is_none(), &model.prefs, cx.focus_handle());
        if let Some(path) = cli_path {
            if path.is_dir() {
                model.open_folder(&path);
            } else {
                model.open(&path);
            }
        } else if library_view.resume.is_none() {
            model.expect_restoration();
            std::thread::spawn(move || {
                let loaded = SessionStore::default().load();
                host::post(move |m| m.restoration_loaded(loaded));
            });
        }

        // Focus changes and the folder watcher share a single reader.
        cx.background_executor().spawn(async move {
            while let Ok(scan) = channels.scans.recv().await {
                scan();
            }
        }).detach();

        // Spawn foreground task draining `Host::post` model callbacks.
        let task_rx = channels.tasks;
        cx.spawn(async move |this, cx| {
            while let Ok(first) = task_rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = task_rx.try_recv() {
                    batch.push(more);
                }
                let updated = this.update(cx, |app, cx| {
                    for task in batch {
                        task(&mut app.model);
                    }
                    app.after_model_update(cx);
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        // Spawn foreground task driving `Host::after` UI-thread timers.
        let timer_rx = channels.timers;
        cx.spawn(async move |this, cx| {
            while let Ok(due) = timer_rx.recv().await {
                let this_weak = this.clone();
                let wait = due.saturating_duration_since(Instant::now());
                let timer = cx.background_executor().timer(wait);
                cx.spawn(async move |cx| {
                    timer.await;
                    let _ = this_weak.update(cx, |app, cx| {
                        if GpuiHost::run_due_timers(&mut app.model) > 0 {
                            app.after_model_update(cx);
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        })
        .detach();

        // Package smoke tests (`linux/appimage/smoke.sh`, `linux/flatpak/verify.sh`):
        // start, then quit as the menu would.
        if let Some(ms) = std::env::var("NEGS_QUIT_AFTER_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(ms)).await;
                let _ = this.update_in(cx, |this, window, cx| this.request_quit(window, cx));
            })
            .detach();
        }

        // Observe window moves/resizes to refresh active monitor ICC profile automatically.
        cx.observe_window_bounds(window, |this, window, cx| {
            this.window_place = Some((window.window_bounds(), window.scale_factor()));
            this.refresh_display_profile(window, cx);
            cx.notify();
        })
        .detach();

        // Back from another app: the folder as it left it, and Lightroom
        // installed meanwhile or photos added there (`WM_ACTIVATEAPP`).
        cx.observe_window_activation(window, |this, window, cx| {
            // A menu closes when the window goes to the back, as the Mac's.
            if !window.is_window_active() && this.close_menu() {
                cx.notify();
            }
            menu_bar::window_changed(this, window.is_window_active());
            // A key let go in another window never comes back: held keys end.
            if !window.is_window_active() {
                if this.original_key.take().is_some() {
                    this.set_hold_original(false, cx);
                }
                if this.canvas.upside_down {
                    this.canvas.upside_down = false;
                    cx.notify();
                }
                this.retouch.space = false;
                this.sampler.space = false;
            }
            // A profile chosen in the system's settings meanwhile.
            if window.is_window_active() {
                this.recheck_display_profile(window, cx);
            }
            if window.is_window_active() && (this.model.first_render_shown || this.grid.covers()) {
                folders::refresh(this);
                this.model.library_refresh();
                if this.model.lightroom_detected() {
                    this.model.refresh_lightroom(Duration::ZERO);
                }
                this.after_model_update(cx);
            }
            cx.notify();
        })
        .detach();

        let inspector = InspectorState::new(initial_scope_height, cx);
        let presets = PresetsState::new(cx);
        let tray = TrayState::new(cx);
        let lens_view = lens_view::LensView::new(cx);
        let appearance_dark = theme.tokens.dark;
        let mut app = Self {
            model,
            host,
            theme,
            inspector_width: initial_inspector_width,
            inspector_resize: None,
            last_appearance_dark: Some(appearance_dark),
            canvas: CanvasState::with_display_profile(display_profile),
            inspector,
            presets,
            preset_sheet: Default::default(),
            tray,
            lens_view,
            thumbs,
            strip: StripState::default(),
            grid: GridState::default(),
            library_view,
            folders: folders::FoldersState::new(cx),
            drag: Default::default(),
            sprites: MarkSprites::default(),
            facts: facts::Facts::default(),
            crop_panel: crop_view::CropPanel::new(cx),
            crop_panel_track: (0.0, 1.0),
            compare: compare_view::CompareView::default(),
            export_card: None,
            ticking: false,
            settings_window: None,
            menu_bar: None,
            alt: menu_bar::AltState::default(),
            window_place: None,
            was_exporting: false,
            updates_scheduled: false,
            resume_offer: false,
            menu_lightroom: Vec::new(),
            menu_recent: Vec::new(),
            menu_library: true,
            menu: None,
            alerts: alert::Alerts::default(),
            welcome: None,
            main_window: window.window_handle(),
            original_menu_open: false,
            original_key: None,
            retouch: Default::default(),
            sampler: Default::default(),
            dodge_burn: Default::default(),
            bench: bench::Bench::from_env(),
            startup,
            focus_handle,
            last_zoom_command: 0,
            last_source: None,
            last_window_title: String::new(),
            shut_down: false,
        };
        app.startup.stamp("gpu_ready");
        app.window_place = Some((window.window_bounds(), window.scale_factor()));
        // Logging off or shutting down: the edits and the session saved, nothing asked.
        let weak = cx.entity().downgrade();
        let mut async_cx = cx.to_async();
        let handed_over = win::watch_main_window(window, Box::new(move || {
            let _ = weak.update(&mut async_cx, |app, _| app.shutdown_cleanly());
        }));
        // A photograph opened from Explorer (a file manager, a second
        // `negs` on Linux) while Negs runs (win.rs).
        if let Some(paths) = handed_over {
            cx.spawn_in(window, async move |this, cx| {
                while let Ok(path) = paths.recv().await {
                    let _ = this.update_in(cx, |app, window, cx| {
                        if path.exists() {
                            app.open_dropped_paths(&[path], cx);
                        }
                        // Windows' forward_to_running brings it forward itself.
                        if cfg!(not(windows)) {
                            window.activate_window();
                        }
                    });
                }
            })
            .detach();
        }
        // A photograph Finder opens with Negs (Open With, a drop on the Dock
        // icon), at launch or while it runs.
        #[cfg(target_os = "macos")]
        {
            let paths = finder_opens().1.clone();
            cx.spawn(async move |this, cx| {
                while let Ok(path) = paths.recv().await {
                    let _ = this.update(cx, |app, cx| {
                        if path.exists() {
                            app.open_dropped_paths(&[path], cx);
                        }
                    });
                }
            })
            .detach();
        }
        // Quitting from outside the window (the Dock, logging out, Sparkle
        // relaunching to install an update) saves as the menu's Quit does.
        cx.on_app_quit(|app, _| {
            app.shutdown_cleanly();
            async {}
        })
        .detach();
        // WinSparkle asks to quit to install an update.
        if let Some(requests) = updates::quit_requests() {
            cx.spawn(async move |this, cx| {
                while requests.recv().await.is_ok() {
                    let _ = this.update(cx, |app, cx| {
                        app.shutdown_cleanly();
                        cx.quit();
                    });
                }
            })
            .detach();
        }
        // Before any alert: those asked meanwhile wait until it closes.
        welcome::open_at_launch(&mut app, cx);
        app.after_model_update(cx);
        app
    }

    pub fn stamp_startup(&mut self, name: &'static str) {
        self.startup.stamp(name);
    }

    /// The canvas asks on every paint: only a move to another display reads
    /// the profile again (reading and building its transform took most of
    /// each frame).
    pub fn refresh_display_profile(&mut self, window: &Window, cx: &App) {
        if color_display::display_key(window, cx) != self.canvas.display_profile.display_key {
            self.recheck_display_profile(window, cx);
        }
    }

    /// Re-queries the window's active display ICC profile and invalidates cached textures on change.
    pub fn recheck_display_profile(&mut self, window: &Window, cx: &App) {
        let next = active_display_profile(window, cx, &display_profile::Choice::from_pref(&self.model.prefs.display_profile));
        let transform_changed = !negs_app::icc::same_optional(
            self.canvas.display_profile.transform.as_deref(),
            next.transform.as_deref(),
        );
        let meta_changed = next.display_key != self.canvas.display_profile.display_key
            || next.label != self.canvas.display_profile.label
            || next.note != self.canvas.display_profile.note;
        if transform_changed || meta_changed {
            log_display_profile(&next);
            self.canvas.display_profile = next.clone();
        }
        if transform_changed {
            self.canvas.invalidate_images();
            self.compare.display_changed();
            self.presets.tile_cache.invalidate();
            self.tray.tile_cache.invalidate();
            self.thumbs.set_display(next.transform.clone());
            self.model.set_preview_color(next.transform);
        }
    }

    pub fn after_model_update(&mut self, cx: &mut Context<Self>) {
        library_view::sync(self, cx);
        self.model.ensure_edge_mask();
        self.keep_ticking(cx);
        // File's Lightroom items follow what's installed.
        // File's Lightroom items and Open Recent follow the model.
        let kinds = self.model.lightroom_kinds();
        let library = self.model.prefs.use_library;
        if kinds != self.menu_lightroom || self.model.prefs.recent_files != self.menu_recent || library != self.menu_library {
            cx.set_menus(menus(&kinds, &self.model.prefs.recent_files, library));
            self.menu_library = library;
            self.menu_lightroom = kinds;
            self.menu_recent = self.model.prefs.recent_files.clone();
        }
        if self.model.zoom_command != self.last_zoom_command {
            self.last_zoom_command = self.model.zoom_command;
            if self.model.fit_image {
                self.canvas.reset_fit();
            } else {
                self.canvas.set_actual_size();
            }
        }
        if self.model.source != self.last_source {
            self.last_source = self.model.source.clone();
            self.canvas.before_after = false;
            self.canvas.split_mode = false;
            self.canvas.reset_fit();
            self.canvas.invalidate_images();
            self.inspector.close_popovers();
            self.inspector.editing_slider = None;
            self.sampler.clear_for_photo(self.model.source.is_some());
        }
        // Cropping and closing the photograph end Image Only and upside down.
        if self.model.cropping() || self.model.source.is_none() {
            self.canvas.image_only = false;
            self.canvas.upside_down = false;
            self.sampler.deactivate();
        }
        if self.model.render_failed || self.model.comparison().is_some() {
            self.sampler.deactivate();
        }
        if !self.model.cropping() {
            self.canvas.crop_drag = None;
        }
        // Keep Original loaded whenever Before/After or Split mode is active.
        if (self.canvas.before_after || self.canvas.split_mode)
            && self.model.can_show_original()
            && !self.model.holding_original
        {
            self.model.hold_original(true);
        }

        // Tell the engine whether Print Curves' tone graph is currently visible.
        let tone_graph_visible = !self.grid.covers()
            && self.model.inspector_visible
            && self.model.pane() == Pane::Adjustments
            && build_inspector_view(&self.model).tone_graph;
        self.model.show_tone_graph(tone_graph_visible);
        let _ = self.model.pump_previews();

        // The first developed picture is up (or the camera's, without a film):
        // the strip's thumbnails (which waited, so as not to slow it) may
        // develop now.
        if (self.model.image.is_some() || self.model.shows_camera_picture()) && !self.model.first_render_shown {
            self.model.first_render_shown = true;
            self.model.dirty |= negs_app::model::dirty::STRIP;
            self.startup.stamp("first_image_scene");
            // Which Lightroom is installed, off the launch path (ticket 48).
            self.model.refresh_lightroom(Duration::from_secs(2));
            // A batch the last session didn't finish: offered at the next frame.
            self.resume_offer = true;
        }
        // The updater, 3 s after the first render (or once the empty editor is
        // ready / startup fails), never during startup.
        let updater_settled = (self.model.ready
            && (self.model.source.is_none() || self.model.first_render_shown || self.model.render_failed))
            || self.model.error.is_some();
        if !self.updates_scheduled && updater_settled {
            self.updates_scheduled = true;
            let automatic = self.model.prefs.check_for_updates;
            cx.spawn(async move |_, cx| {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                if updates::configured() {
                    updates::start(automatic);
                }
            })
            .detach();
        }
        // A downloaded update waits for an export or a save.
        updates::set_busy(self.app_data_busy());

        // Thumbnails that arrived; the strip and grid follow the model.
        // No single-folder guard on thumbnail arrivals in a multi-folder library.
        let folder = self.model.shelf.library.as_ref().and_then(|l| l.folder()).map(std::path::Path::to_path_buf);
        self.thumbs.set_folder(folder);
        let arrived = self.thumbs.drain();
        let dirty_bits = self.model.dirty;
        let strip_dirty = (dirty_bits & negs_app::model::dirty::STRIP) != 0;
        if strip_dirty {
            self.strip.list_dirty = true;
            self.grid.list_dirty = true;
            self.thumbs.reset_pump();
        }
        let covered = self.grid.covers();
        loupe::sync(self, cx);
        let strip_active = strip::shown(self) && !covered;
        let strip_needs_list = strip_active && (self.strip.list_dirty || self.strip.needs_scan(&self.model));
        let strip_needs_layout = strip_active && self.strip.ratio_synced != self.thumbs.ratio_revision;
        let strip_needs_request = strip_active && self.strip.request_synced != self.thumbs.request_revision;

        let grid_active = self.grid.shown;
        let grid_needs_list = grid_active && (self.grid.list_dirty || self.model.shelf.library.is_none());
        let grid_needs_layout = grid_active && self.grid.ratio_synced != self.thumbs.ratio_revision;
        let grid_needs_request = grid_active && self.grid.request_synced != self.thumbs.request_revision;

        let needs_sync = strip_needs_list
            || strip_needs_layout
            || strip_needs_request
            || grid_needs_list
            || grid_needs_layout
            || grid_needs_request;

        if needs_sync {
            let synced = Instant::now();
            let cpu = bench::counting().then(bench::thread_cpu).flatten();
            if strip_needs_list {
                strip::sync(self);
            } else if strip_needs_layout {
                strip::relayout_and_request(self);
            } else if strip_needs_request {
                strip::request_now(self);
            }
            if grid_needs_list {
                grid::sync(self);
            } else if grid_needs_layout {
                grid::relayout_and_request(self);
            } else if grid_needs_request {
                grid::request_now(self);
            }
            if let Some(cpu) = cpu {
                bench::note_sync(synced.elapsed().as_secs_f64(), bench::thread_cpu().map_or(0.0, |now| now - cpu));
            }
            if trace_ui::on() {
                trace_ui::record("sync", synced);
            }
        } else if arrived.pump_freed || dirty_bits != 0 {
            if grid_active {
                grid::pump_now(self);
            } else if strip_active {
                strip::pump_now(self);
            }
        }

        self.model.dirty = 0;
    }

    /// Returns `(photo_filename, rating 0..=5, flag)` for the open photograph.
    pub fn current_marks(&self) -> (String, u8, Option<Flag>) {
        let name = self
            .model
            .source
            .as_deref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(item) = self.model.library_item() else {
            return (name, 0, None);
        };
        let Some(library) = self.model.shelf.library.as_ref() else {
            return (name, 0, None);
        };
        let summary = library.summary(&item);
        (name, summary.rating, summary.flag)
    }

    /// Settings › Look › Viewer › Display profile. The main window's
    /// `recheck_display_profile` applies it.
    pub fn choose_display_profile(&mut self, choice: display_profile::Choice) {
        self.model.prefs.display_profile = choice.pref();
        self.model.prefs.save();
    }

    /// View › Viewer Sheet: the sheet behind the photograph, remembered.
    pub fn choose_sheet(&mut self, sheet: sheet::ViewerSheet, cx: &mut Context<Self>) {
        self.model.prefs.viewer_sheet = sheet.key().into();
        self.model.prefs.save();
        self.model.dirty |= negs_app::model::dirty::CANVAS;
        cx.notify();
    }

    /// View › Guides: the lines over the photograph, remembered.
    pub fn choose_guide(&mut self, guide: guides::Guide, cx: &mut Context<Self>) {
        self.model.prefs.guides = guide.key().into();
        self.model.prefs.save();
        self.model.dirty |= negs_app::model::dirty::CANVAS;
        cx.notify();
    }

    pub fn set_theme(&mut self, name: ThemeName, cx: &mut Context<Self>) {
        self.theme = GpuiTheme::from_name(name);
        self.model.prefs.app_theme = name.key().to_string();
        self.model.prefs.save();
        cx.notify();
    }

    pub fn cycle_theme(&mut self, cx: &mut Context<Self>) {
        let next = next_theme(self.theme.name);
        self.set_theme(next, cx);
    }

    pub fn toggle_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector.close_popovers();
        self.close_menu();
        self.model.toggle_inspector();
        self.after_model_update(cx);
        cx.notify();
    }

    pub fn toggle_pane(&mut self, pane: Pane, cx: &mut Context<Self>) {
        self.inspector.close_popovers();
        self.close_menu();
        self.model.toggle_pane(pane);
        self.after_model_update(cx);
        cx.notify();
    }

    /// H: the healing brush in the hand, or put down again; B the same for
    /// dodging and burning. One of them in hand, the other's key swaps.
    fn retouch_tool(&mut self, tab: negs_app::model::retouch::RetouchTab, cx: &mut Context<Self>) {
        if !self.model.can_heal() || self.model.state.undeveloped || self.model.cropping() || self.grid.covers() {
            return;
        }
        let held = retouch_view::in_hand(self) && self.model.retouch_tab() == tab;
        if !held {
            self.sampler.deactivate();
        }
        self.canvas.image_only = false;
        self.model.show_retouch_tab(tab);
        inspector::show_pane(self, if held { Pane::Adjustments } else { Pane::Retouch }, cx);
    }

    pub fn set_hold_original(&mut self, held: bool, cx: &mut Context<Self>) {
        if held && !self.model.can_show_original() {
            return;
        }
        if self.canvas.before_after == held && !self.canvas.split_mode {
            return;
        }
        self.canvas.split_mode = false;
        self.canvas.before_after = held;
        // With the brush in hand, the key shows the photograph unhealed; the
        // status bar's word is still the original.
        if !held {
            self.model.hold_without_retouching(false);
            self.model.hold_original(false);
        } else if self.original_key.is_none() || !retouch_view::hold_before(self) {
            self.model.hold_original(true);
        }
        self.after_model_update(cx);
        cx.notify();
    }

    pub fn set_zoom_fit(&mut self, fit: bool, cx: &mut Context<Self>) {
        if self.model.source.is_none() || self.model.cropping() {
            return;
        }
        if self.model.comparison().is_some() {
            self.model.zoom(fit);
            self.after_model_update(cx);
            cx.notify();
            return;
        }
        if fit {
            self.canvas.reset_fit();
            self.model.fit_image = true;
        } else {
            self.canvas.set_actual_size();
            self.model.fit_image = false;
        }
        cx.notify();
    }

    /// Where Select All and Deselect All pick photographs: the grid, and on
    /// the Mac also the strip while it shows (`EditorWindowController.selecting`).
    pub fn selecting(&self) -> bool {
        self.grid.covers()
            || (cfg!(target_os = "macos") && self.model.shelf.library.is_some() && self.model.source.is_some() && !self.model.cropping() && strip::shown(self))
    }

    /// Photo › Show Original, as a click on the word Original does by
    /// Original ⌄'s choice: Hold switches the original on and off (a menu
    /// can't be held); Split line and Side by side go in and out of compare.
    pub fn toggle_before_after(&mut self, cx: &mut Context<Self>) {
        if self.model.original_mode() != negs_app::compare::OriginalMode::Hold {
            self.model.toggle_original_compare();
            self.after_model_update(cx);
            cx.notify();
            return;
        }
        if !self.model.can_show_original() {
            return;
        }
        self.canvas.split_mode = false;
        self.canvas.before_after = !self.canvas.before_after;
        self.model.hold_original(self.canvas.before_after);
        cx.notify();
    }

    pub fn toggle_split_mode(&mut self, cx: &mut Context<Self>) {
        if !self.model.can_show_original() {
            return;
        }
        self.canvas.before_after = false;
        self.canvas.split_mode = !self.canvas.split_mode;
        self.model.hold_original(self.canvas.split_mode);
        cx.notify();
    }

    /// Fit ↔ 100%: about the point under `at` (window DIPs) for a double
    /// click on the photograph, else about its middle.
    pub fn toggle_zoom_fit(&mut self, at: Option<(f64, f64)>, cx: &mut Context<Self>) {
        if self.model.source.is_none() || self.model.cropping() {
            return;
        }
        if self.model.comparison().is_some() {
            // Both photographs.
            let fit = !self.model.fit_image;
            self.model.zoom(fit);
            self.after_model_update(cx);
            cx.notify();
            return;
        }
        if self.canvas.fit {
            match at {
                Some(at) => self.canvas.set_actual_size_at(at),
                None => self.canvas.set_actual_size(),
            }
            self.model.fit_image = false;
        } else {
            self.canvas.reset_fit();
            self.model.fit_image = true;
        }
        cx.notify();
    }

    pub fn open_dropped_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let Some(path) = paths
            .iter()
            .find(|p| p.is_dir() || negs_app::model::is_photo(p))
            .or_else(|| paths.first())
        else {
            return;
        };
        if path.is_dir() {
            self.model.open_folder(path);
        } else {
            self.model.open(path);
        }
        self.after_model_update(cx);
        cx.notify();
    }

    pub fn prompt_open_photo(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open(true, cx);
    }

    /// The open dialog. The Mac's picks a photograph or a folder; Windows'
    /// and the portal's FileChooser on Linux pick one or the other (GPUI's
    /// Windows dialog asked for both picks only folders), so there File ›
    /// Open Folder… (`files` false, Ctrl+O: Negs works on rolls) asks for a
    /// folder and Open Photograph… (Ctrl+Alt+O) for a photograph.
    pub fn prompt_open(&mut self, files: bool, cx: &mut Context<Self>) {
        let either = cfg!(target_os = "macos");
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories: !files || either,
            multiple: false,
            prompt: Some(SharedString::from(if files { "Open Photograph" } else { "Open Folder" })),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        if path.is_dir() {
                            app.model.open_folder(&path);
                        } else {
                            app.model.open(&path);
                        }
                        app.after_model_update(cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    /// File › Open Recent: a file that's gone is dropped from the list,
    /// with the model's error (as the empty state's list does).
    fn open_recent(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(path) = self.model.prefs.recent_files.get(index).cloned() {
            self.model.open(&path);
            self.after_model_update(cx);
            cx.notify();
        }
    }

    /// Help › About Negs: the version, the credits and the licence.
    pub fn about(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let detail = format!(
            "Version {}\n\nNegs is built on Andrea Volpato's spektrafilm, the spectral film simulation behind every stock, and turbasvin's spektrafilm-rs, the Rust port that runs it on the GPU. Lens corrections for cameras that record none come from the Lensfun database by its contributors (CC BY-SA 3.0).\n\nLicensed under the GNU General Public License, version 3.",
            env!("CARGO_PKG_VERSION")
        );
        let _ = window;
        self.tell(alert::Alert::note("Negs", Some(&detail)), cx);
    }

    /// Quitting cancels an export or a batch in flight, so it asks first
    /// (`applicationShouldTerminate`); a Save Preview being written holds
    /// the quit until it's done.
    pub fn quit_needs_asking(&self) -> bool {
        self.model.exporting || self.model.batch_running() || self.model.saving || self.model.copying()
    }

    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.saving && !self.model.exporting {
            self.model.status = "Negs quits once the preview is saved.".into();
            cx.notify();
            return;
        }
        if !self.quit_needs_asking() {
            self.shutdown_cleanly();
            cx.quit();
            return;
        }
        let (message, detail) = if self.model.copying() {
            ("Photographs are still being copied.", "Quitting stops the copy. The originals are not touched.")
        } else if self.model.batch_running() {
            ("A batch export is still in progress.", "Quitting stops it. Negs offers to finish it when you open it again.")
        } else {
            ("An export is still in progress.", "Quitting cancels it. Any existing file at the destination is left unchanged.")
        };
        let _ = window;
        if self.alerts.showing() {
            return;
        }
        let answer = self.ask(alert::Alert::new(message, Some(detail), vec![alert::Button::cancel(if self.model.copying() { "Continue Copying" } else { "Continue Exporting" }), alert::Button::new("Quit")]), cx);
        cx.spawn(async move |this, cx| {
            if answer.recv().await.is_ok_and(|a| a.button == 1) {
                let _ = this.update(cx, |app, cx| {
                    app.shutdown_cleanly();
                    cx.quit();
                });
            }
        })
        .detach();
    }

    /// While an export or a batch runs, a redraw each second: the status
    /// line's seconds and the batch's rule.
    fn keep_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking || !(self.model.exporting || self.model.batch_running()) {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let going = this.update(cx, |app, cx| {
                    cx.notify();
                    let going = app.model.exporting || app.model.batch_running();
                    if !going {
                        app.ticking = false;
                    }
                    going
                });
                if !matches!(going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Errors and notices as dialogs, and the taskbar's progress (Windows).
    fn windows_chrome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Errors in a dialog as the Windows app's; elsewhere the status bar's
        // banner shows them. The bench drives itself: nothing may wait for a
        // button.
        if self.bench.is_none() {
            if cfg!(target_os = "windows") {
                if let Some(error) = self.model.error.take() {
                    self.tell(alert::Alert::error(&error), cx);
                }
            }
            // A notice (presets imported) has nowhere else to show.
            if let Some((message, explanation)) = self.model.notice.take() {
                self.tell(alert::Alert::note(message, Some(&explanation)), cx);
            }
        }
        let progress = match self.model.batch.as_ref().filter(|_| self.model.batch_running()) {
            Some(run) => {
                let (done, failed) = batch_view::View::of(run).rule;
                win::Progress::Count(((done + failed) * 1000.0).round() as u64, 1000)
            }
            None if self.model.exporting => win::Progress::Busy,
            None => win::Progress::None,
        };
        win::set_progress(window, progress);
        let exporting = progress != win::Progress::None;
        if self.was_exporting && !exporting {
            win::flash_if_background(window);
        }
        self.was_exporting = exporting;
    }

    pub fn shutdown_cleanly(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.library_view.settle();
        // Quitting with the welcome card open: it was seen.
        welcome::close_on_quit(self);
        // The tray's trial put back, and the edits written before the session.
        self.model.end_tray(true);
        if let Err(error) = self.model.library_save_now() {
            eprintln!("{error}");
        }
        if let Some(session) = self.model.session() {
            let _ = SessionStore::default().save(&session);
        }
        library_view::remember(self);
        if let Some((bounds, scale)) = self.window_place {
            let (window, pixels) = place::to_prefs(bounds, scale);
            self.model.prefs.window = Some(window);
            self.model.prefs.window_pixels = Some(pixels);
        }
        self.model.prefs.save();
        updates::stop();
        self.thumbs.shutdown();
        self.model.shutdown();
    }

    /// Settings › App data waits while a save, an export or a batch runs.
    pub fn app_data_busy(&self) -> bool {
        self.model.saving || self.model.exporting || self.model.batch_running() || self.library_view.busy
    }

    /// Remove All App Data and Quit… (`removeAllAppData`): asks, stops
    /// everything that writes to the profile without saving, removes it,
    /// and quits. Original photographs, sidecars and exports stay.
    pub fn remove_app_data(&mut self, cx: &mut Context<Self>) {
        if self.shut_down || self.app_data_busy() {
            return;
        }
        let after = if cfg!(target_os = "macos") {
            "Negs remains installed. You can move it to the Trash after it quits."
        } else {
            "Negs remains installed. You can uninstall it after it quits."
        };
        let detail = format!(
            "This removes your settings, presets, saved editing session and caches. Your current adjustments will be discarded. Original photographs and exported images are kept.\n\n{after}"
        );
        // Asked from Settings: the editing window comes forward to ask.
        let answer = self.ask_front(
            alert::Alert::new("Remove all Negs app data and quit?", Some(&detail), vec![alert::Button::cancel("Cancel"), alert::Button::destructive("Remove App Data and Quit")]),
            cx,
        );
        cx.spawn(async move |this, cx| {
            if !answer.recv().await.is_ok_and(|a| a.button == 1) {
                return;
            }
            // Anything started while it was asking keeps the data.
            let go = this
                .update(cx, |app, _| {
                    if app.shut_down || app.app_data_busy() {
                        return false;
                    }
                    // Nothing writes the session, the window's place or the
                    // preferences after this (`shutdown_cleanly` is skipped).
                    app.shut_down = true;
                    updates::stop();
                    app.thumbs.shutdown();
                    app.model.shutdown();
                    true
                })
                .unwrap_or(false);
            if !go {
                return;
            }
            loop {
                let failures = cx.background_executor().spawn(async { negs_app::session::remove_app_data() }).await;
                if failures.is_empty() {
                    break;
                }
                let retry = this.update(cx, |app, cx| {
                    app.ask(alert::Alert::new("Some app data could not be removed.", Some(&failures.join("\n\n")), vec![alert::Button::new("Retry"), alert::Button::cancel("Quit")]), cx)
                });
                let Ok(answer) = retry else { break };
                if !answer.recv().await.is_ok_and(|a| a.button == 0) {
                    break;
                }
            }
            let _ = this.update(cx, |_, cx| cx.quit());
        })
        .detach();
    }

    /// F6: the strip shows or hides (remembered).
    pub fn toggle_filmstrip(&mut self, cx: &mut Context<Self>) {
        self.model.prefs.filmstrip_visible = !self.model.prefs.filmstrip_visible;
        self.model.prefs.save();
        self.model.dirty |= negs_app::model::dirty::STRIP;
        self.after_model_update(cx);
        cx.notify();
    }

    pub fn toggle_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        grid::toggle(self, window);
        window.focus(&self.focus_handle.clone(), cx);
        self.after_model_update(cx);
        cx.notify();
    }

    pub fn show_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.model.shelf.in_grid {
            self.toggle_grid(window, cx);
        }
    }

    /// The button came up: a crop drag, the angle slider, a press on the
    /// print's words that wandered off.
    fn end_crop_drags(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        canvas::crop_drag_end(self, cx);
        sampler_view::mouse_up(self, cx);
        retouch_view::end(self, cx);
        let p = negs_app::crop::Point { x: f32::from(position.x) as f64, y: f32::from(position.y) as f64 };
        if compare_view::mouse_up(self, p) {
            self.after_model_update(cx);
            cx.notify();
        }
        if let Some(drag) = self.crop_panel.slider.take() {
            if drag.moved {
                if let Some(s) = self.model.crop_session.as_mut() {
                    s.end_straightening();
                }
                self.model.crop_changed();
            } else {
                self.inspector.focus.mark_keyboard();
            }
            cx.notify();
        }
        if self.canvas.pressed.take().is_some() {
            cx.notify();
        }
    }

    /// A rating or flag key: the photograph, or the grid's selection.
    fn keep_version(&mut self, version: Version, cx: &mut Context<Self>) {
        self.model.set_version(version);
        self.after_model_update(cx);
        cx.notify();
    }

    fn library_key(&mut self, key: LibraryKey, cx: &mut Context<Self>) {
        self.model.library_key(key);
        self.after_model_update(cx);
        cx.notify();
    }

    /// Keys no binding took: the menu's Esc, the grid's, the strip's ← and
    /// →, Delete. Not while typing in a field.
    fn root_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let typing = window.context_stack().iter().any(|c| c.contains("TextInput"));
        if typing || self.library_view.card.is_some() {
            return false;
        }
        // The export card is modal: Esc and Return are its, the rest wait.
        if export_card::key(self, event, window, cx) {
            return true;
        }
        let key = event.keystroke.key.as_str();
        let m = &event.keystroke.modifiers;
        if key == "escape" && menu_bar::close(self) {
            cx.notify();
            return true;
        }
        if self.original_menu_open && key == "escape" {
            self.original_menu_open = false;
            cx.notify();
            return true;
        }
        if self.sampler.menu_open && key == "escape" {
            self.sampler.menu_open = false;
            cx.notify();
            return true;
        }
        if self.menu.is_some() && key == "escape" {
            self.close_menu();
            cx.notify();
            return true;
        }
        // A menu or the colour popover opened with the mouse: Esc closes it
        // (opened from the keyboard, `focus::key` has had it).
        if key == "escape"
            && (self.inspector.open_choice.is_some()
                || self.inspector.open_tab_edits.is_some()
                || self.inspector.open_color_picker.is_some())
        {
            self.inspector.close_popovers();
            cx.notify();
            return true;
        }
        let plain = !m.platform && !m.control && !m.alt && !m.shift;
        // Comparing: Esc, ← →, S; not while a control in the inspector has the keys.
        let control = window.context_stack().iter().any(|c| c.contains(focus::CONTEXT));
        if plain && !control && compare_view::key(self, key) {
            self.after_model_update(cx);
            cx.notify();
            return true;
        }
        // Cropping: Return applies, Esc cancels.
        if self.model.cropping() {
            if let Some(apply) = crop_view::key(key, false).filter(|_| plain) {
                self.model.end_crop(apply);
                self.after_model_update(cx);
                cx.notify();
                return true;
            }
        }
        if retouch_view::key(self, event, cx) {
            return true;
        }
        // The open grid's Esc is its own (`grid::key_down`, below).
        if key == "escape" && plain && !self.grid.covers() {
            if self.model.cancel_negative_pick() {
            } else if self.sampler.active {
                self.sampler.deactivate();
            } else if self.canvas.image_only {
                self.canvas.image_only = false;
            } else if cfg!(target_os = "macos") && self.model.source.is_some() && self.model.shelf.library.is_some() && !self.model.cropping() {
                // Then the grid, as on the Mac (`escapeToGrid`).
                self.toggle_grid(window, cx);
                return true;
            } else {
                return false;
            }
            self.after_model_update(cx);
            cx.notify();
            return true;
        }
        // Space held while Sample is active lets the pointer pan when zoomed in.
        if key == "space" && plain && self.sampler.active && !self.grid.covers() {
            if !self.sampler.space {
                self.sampler.space = true;
                cx.notify();
            }
            return true;
        }
        // \ (by the character typed, so ⌥⇧7 on a German Mac and AltGr on
        // Windows work), and O off the Mac as the Windows app had it: what a
        // click on the word Original does by Original ⌄'s choice. Hold shows
        // the original while the key is down; Split line and Side by side go
        // in and out of compare with it.
        let backslash = event.keystroke.key_char.as_deref() == Some("\\") || (key == "\\" && !m.shift);
        let original_key = if cfg!(target_os = "macos") {
            backslash && !m.platform && !m.control
        } else {
            backslash || (key == "o" && plain)
        };
        if original_key && !self.grid.covers() {
            if !event.is_held && self.model.source.is_some() && !self.model.cropping() {
                if self.model.original_mode() == negs_app::compare::OriginalMode::Hold || retouch_view::in_hand(self) && self.model.state.retouched() {
                    if self.original_key.is_none() && self.model.can_show_original() {
                        self.original_key = Some(key.to_string());
                        self.set_hold_original(true, cx);
                    }
                } else {
                    self.model.toggle_original_compare();
                    self.after_model_update(cx);
                    cx.notify();
                }
            }
            return true;
        }
        // Hold T: the photograph upside down, to judge its balance.
        if key == "t" && plain && !self.grid.covers() {
            if !event.is_held && self.model.image.is_some() && !self.model.cropping() && !self.canvas.upside_down {
                self.canvas.upside_down = true;
                cx.notify();
            }
            return true;
        }
        if plain && self.grid.covers() && loupe::key(self, event, window) {
            self.after_model_update(cx);
            cx.notify();
            return true;
        }
        if self.grid.covers() && self.model.browsing_imports() && event.keystroke.key == "f2" {
            import_card::rename(self, cx);
            return true;
        }
        if self.grid.covers() && self.model.browsing_imports() && event.keystroke.modifiers.shift
            && matches!(event.keystroke.key.as_str(), "backspace" | "delete") {
            library_view::remove(self, library_view::selected_paths(self), cx);
            return true;
        }
        if grid::key_down(self, event) {
            self.after_model_update(cx);
            cx.notify();
            return true;
        }
        if self.grid.shown && self.grid.flying() {
            return false;
        }
        let command = if cfg!(target_os = "macos") { m.platform } else { m.control };
        match key {
            // ⇧← ⇧→ grow or shrink the selection on the Mac, as in the strip.
            "left" | "right" if cfg!(target_os = "macos") && m.shift && !self.grid.shown && !command && !m.alt && !m.control => {
                if self.model.cropping() {
                    return false;
                }
                let order = self.model.shown_items();
                self.model.shelf.selection.extend_by(if key == "left" { -1 } else { 1 }, &order);
                self.model.dirty |= negs_app::model::dirty::CHROME;
            }
            "left" | "right" if !self.grid.shown && !command && !m.alt => {
                strip::open_neighbour(self, if key == "left" { -1 } else { 1 });
            }
            "backspace" | "delete" if self.model.shelf.library.is_some() && !m.control && !m.alt => {
                // ⌘⌫ on the Mac, Shift+Delete on Windows: without asking
                // (unless it can't go to the Trash).
                let now = if cfg!(target_os = "macos") { m.platform } else { m.shift };
                self.request_delete(None, !now, window, cx);
            }
            _ => return false,
        }
        self.after_model_update(cx);
        cx.notify();
        true
    }

    /// The text field with the keys.
    fn text_field(&mut self, window: &Window) -> Option<&mut InlineTextState> {
        let inspector = &mut self.inspector;
        [
            inspector.editing_slider.as_mut().map(|(_, value)| value),
            Some(&mut inspector.longest_side_input),
            inspector.open_color_picker.as_mut().map(|p| &mut p.hex_input),
            self.preset_sheet.name_field(),
            self.presets.rename_field(),
            self.retouch.typing.as_mut(),
            self.dodge_burn.value_field(),
            Some(&mut self.tray.search),
            Some(&mut self.lens_view.search),
            self.library_view.search.as_mut(),
        ]
        .into_iter()
        .flatten()
        .chain(self.crop_panel.fields())
        .chain(self.export_card.iter_mut().flat_map(ExportCard::fields))
        .find(|f| f.is_focused(window))
    }

    /// Edit › Cut, Copy, Paste, Delete and Select All in the text field with
    /// the keys; false without one.
    fn dispatch_text_edit(&mut self, op: TextEditOp, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(field) = self.text_field(window) else { return false };
        if field.handle_edit_op(op, cx) {
            // What typing there does too.
            if let Some(picker) = self.inspector.open_color_picker.as_mut() {
                picker.hex_error = false;
            }
            if let Some(sheet) = self.model.preset_sheet.as_mut() {
                sheet.error = None;
            }
            self.presets.rename_changed();
            self.crop_panel.edit_changed();
            if let Some(card) = self.export_card.as_mut() {
                card.take_fields();
            }
            if self.tray.is_search_focused(window) {
                self.tray.search_changed(&mut self.model, window, cx);
            }
            if self.lens_view.is_search_focused(window) {
                lens_view::search_changed(self, window, cx);
            }
            if self.library_view.search.as_ref().is_some_and(|f| f.is_focused(window)) {
                library_view::searched(self, cx);
            }
        }
        true
    }
}

impl gpui::Render for NegsApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let render_started = Instant::now();
        // Update native window title only when it actually changes.
        let win_title = match self.model.compare_title().map(Into::into).or_else(|| self.model.source.as_deref().and_then(Path::file_name).map(|n| n.to_os_string())) {
            Some(name) => format!("{} — Negs", name.to_string_lossy()),
            None => "Negs".to_string(),
        };
        if win_title != self.last_window_title {
            window.set_window_title(&win_title);
            self.last_window_title = win_title;
        }

        if let Some(mut bench) = self.bench.take() {
            bench.frame_start();
            bench.tick(self, window, cx);
            self.bench = Some(bench);
        }
        thumbs::flush_drops(window);
        // None over an open menu or alert either.
        tooltip::set_state(
            self.inspector.active_slider_drag.is_some()
                || self.inspector.plugin.has_active_drag()
                || self.menu.is_some()
                || self.alerts.showing()
                || welcome::showing(self),
            self.export_card.is_some() || self.model.preset_sheet.is_some(),
        );
        self.windows_chrome(window, cx);
        if std::mem::take(&mut self.resume_offer) && self.bench.is_none() {
            batch_view::offer_resume(self, window, cx);
        }
        if self.last_appearance_dark != Some(self.theme.tokens.dark) {
            sync_window_appearance(window, self.theme.tokens.dark);
            self.last_appearance_dark = Some(self.theme.tokens.dark);
        }
        let viewport_w = f32::from(window.viewport_size().width);
        if viewport_w > 0.0 {
            self.inspector_width = inspector::clamp_inspector_width(self.inspector_width, viewport_w);
        }
        self.model.set_zoomed(!self.canvas.fit);
        self.sprites.begin_frame();
        self.inspector.focus.begin_frame();
        let titlebar_el = render_titlebar(self, window, cx).into_any_element();
        // The grid first: a flight that ends shows the photograph view again.
        let grid_el = grid::render_grid(self, window, cx);
        loupe::fit(self, window, cx);
        let loupe_el = loupe::render(self, window, cx);
        let library_el = library_view::home(self, window, cx);
        let ratings_el = library_view::rating_bar(self, cx);
        let filter_el = library_view::filter_bar(self, window, cx);
        let import_el = import_card::render(self, window, cx);
        // Under the open grid the photograph view isn't drawn (its size is
        // kept, so the strip under it stays laid out for the fold).
        let covered = self.grid.covers();
        let home = library_view::at_home(self);
        self.canvas.hide_photo = self.grid.flight.as_ref().is_some_and(|f| f.canvas_flyer.is_some());
        compare_view::sync(self);
        let canvas_el = if covered {
            div().flex_1().w_full().min_h_0().bg(self.theme.canvas).into_any_element()
        } else {
            render_canvas(self, window, cx).into_any_element()
        };
        let strip_el = strip::render_strip(self, window, cx);
        let image_only = self.canvas.image_only && !covered;
        // The rail's tabs, before the panel beside them: Tab starts there.
        let rail_el = ((self.model.inspector_visible || self.model.cropping()) && !image_only)
            .then(|| rail::render(self, !covered && !self.model.cropping(), window, cx));
        let inspector_el = if home {
            None
        } else if covered && self.model.inspector_visible {
            Some(div().w(px(self.inspector_width)).h_full().flex_shrink_0().bg(self.theme.panel).border_t_1().border_l_1().border_color(self.theme.line).into_any_element())
        } else if self.model.cropping() {
            crop_view::render_panel(self, window, cx)
        } else if image_only {
            None
        } else {
            render_inspector_column(self, window, cx)
        };
        let strip_el = if image_only { None } else { strip_el };
        preset_sheet_view::sync(self, window, cx);
        let preset_sheet_el = preset_sheet_view::render(self, window, cx);
        let menu_el = library_menu::render_menu(self, window, cx);
        let drag_el = drag::render(self, window, cx);
        let card_el = export_card::render(self, window, cx);
        let alert_el = alert::render(self, window, cx);
        let welcome_el = welcome::render(self, window, cx);
        let menu_scrim = menu_bar::render_scrim(self, cx);
        let batch_el = batch_view::render_popover(self, cx);
        // Over everything: GNOME's window edges (client decorations).
        let edges_el = titlebar::resize_edges(window);
        self.stamp_startup("inspector_shown");
        // A focused control that isn't drawn now gives the keys back, and a
        // window left with nothing focused (a field blurred as it closed:
        // a preset's rename) gives them to the root, or no key would reach
        // the app until a click.
        self.inspector.focus.settle(&self.focus_handle, window, cx);
        if window.focused(cx).is_none() {
            window.focus(&self.focus_handle, cx);
        }
        // The film or paper list, over the canvas column beside its card.
        let list_el = if image_only { None } else { render_stock_list(self, window, cx) };
        let lens_list_el = if image_only { None } else { lens_view::render_lens_list(self, window, cx) };
        let show_status = !image_only && !home;
        let status_el = if show_status { render_status_bar(self, cx) } else { None };
        let strip_leader_el = strip::render_strip_leader(self, cx);
        let sample_card_el = if show_status { sampler_view::render_card(self, cx) } else { None };
        let sample_menu_el = if show_status { sampler_view::render_menu(self, cx) } else { None };
        let original_menu_el = if show_status { status::render_original_menu(self, cx) } else { None };
        if let Some(bench) = self.bench.as_mut() {
            bench.frame_end();
        }
        if trace_ui::on() {
            trace_ui::record("render", render_started);
        }

        div()
            .id("negs-app-root")
            .track_focus(&self.focus_handle)
            .key_context(if self.library_view.card.is_some() || self.export_card.is_some() || self.alerts.showing() || self.menu.is_some() || welcome::showing(self) || self.model.preset_sheet.is_some() {
                "NegsApp Modal"
            } else if self.menu_bar.is_some() {
                "NegsApp MenuBar"
            } else {
                "NegsApp"
            })
            // The menu bar's keys come first (off the Mac): Alt, F10, Alt+letter, and all keys while it has focus.
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // Photographs are being dragged: Esc drops none, and no other key acts.
                if this.drag.active() {
                    if event.keystroke.key == "escape" {
                        drag::cancel(this);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                // The welcome card takes every plain key, then an alert, then an open menu.
                if welcome::key(this, event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if alert::key(this, event.keystroke.key.as_str(), cx)
                    || preset_sheet_view::key(this, event, window, cx)
                    || library_menu::menu_key(this, event, window, cx)
                {
                    cx.stop_propagation();
                    return;
                }
                if import_card::key(this, event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if menu_bar::key(this, event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_modifiers_changed(cx.listener(|this, event: &gpui::ModifiersChangedEvent, window, cx| {
                // ⌥ turns Dodge & Burn's brush to rubbing out.
                if this.dodge_burn.erasing != event.modifiers.alt {
                    this.dodge_burn.erasing = event.modifiers.alt;
                    if dodge_burn_view::in_use(this) {
                        cx.notify();
                    }
                }
                menu_bar::modifiers_changed(this, &event.modifiers, window, cx);
            }))
            // A touchpad pinch sizes the grid's rows, or zooms the photograph.
            // Captured: `on_pinch` hears none over the grid, which occludes
            // this element, nor after a key until the pointer moves.
            .capture_pinch(cx.listener(|this, event: &gpui::PinchEvent, _window, cx| {
                let pinch = pinch::Pinch::from_event(event);
                if grid::pinch(this, pinch) | canvas::pinch(this, pinch) {
                    cx.notify();
                }
            }))
            // Any press hides the focus box; a control that had the keys gives them back.
            .capture_any_mouse_down(cx.listener(|this, _event: &gpui::MouseDownEvent, window, cx| {
                let root = this.focus_handle.clone();
                // Alt held for a click isn't for the menu bar.
                this.alt.armed = false;
                this.inspector.focus.mouse_down(&root, window, cx);
                welcome::mouse_down(this, window, cx);
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                // Tab into the inspector, and a focused control's own keys.
                if focus::key(this, event, window, cx) {
                    cx.stop_propagation();
                    return;
                }
                if this.lens_view.handle_key_down(event, &mut this.model, window, cx)
                    || this.tray.handle_key_down(event, &mut this.model, window, cx)
                {
                    this.after_model_update(cx);
                    return;
                }
                if this
                    .presets
                    .handle_key_down(event, &mut this.model, window, cx)
                {
                    this.after_model_update(cx);
                    return;
                }
                if this.root_key_down(event, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, _window, cx| {
                if event.keystroke.key == "space" {
                    let mut changed = false;
                    if this.retouch.space {
                        this.retouch.space = false;
                        changed = true;
                    }
                    if this.sampler.space {
                        this.sampler.space = false;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }
                if event.keystroke.key == "t" && this.canvas.upside_down {
                    this.canvas.upside_down = false;
                    cx.notify();
                }
                if this.original_key.as_deref() == Some(event.keystroke.key.as_str()) {
                    this.original_key = None;
                    this.set_hold_original(false, cx);
                }
            }))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                if this.strip.bar_dragging() {
                    if event.pressed_button == Some(MouseButton::Left) {
                        if strip::bar_drag_move(this, event.position) {
                            cx.notify();
                        }
                        return;
                    } else if strip::bar_drag_end(this, event.position) {
                        cx.notify();
                    }
                }
                if let Some((start_x, start_w)) = this.inspector_resize {
                    if event.pressed_button == Some(MouseButton::Left) {
                        let dx = f32::from(event.position.x) - start_x;
                        let vw = f32::from(window.viewport_size().width);
                        this.inspector_width = inspector::clamp_inspector_width(start_w - dx, vw);
                        cx.notify();
                        return;
                    } else {
                        this.inspector_resize = None;
                        this.model.prefs.inspector_width = f64::from(this.inspector_width);
                        this.model.prefs.save();
                    }
                }
                if this.inspector.has_active_drag() {
                    let moved = Instant::now();
                    if handle_root_mouse_move(this, event, window, cx) && trace_ui::on() {
                        trace_ui::record("move", moved);
                    }
                }
                if canvas::crop_drag_move(this, event.position, cx)
                    || sampler_view::drag_move(this, event, cx)
                    || retouch_view::drag_move(this, event, cx)
                {
                    return;
                }
                if event.pressed_button == Some(MouseButton::Left) {
                    let p = negs_app::crop::Point { x: f32::from(event.position.x) as f64, y: f32::from(event.position.y) as f64 };
                    if compare_view::mouse_drag(this, p) {
                        this.after_model_update(cx);
                        cx.notify();
                        return;
                    }
                }
                if let Some(drag) = this.crop_panel.slider.as_mut()
                    && event.pressed_button == Some(MouseButton::Left)
                    && let Some((started, frac)) = drag.move_to(f32::from(event.position.x))
                {
                    if let Some(s) = this.model.crop_session.as_mut() {
                        if started {
                            s.begin_straightening();
                        }
                        s.straighten(crop_view::fraction_angle(frac));
                    }
                    this.model.crop_changed();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    if strip::bar_drag_end(this, event.position) {
                        cx.notify();
                    }
                    if this.inspector_resize.take().is_some() {
                        this.model.prefs.inspector_width = f64::from(this.inspector_width);
                        this.model.prefs.save();
                    }
                    if this.inspector.has_active_drag() {
                        handle_root_mouse_up(this, window, cx);
                    }
                    this.dodge_burn.erasing = event.modifiers.alt;
                    this.end_crop_drags(event.position, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    if strip::bar_drag_end(this, event.position) {
                        cx.notify();
                    }
                    if this.inspector_resize.take().is_some() {
                        this.model.prefs.inspector_width = f64::from(this.inspector_width);
                        this.model.prefs.save();
                    }
                    if this.inspector.has_active_drag() {
                        handle_root_mouse_up(this, window, cx);
                    }
                    this.dodge_burn.erasing = event.modifiers.alt;
                    this.end_crop_drags(event.position, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleCrop, _window, cx| {
                if this.model.cropping() {
                    this.model.end_crop(true);
                } else {
                    this.model.begin_crop();
                }
                this.after_model_update(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &FindPhotos, window, cx| library_view::find(this, window, cx)))
            .on_action(cx.listener(|this, _: &RotatePhoto, _window, cx| {
                if this.grid.covers() {
                    return grid::rotate(this, true, cx);
                }
                // As on the Mac: rotating starts cropping, where the turn is kept or undone.
                if this.model.image.is_some() {
                    if !this.model.cropping() {
                        this.model.begin_crop();
                    }
                    this.model.rotate();
                    this.after_model_update(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &RotateCounterclockwise, _window, cx| {
                if this.grid.covers() {
                    return grid::rotate(this, false, cx);
                }
                if this.model.image.is_some() {
                    if !this.model.cropping() {
                        this.model.begin_crop();
                    }
                    this.model.turn(false);
                    this.after_model_update(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &FlipPhoto, _window, cx| {
                if this.model.image.is_some() {
                    this.model.flip();
                    this.after_model_update(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &SheetTheme, _window, cx| this.choose_sheet(sheet::ViewerSheet::Theme, cx)))
            .on_action(cx.listener(|this, _: &SheetDarkroom, _window, cx| this.choose_sheet(sheet::ViewerSheet::Darkroom, cx)))
            .on_action(cx.listener(|this, _: &SheetBlack, _window, cx| this.choose_sheet(sheet::ViewerSheet::Black, cx)))
            .on_action(cx.listener(|this, _: &SheetCharcoal, _window, cx| this.choose_sheet(sheet::ViewerSheet::Charcoal, cx)))
            .on_action(cx.listener(|this, _: &SheetGrey22, _window, cx| this.choose_sheet(sheet::ViewerSheet::Grey22, cx)))
            .on_action(cx.listener(|this, _: &SheetMiddleGrey, _window, cx| this.choose_sheet(sheet::ViewerSheet::MiddleGrey, cx)))
            .on_action(cx.listener(|this, _: &SheetLightGrey, _window, cx| this.choose_sheet(sheet::ViewerSheet::LightGrey, cx)))
            .on_action(cx.listener(|this, _: &SheetPaper, _window, cx| this.choose_sheet(sheet::ViewerSheet::Paper, cx)))
            .on_action(cx.listener(|this, _: &GuideNone, _window, cx| this.choose_guide(guides::Guide::None, cx)))
            .on_action(cx.listener(|this, _: &GuideThirds, _window, cx| this.choose_guide(guides::Guide::Thirds, cx)))
            .on_action(cx.listener(|this, _: &GuideGolden, _window, cx| this.choose_guide(guides::Guide::Golden, cx)))
            .on_action(cx.listener(|this, _: &GuideCentre, _window, cx| this.choose_guide(guides::Guide::Centre, cx)))
            .on_action(cx.listener(|this, _: &GuideDiagonals, _window, cx| this.choose_guide(guides::Guide::Diagonals, cx)))
            .on_action(cx.listener(|this, _: &GuideSquares, _window, cx| this.choose_guide(guides::Guide::Squares, cx)))
            .on_action(cx.listener(|this, _: &ThemeDarkroom, _window, cx| this.set_theme(ThemeName::Darkroom, cx)))
            .on_action(cx.listener(|this, _: &ThemeContactSheet, _window, cx| this.set_theme(ThemeName::ContactSheet, cx)))
            .on_action(cx.listener(|this, _: &ThemeLightTable, _window, cx| this.set_theme(ThemeName::LightTable, cx)))
            .on_action(cx.listener(|this, _: &ThemeDaylight, _window, cx| this.set_theme(ThemeName::Daylight, cx)))
            .on_action(cx.listener(|this, _: &ThemePlain, _window, cx| this.set_theme(ThemeName::Plain, cx)))
            .on_action(cx.listener(|this, _: &ThemePlainDark, _window, cx| this.set_theme(ThemeName::PlainDark, cx)))
            .on_action(cx.listener(|this, _: &ToggleCompare, _window, cx| {
                if !loupe::compare(this) {
                    compare_view::toggle(this);
                }
                this.after_model_update(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomActual, _window, cx| {
                if this.model.source.is_some() && !this.model.cropping() {
                    this.model.zoom(false);
                    this.after_model_update(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleImageOnly, _window, cx| {
                this.canvas.image_only = !this.canvas.image_only && this.model.source.is_some() && !this.model.cropping();
                if this.canvas.image_only {
                    this.model.end_tray(true);
                    this.after_model_update(cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenPhoto, window, cx| {
                this.prompt_open_photo(window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenFolder, _window, cx| {
                this.prompt_open(false, cx);
            }))
            .on_action(cx.listener(|this, _: &SavePreview, _window, cx| {
                export_card::open(this, false, cx);
            }))
            .on_action(cx.listener(|this, _: &ExportPhoto, _window, cx| {
                export_card::open(this, true, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _window, cx| {
                settings_window::open(this, cx);
            }))
            .on_action(cx.listener(|this, _: &AboutNegs, window, cx| {
                this.about(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ExportContactSheet, _window, cx| {
                export_card::open_sheet(this, cx);
            }))
            .on_action(cx.listener(|this, _: &ExportLut, _window, cx| {
                export_card::export_lut(this, cx);
            }))
            .on_action(cx.listener(|this, _: &UndoAction, _window, cx| {
                this.close_menu();
                if this.model.undo_title().is_none() && library_view::undo_files(this, cx) {
                    return;
                }
                this.model.perform_undo();
                this.after_model_update(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &RedoAction, _window, cx| {
                this.model.perform_redo();
                this.after_model_update(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleOriginal, _window, cx| {
                this.toggle_before_after(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSplit, _window, cx| {
                this.toggle_split_mode(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSample, _window, cx| {
                sampler_view::toggle(this, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleZoomFit, window, cx| {
                if this.library_view.loupe.shown && this.grid.covers() {
                    loupe::zoom(this, window.mouse_position(), window.scale_factor());
                    cx.notify();
                } else {
                    this.toggle_zoom_fit(None, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _window, cx| {
                if this.grid.covers() {
                    grid::set_size(this, this.model.prefs.grid_size + negs_app::sheet_rules::GRID_SIZE_STEP);
                    cx.notify();
                } else if this.model.source.is_some() && !this.model.cropping() {
                    this.canvas.zoom_step(1.25);
                    this.model.fit_image = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _window, cx| {
                if this.grid.covers() {
                    grid::set_size(this, this.model.prefs.grid_size - negs_app::sheet_rules::GRID_SIZE_STEP);
                    cx.notify();
                } else if this.model.source.is_some() && !this.model.cropping() {
                    this.canvas.zoom_step(0.8);
                    this.model.fit_image = false;
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomFit, _window, cx| {
                if this.model.source.is_some() && !this.model.cropping() {
                    this.model.zoom(true);
                    this.after_model_update(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &Rate0, _window, cx| {
                this.library_key(LibraryKey::Rate(0), cx);
            }))
            .on_action(cx.listener(|this, _: &Rate1, _window, cx| {
                this.library_key(LibraryKey::Rate(1), cx);
            }))
            .on_action(cx.listener(|this, _: &Rate2, _window, cx| {
                this.library_key(LibraryKey::Rate(2), cx);
            }))
            .on_action(cx.listener(|this, _: &Rate3, _window, cx| {
                this.library_key(LibraryKey::Rate(3), cx);
            }))
            .on_action(cx.listener(|this, _: &Rate4, _window, cx| {
                this.library_key(LibraryKey::Rate(4), cx);
            }))
            .on_action(cx.listener(|this, _: &Rate5, _window, cx| {
                this.library_key(LibraryKey::Rate(5), cx);
            }))
            .on_action(cx.listener(|this, _: &FlagPick, _window, cx| {
                this.library_key(LibraryKey::Pick, cx);
            }))
            .on_action(cx.listener(|this, _: &FlagReject, _window, cx| {
                this.library_key(LibraryKey::Reject, cx);
            }))
            .on_action(cx.listener(|this, _: &FlagUnflag, _window, cx| {
                this.library_key(LibraryKey::Unflag, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleVersion, _window, cx| {
                this.model.toggle_version();
                this.after_model_update(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &KeepRaw, _window, cx| this.keep_version(Version::Raw, cx)))
            .on_action(cx.listener(|this, _: &KeepJpeg, _window, cx| this.keep_version(Version::Jpeg, cx)))
            .on_action(cx.listener(|this, _: &KeepBoth, _window, cx| this.keep_version(Version::Both, cx)))
            .on_action(cx.listener(|this, _: &CycleTheme, _window, cx| {
                this.cycle_theme(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleInspector, _window, cx| {
                this.toggle_inspector(cx);
            }))
            .on_action(cx.listener(|this, _: &ShowAdjustments, _window, cx| {
                this.toggle_pane(Pane::Adjustments, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowPresets, _window, cx| {
                this.toggle_pane(Pane::Presets, cx);
            }))
            .on_action(cx.listener(|this, _: &ShowRetouch, _window, cx| {
                if this.model.can_heal() {
                    this.toggle_pane(Pane::Retouch, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &HealTool, _window, cx| {
                this.retouch_tool(negs_app::model::retouch::RetouchTab::Heal, cx);
            }))
            .on_action(cx.listener(|this, _: &BurnTool, _window, cx| {
                this.retouch_tool(negs_app::model::retouch::RetouchTab::DodgeBurn, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleGrid, window, cx| {
                if this.library_view.loupe.shown {
                    loupe::hide(this);
                    cx.notify();
                } else if !this.grid.shown {
                    this.toggle_grid(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleFolders, window, cx| {
                folders::toggle(this, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFilmstrip, _window, cx| {
                this.toggle_filmstrip(cx);
            }))
            .on_action(cx.listener(|this, _: &CopyEdits, window, cx| {
                this.run_command(library_menu::Command::CopyEdits, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &CopyEditsChoosing, _window, cx| {
                this.copy_edits_choosing(cx);
            }))
            // Edit › Cut / Copy / Paste / Delete / Select All: when a text
            // input has focus, operate on it (so the Windows menu bar's Edit
            // items work while typing); otherwise Copy/Paste act on edits.
            .on_action(cx.listener(|this, _: &EditCut, window, cx| {
                if this.dispatch_text_edit(TextEditOp::Cut, window, cx) {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &EditCopy, window, cx| {
                if this.dispatch_text_edit(TextEditOp::Copy, window, cx) {
                    cx.notify();
                } else if !window.context_stack().iter().any(|c| c.contains("TextInput")) {
                    this.run_command(library_menu::Command::CopyEdits, None, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &EditPaste, window, cx| {
                if this.dispatch_text_edit(TextEditOp::Paste, window, cx) {
                    cx.notify();
                } else if !window.context_stack().iter().any(|c| c.contains("TextInput")) {
                    // With the Presets pane up, a copied preset link is what Paste means.
                    if presets::PresetsState::pastes_link(this, cx) {
                        presets::PresetsState::paste_link(this, cx);
                    } else if this.model.can_paste_edits() {
                        this.run_command(library_menu::Command::PasteEdits, None, window, cx);
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &EditDelete, window, cx| {
                if this.dispatch_text_edit(TextEditOp::Delete, window, cx) {
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &PasteEdits, window, cx| {
                this.run_command(library_menu::Command::PasteEdits, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PastePrevious, window, cx| {
                this.run_command(library_menu::Command::PastePrevious, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &DuplicatePhoto, window, cx| {
                this.run_command(library_menu::Command::Duplicate, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResetEdits, window, cx| {
                this.run_command(library_menu::Command::ResetEdits, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &TrashPhoto, window, cx| {
                this.run_command(library_menu::Command::Trash, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &TrashRejected, window, cx| {
                this.run_command(library_menu::Command::TrashRejected, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleAdvance, window, cx| {
                this.run_command(library_menu::Command::Advance, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClearFilter, window, cx| {
                this.run_command(library_menu::Command::ClearFilter, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OrderByFolder, window, cx| {
                this.run_command(library_menu::Command::Order(negs_library::Order::Folder), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OrderByNameReversed, window, cx| {
                this.run_command(library_menu::Command::Order(negs_library::Order::NameReversed), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OrderHighestRated, window, cx| {
                this.run_command(library_menu::Command::Order(negs_library::Order::HighestRated), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OrderLowestRated, window, cx| {
                this.run_command(library_menu::Command::Order(negs_library::Order::LowestRated), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OrderByName, window, cx| {
                this.run_command(library_menu::Command::Order(negs_library::Order::Name), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OrderOldestFirst, window, cx| {
                this.run_command(library_menu::Command::Order(negs_library::Order::OldestFirst), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OrderNewestFirst, window, cx| {
                this.run_command(library_menu::Command::Order(negs_library::Order::NewestFirst), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RaiseRating, window, cx| {
                this.run_command(library_menu::Command::Raise, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &LowerRating, window, cx| {
                this.run_command(library_menu::Command::Lower, None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenInLightroom, window, cx| {
                this.run_command(library_menu::Command::Lightroom(negs_app::lightroom::Kind::Cloud), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenInLightroomClassic, window, cx| {
                this.run_command(library_menu::Command::Lightroom(negs_app::lightroom::Kind::Classic), None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &Recent0, _window, cx| this.open_recent(0, cx)))
            .on_action(cx.listener(|this, _: &Recent1, _window, cx| this.open_recent(1, cx)))
            .on_action(cx.listener(|this, _: &Recent2, _window, cx| this.open_recent(2, cx)))
            .on_action(cx.listener(|this, _: &Recent3, _window, cx| this.open_recent(3, cx)))
            .on_action(cx.listener(|this, _: &Recent4, _window, cx| this.open_recent(4, cx)))
            .on_action(cx.listener(|this, _: &Recent5, _window, cx| this.open_recent(5, cx)))
            .on_action(cx.listener(|this, _: &Recent6, _window, cx| this.open_recent(6, cx)))
            .on_action(cx.listener(|this, _: &Recent7, _window, cx| this.open_recent(7, cx)))
            .on_action(cx.listener(|this, _: &Recent8, _window, cx| this.open_recent(8, cx)))
            .on_action(cx.listener(|this, _: &Recent9, _window, cx| this.open_recent(9, cx)))
            .on_action(cx.listener(|this, _: &NewPreset, _window, cx| {
                if !this.model.can_change_presets() {
                    return;
                }
                if !(this.model.inspector_visible && this.model.pane() == Pane::Presets) {
                    this.toggle_pane(Pane::Presets, cx);
                }
                this.model.new_preset();
                this.after_model_update(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|_this, _: &ImportPresets, window, cx| {
                presets::PresetsState::prompt_import_presets(window, cx);
            }))
            .on_action(cx.listener(|this, _: &PastePresetLink, _window, cx| {
                presets::PresetsState::paste_link(this, cx);
            }))
            .on_action(cx.listener(|_this, _: &ShowPresetsFolder, _window, _cx| {
                presets::PresetsState::show_presets_folder(None);
            }))
            .on_action(cx.listener(|_this, _: &ToggleFullScreen, window, _cx| {
                window.toggle_fullscreen();
            }))
            .on_action(cx.listener(|_this, _: &CheckForUpdates, _window, _cx| {
                updates::check(true);
            }))
            .on_action(cx.listener(|this, _: &ToggleAllControls, _window, cx| {
                this.model.prefs.lab_all_controls = !this.model.prefs.lab_all_controls;
                this.model.prefs.save();
                this.model.dirty |= negs_app::model::dirty::STRUCTURE | negs_app::model::dirty::INSPECTOR | negs_app::model::dirty::CHROME;
                this.after_model_update(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &EditSelectAll, window, cx| {
                if this.dispatch_text_edit(TextEditOp::SelectAll, window, cx) {
                    cx.notify();
                } else if this.selecting() {
                    let items = this.model.shown_items();
                    this.model.shelf.selection.select_all(&items);
                    this.model.dirty |= negs_app::model::dirty::CHROME;
                    this.after_model_update(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &DeselectAll, _window, cx| {
                if this.selecting() {
                    this.model.shelf.selection.deselect_all();
                    this.model.dirty |= negs_app::model::dirty::CHROME;
                    this.after_model_update(cx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|_this, _: &WindowMinimize, window, _cx| {
                window.minimize_window();
            }))
            .on_action(cx.listener(|_this, _: &WindowZoom, window, _cx| {
                window.zoom_window();
            }))
            .on_action(cx.listener(|this, _: &QuitApp, window, cx| {
                this.request_quit(window, cx);
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(self.theme.canvas)
            .text_color(self.theme.paper)
            .child(titlebar_el)
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .when(home, |d| d.pl(px(library_view::width(self, viewport_w as f64) as f32)))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .w_full()
                                    .min_h_0()
                                    .flex()
                                    .flex_col()
                                    .child(canvas_el)
                                    .when_some(strip_leader_el, |el, leader| el.child(leader)),
                            )
                            .when_some(strip_el, |el, strip| el.child(strip))
                            .when_some(status_el, |el, status| el.child(status))
                            .when_some(sample_card_el, |el, card| el.child(card))
                            .when_some(sample_menu_el, |el, menu| el.child(menu))
                            .when_some(original_menu_el, |el, menu| el.child(menu))
                            .when_some(list_el, |el, list| el.child(list))
                            .when_some(lens_list_el, |el, list| el.child(list)),
                    )
                    .when_some(inspector_el, |el, col| {
                        el.child(
                            div()
                                .relative()
                                .h_full()
                                .flex_shrink_0()
                                .flex()
                                .flex_row()
                                .child(col)
                                .when_some(rail_el, |d, rail| d.child(rail))
                                // 5 px invisible drag splitter straddling the inspector's left border (`L6`).
                                .when(!covered, |d| {
                                    d.child(
                                        div()
                                            .id("inspector-splitter")
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .left(px(-2.0))
                                            .w(px(5.0))
                                            .cursor_col_resize()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, event: &gpui::MouseDownEvent, _window, cx| {
                                                    this.inspector_resize = Some((
                                                        f32::from(event.position.x),
                                                        this.inspector_width,
                                                    ));
                                                    cx.stop_propagation();
                                                }),
                                            ),
                                    )
                                }),
                        )
                    }),
            )
            .when_some(grid_el, |el, grid| el.child(grid))
            .children(loupe_el)
            .children(library_el)
            .children(ratings_el)
            .children(filter_el)
            .children(import_el)
            .when_some(menu_el, |el, menu| el.child(menu))
            .when_some(drag_el, |el, drag| el.child(drag))
            .when_some(menu_scrim, |el, scrim| el.child(scrim))
            .when_some(batch_el, |el, popover| el.child(popover))
            .when_some(card_el, |el, card| el.child(card))
            .when_some(preset_sheet_el, |el, sheet| el.child(sheet))
            .when_some(alert_el, |el, alert| el.child(alert))
            .when_some(welcome_el, |el, welcome| el.child(welcome))
            .children(edges_el)
    }
}

/// Compare's note under the pane header (`CompareEditingNote`): "Editing
/// ③ the left one", or against the original, "The original can't be
/// edited." and Edit 3.
pub(crate) fn compare_note(app: &NegsApp, (original, number, place): (bool, String, String), cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = &app.theme;
    let (italic, italic_size) = theme.serif_spec(14.0, 400.0, true);
    let note = div().flex().items_center().gap(px(8.0)).h(px(36.0)).px(px(22.0)).flex_shrink_0();
    if original {
        return note
            .child(div().flex_1().font(italic).text_size(px(italic_size)).text_color(theme.label).child("The original can\u{2019}t be edited."))
            .child(crate::widgets::controls::render_word_button("compare-edit", format!("Edit {number}"), 14.0, true, None, theme, cx, |this: &mut NegsApp, _w, cx| {
                if let Some(first) = this.model.comparison().map(|c| !c.active_first) {
                    this.model.activate_compared(first);
                }
                this.after_model_update(cx);
                cx.notify();
            }))
            .into_any_element();
    }
    let (number_font, number_size) = theme.serif_spec(14.0, 600.0, false);
    let (plain, accent) = (theme.tokens.plain, theme.accent);
    // `CompareRing`, active: the number in the pencil ring.
    let ring = div()
        .relative()
        .min_w(px(28.0))
        .h(px(25.0))
        .px(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .font(number_font)
        .text_size(px(number_size))
        .text_color(theme.paper)
        .child(number)
        .child(
            gpui::canvas(
                |_b, _w, _cx| {},
                move |bounds: gpui::Bounds<Pixels>, (), window, _cx| {
                    crate::marks_gpui::paint_ring_width(window, bounds, negs_marks::Radii::NUMBER, -6.0, plain, 1.8, accent);
                },
            )
            .absolute()
            .inset_0(),
        );
    note.child(div().font(theme.ui_font(gpui::FontWeight::NORMAL)).text_size(px(12.0)).text_color(theme.dim).child("Editing"))
        .child(ring)
        .child(div().font(italic).text_size(px(italic_size)).text_color(theme.label).child(place))
        .into_any_element()
}

/// GPUI 0.3 wants `&'static str` key strings. Bindings are made once at
/// startup, so leaking the few formatted ones costs nothing.
fn keys(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn bind_shortcuts(cx: &mut App) {
    let modifier = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    let non_text = Some("NegsApp && !TextInput && !Modal && !MenuBar");
    let non_modal = Some("NegsApp && !Modal && !MenuBar");
    cx.bind_keys([
        KeyBinding::new(keys(format!("{modifier}-s")), SavePreview, non_modal),
        KeyBinding::new(keys(format!("{modifier}-shift-e")), ExportPhoto, non_modal),
        KeyBinding::new(keys(format!("{modifier}-shift-l")), ExportLut, non_modal),
        KeyBinding::new(keys(format!("{modifier}-,")), OpenSettings, non_modal),
        KeyBinding::new(keys(format!("{modifier}-shift-c")), CopyEdits, non_text),
        KeyBinding::new(keys(format!("{modifier}-shift-v")), PasteEdits, non_text),
        KeyBinding::new(keys(format!("{modifier}-d")), DuplicatePhoto, non_text),
        KeyBinding::new(keys(format!("{modifier}-shift-r")), ResetEdits, non_text),
        KeyBinding::new("]", RaiseRating, non_text),
        KeyBinding::new(keys(format!("{modifier}-shift-o")), ImportPresets, non_text),
        KeyBinding::new(if cfg!(target_os = "macos") { "ctrl-cmd-f" } else { "f11" }, ToggleFullScreen, non_modal),
        KeyBinding::new("[", LowerRating, non_text),
        KeyBinding::new(keys(format!("{modifier}-z")), UndoAction, non_text),
        KeyBinding::new(keys(format!("{modifier}-shift-z")), RedoAction, non_text),
        // Windows' own Redo key.
        KeyBinding::new("ctrl-y", RedoAction, if cfg!(target_os = "macos") { Some("Never") } else { non_text }),
        // \ (and O off the Mac) is the window's own, by Original ⌄'s
        // choice: `root_key_down`.
        KeyBinding::new("shift-\\", ToggleSplit, non_text),
        KeyBinding::new("|", ToggleSplit, non_text),
        KeyBinding::new("z", ToggleZoomFit, non_text),
        KeyBinding::new(keys(format!("{modifier}-=")), ZoomIn, non_modal),
        KeyBinding::new(keys(format!("{modifier}-+")), ZoomIn, non_modal),
        KeyBinding::new(keys(format!("{modifier}--")), ZoomOut, non_modal),
        KeyBinding::new(keys(format!("{modifier}-0")), ZoomFit, non_modal),
        KeyBinding::new("0", Rate0, non_text),
        KeyBinding::new("1", Rate1, non_text),
        KeyBinding::new("2", Rate2, non_text),
        KeyBinding::new("3", Rate3, non_text),
        KeyBinding::new("4", Rate4, non_text),
        KeyBinding::new("5", Rate5, non_text),
        KeyBinding::new("p", FlagPick, non_text),
        KeyBinding::new("x", FlagReject, non_text),
        KeyBinding::new("u", FlagUnflag, non_text),
        KeyBinding::new("j", ToggleVersion, non_text),
        KeyBinding::new(keys(format!("{modifier}-k")), ToggleCrop, non_modal),
        KeyBinding::new(keys(format!("{modifier}-r")), RotatePhoto, non_modal),
        KeyBinding::new(keys(format!("{modifier}-f")), FindPhotos, non_modal),
        KeyBinding::new("f", ToggleImageOnly, non_text),
        KeyBinding::new("c", ToggleCompare, non_text),
        KeyBinding::new(keys(format!("{modifier}-1")), ZoomActual, non_modal),
        KeyBinding::new("i", ToggleInspector, non_text),
        KeyBinding::new("shift-i", ToggleSample, non_text),
        KeyBinding::new("g", ToggleGrid, non_text),
        KeyBinding::new("shift-f", ToggleFolders, non_text),
        KeyBinding::new("h", HealTool, non_text),
        KeyBinding::new("b", BurnTool, non_text),
        KeyBinding::new("f9", ShowRetouch, non_modal),
        KeyBinding::new("f7", ShowAdjustments, non_modal),
        KeyBinding::new("f8", ShowPresets, non_modal),
        KeyBinding::new(keys(format!("{modifier}-q")), QuitApp, None),
        // Outside a text field, Copy and Paste copy and paste the
        // photograph's edits, as on the Mac (`EditorWindowController.copy`);
        // a field keeps its own (`text_input.rs`).
        KeyBinding::new(keys(format!("{modifier}-c")), EditCopy, non_text),
        KeyBinding::new(keys(format!("{modifier}-v")), EditPaste, non_text),
        KeyBinding::new(keys(format!("{modifier}-a")), EditSelectAll, non_text),
        KeyBinding::new(keys(format!("{modifier}-shift-s")), NewPreset, non_text),
    ]);
    // Each platform keeps the keys its own app had: `MainMenu.swift` on the
    // Mac, `windows/src/ui/mod.rs`' accelerators elsewhere.
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-o", OpenPhoto, non_modal),
            KeyBinding::new("alt-cmd-a", DeselectAll, non_text),
            KeyBinding::new("alt-shift-cmd-c", CopyEditsChoosing, non_text),
            KeyBinding::new("alt-shift-cmd-v", PastePrevious, non_text),
            KeyBinding::new("alt-cmd-l", ClearFilter, non_text),
            KeyBinding::new("alt-cmd-r", RotateCounterclockwise, non_modal),
            KeyBinding::new("alt-cmd-f", ToggleFilmstrip, non_modal),
            KeyBinding::new("alt-cmd-i", ShowAdjustments, non_modal),
            KeyBinding::new("alt-cmd-p", ShowPresets, non_modal),
        ]);
    } else {
        cx.bind_keys([
            KeyBinding::new("f6", ToggleFilmstrip, non_modal),
        ]);
        // Folder first: Negs works on rolls. Ctrl+Alt is AltGr on Windows,
        // which types ó on some layouts: not in a text field there.
        cx.bind_keys([
            KeyBinding::new("ctrl-o", OpenFolder, non_modal),
            KeyBinding::new("ctrl-alt-o", OpenPhoto, if cfg!(windows) { non_text } else { non_modal }),
        ]);
    }
}

fn install_menus(cx: &mut App) {
    cx.set_menus(menus(&[], &[], true));
}

/// The menus: the Mac's menu bar, and the in-window menu bar elsewhere
/// (`menu_bar.rs`), in the Windows app's order (`build_menu`).
fn menus(lightroom: &[negs_app::lightroom::Kind], recent: &[PathBuf], library: bool) -> Vec<Menu> {
    let mac = cfg!(target_os = "macos");
    let trash = if mac { "Move to Trash…" } else if cfg!(target_os = "windows") { "&Move to Recycle Bin…" } else { "&Move to Trash…" };
    let recent_actions: [Box<dyn gpui::Action>; 10] = [Box::new(Recent0), Box::new(Recent1), Box::new(Recent2), Box::new(Recent3), Box::new(Recent4), Box::new(Recent5), Box::new(Recent6), Box::new(Recent7), Box::new(Recent8), Box::new(Recent9)];
    // Windows' open dialog and the portal's file chooser pick files or
    // folders, not either: the folder first, as Negs works on rolls.
    let mut file = if mac {
        vec![MenuItem::action("Open…", OpenPhoto)]
    } else {
        vec![MenuItem::action("&Open Folder…", OpenFolder), MenuItem::action("Open &Photograph…", OpenPhoto)]
    };
    if !recent.is_empty() {
        let items = recent
            .iter()
            .zip(recent_actions)
            .map(|(path, action)| {
                let raw = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let name = if mac { raw } else { raw.replace('&', "&&") };
                MenuItem::Action { name: name.into(), action, os_action: None, checked: false, disabled: false }
            })
            .collect();
        file.push(MenuItem::submenu(Menu { name: "Open &Recent".into(), disabled: false, items }));
    }
    file.push(MenuItem::separator());
    file.extend([
        MenuItem::action("&Save Preview…", SavePreview),
        MenuItem::action("&Export Photograph…", ExportPhoto),
        MenuItem::action("Export &Contact Sheet…", ExportContactSheet),
        MenuItem::action("Export &LUT…", ExportLut),
    ]);
    // Open in Lightroom, Open in Lightroom Classic: only those installed.
    for kind in lightroom {
        let title = format!("Open in {}", kind.title());
        file.push(match kind {
            negs_app::lightroom::Kind::Cloud => MenuItem::action(title, OpenInLightroom),
            negs_app::lightroom::Kind::Classic => MenuItem::action(title, OpenInLightroomClassic),
        });
    }
    file.extend([MenuItem::separator(), MenuItem::action("&New Preset", NewPreset), MenuItem::action("&Import Presets…", ImportPresets), MenuItem::action("Paste Preset Lin&k", PastePresetLink), MenuItem::action("Show Presets &Folder", ShowPresetsFolder)]);
    if !mac {
        file.extend([MenuItem::separator(), MenuItem::action("Se&ttings…", OpenSettings), MenuItem::separator(), MenuItem::action("E&xit", QuitApp)]);
    }
    let mut out = Vec::new();
    if mac {
        out.push(Menu {
            name: "Negs".into(),
            disabled: false,
            items: vec![
                MenuItem::action("About Negs", AboutNegs),
                MenuItem::action("Check for Updates…", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::separator(),
                MenuItem::action("Quit Negs", QuitApp),
            ],
        });
    }
    out.push(Menu { name: "&File".into(), disabled: false, items: file });
    let edit_items = if mac {
        vec![
            MenuItem::os_action("Undo", UndoAction, gpui::OsAction::Undo),
            MenuItem::os_action("Redo", RedoAction, gpui::OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", EditCut, gpui::OsAction::Cut),
            MenuItem::os_action("Copy", EditCopy, gpui::OsAction::Copy),
            MenuItem::os_action("Paste", EditPaste, gpui::OsAction::Paste),
            MenuItem::action("Delete", EditDelete),
            MenuItem::os_action("Select All", EditSelectAll, gpui::OsAction::SelectAll),
            MenuItem::action("Deselect All", DeselectAll),
            MenuItem::separator(),
            MenuItem::action("Find", FindPhotos),
        ]
    } else {
        vec![
            MenuItem::action("&Undo", UndoAction),
            MenuItem::action("&Redo", RedoAction),
            MenuItem::separator(),
            MenuItem::action("Cu&t", EditCut),
            MenuItem::action("&Copy", EditCopy),
            MenuItem::action("&Paste", EditPaste),
            MenuItem::action("De&lete", EditDelete),
            MenuItem::separator(),
            MenuItem::action("Select &All", EditSelectAll),
            MenuItem::separator(),
            MenuItem::action("&Find", FindPhotos),
        ]
    };
    out.push(Menu { name: "&Edit".into(), disabled: false, items: edit_items });
    let photo_menu = Menu {
        name: "&Photo".into(),
        disabled: false,
        items: vec![
            MenuItem::action("Show &Original", ToggleOriginal),
            MenuItem::separator(),
            MenuItem::submenu(Menu {
                name: "R&ating".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("&None", Rate0),
                    MenuItem::separator(),
                    MenuItem::action("★", Rate1),
                    MenuItem::action("★★", Rate2),
                    MenuItem::action("★★★", Rate3),
                    MenuItem::action("★★★★", Rate4),
                    MenuItem::action("★★★★★", Rate5),
                    MenuItem::separator(),
                    MenuItem::action("&Raise Rating", RaiseRating),
                    MenuItem::action("&Lower Rating", LowerRating),
                ],
            }),
            MenuItem::submenu(Menu {
                name: "&Flag".into(),
                disabled: false,
                items: vec![MenuItem::action("&Pick", FlagPick), MenuItem::action("&Reject", FlagReject), MenuItem::action("&Unflagged", FlagUnflag)],
            }),
            MenuItem::submenu(Menu {
                name: "RAW + &JPEG".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("&RAW", KeepRaw),
                    MenuItem::action("&Camera JPEG", KeepJpeg),
                    MenuItem::action("&Both", KeepBoth),
                    MenuItem::separator(),
                    MenuItem::action("&Switch RAW and JPEG", ToggleVersion),
                ],
            }),
            MenuItem::separator(),
            MenuItem::action("&Copy Edits", CopyEdits),
            MenuItem::action("Copy &Edits…", CopyEditsChoosing),
            MenuItem::action("&Paste Edits", PasteEdits),
            MenuItem::action("Paste from Pre&vious", PastePrevious),
            MenuItem::separator(),
            MenuItem::action("&Duplicate", DuplicatePhoto),
            MenuItem::action("&Reset Edits", ResetEdits),
            MenuItem::separator(),
            MenuItem::action(trash, TrashPhoto),
            MenuItem::action("Delete Re&jected Photographs…", TrashRejected),
            MenuItem::separator(),
            MenuItem::action("Advance After Ra&ting", ToggleAdvance),
            MenuItem::separator(),
            MenuItem::submenu(Menu { name: menu_bar::FILTER.into(), disabled: false, items: vec![] }),
            MenuItem::action("C&lear Filter", ClearFilter),
        ],
    };
    let mut view_menu = Menu {
        name: "&View".into(),
        disabled: false,
        items: vec![
            MenuItem::action("&Film Strip", ToggleFilmstrip),
            MenuItem::action("F&olders", ToggleFolders),
            MenuItem::action("&Adjustments", ShowAdjustments),
            MenuItem::action("&Presets", ShowPresets),
            MenuItem::action("R&etouch", ShowRetouch),
            MenuItem::action("I&nspector", ToggleInspector),
            MenuItem::action("&Image Only", ToggleImageOnly),
            MenuItem::action("F&ull Screen", ToggleFullScreen),
            MenuItem::action(if library { "&Library" } else { "&Grid" }, ToggleGrid),
            MenuItem::submenu(Menu {
                name: "Sort &By".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("&Folder", OrderByFolder),
                    MenuItem::action("&Name", OrderByName),
                    MenuItem::action("Name, &Z to A", OrderByNameReversed),
                    MenuItem::action("Date Taken, &Oldest First", OrderOldestFirst),
                    MenuItem::action("Date Taken, Ne&west First", OrderNewestFirst),
                    MenuItem::action("&Highest Rated First", OrderHighestRated),
                    MenuItem::action("&Lowest Rated First", OrderLowestRated),
                ],
            }),
            MenuItem::action("C&ompare", ToggleCompare),
            MenuItem::action("S&plit Before/After", ToggleSplit),
            MenuItem::action("Sample Co&lour", ToggleSample),
            MenuItem::submenu(Menu {
                name: "Gui&des".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("&None", GuideNone),
                    MenuItem::separator(),
                    MenuItem::action("Rule of &Thirds", GuideThirds),
                    MenuItem::action("&Golden Ratio", GuideGolden),
                    MenuItem::action("&Centre Lines", GuideCentre),
                    MenuItem::action("&Diagonals", GuideDiagonals),
                    MenuItem::action("&Square Grid", GuideSquares),
                ],
            }),
            MenuItem::action("Show A&ll Controls", ToggleAllControls),
            MenuItem::separator(),
            MenuItem::action("Fi&t Photograph", ZoomFit),
            MenuItem::action("Actual &Size", ZoomActual),
            MenuItem::action("Toggle Fit / 100%", ToggleZoomFit),
            MenuItem::action("Zoom &In", ZoomIn),
            MenuItem::action("Zoom &Out", ZoomOut),
            MenuItem::separator(),
            MenuItem::action("&Rotate Clockwise", RotatePhoto),
            MenuItem::action("Flip &Horizontal", FlipPhoto),
            MenuItem::action("&Crop", ToggleCrop),
            MenuItem::separator(),
            MenuItem::submenu(Menu {
                name: "T&heme".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("&Darkroom", ThemeDarkroom),
                    MenuItem::action("&Contact Sheet", ThemeContactSheet),
                    MenuItem::action("&Light Table", ThemeLightTable),
                    MenuItem::action("Da&ylight", ThemeDaylight),
                    MenuItem::action("&Plain", ThemePlain),
                    MenuItem::action("Plain Dar&k", ThemePlainDark),
                ],
            }),
            MenuItem::submenu(Menu {
                name: "&Viewer Sheet".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("&Theme’s Own", SheetTheme),
                    MenuItem::action("&Darkroom", SheetDarkroom),
                    MenuItem::action("&Black", SheetBlack),
                    MenuItem::action("C&harcoal", SheetCharcoal),
                    MenuItem::action("&22% Grey", SheetGrey22),
                    MenuItem::action("&Middle Grey", SheetMiddleGrey),
                    MenuItem::action("&Light Grey", SheetLightGrey),
                    MenuItem::action("&Paper", SheetPaper),
                ],
            }),
        ],
    };
    // The Mac's View menu also turns the other way (⌥⌘R), as `MainMenu.swift`'s.
    if mac {
        let clockwise = view_menu.items.iter().position(|i| matches!(i, MenuItem::Action { action, .. } if action.as_any().is::<RotatePhoto>()));
        if let Some(at) = clockwise {
            view_menu.items.insert(at + 1, MenuItem::action("Rotate Counterclockwise", RotateCounterclockwise));
        }
    }
    // Platform menu bar order (`L12`): View before Photo on macOS (SwiftUI),
    // Photo before View on Windows/Linux (Win32).
    if mac {
        out.push(view_menu);
        out.push(photo_menu);
        out.push(Menu {
            name: "Window".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Minimize", WindowMinimize),
                MenuItem::action("Zoom", WindowZoom),
            ],
        });
        out.push(Menu {
            name: "Help".into(),
            disabled: false,
            items: vec![MenuItem::action("About Negs", AboutNegs)],
        });
    } else {
        out.push(photo_menu);
        out.push(view_menu);
        // Linux updates come with the distribution's packages.
        let items = if cfg!(windows) {
            vec![MenuItem::action("Check for &Updates…", CheckForUpdates), MenuItem::separator(), MenuItem::action("&About Negs", AboutNegs)]
        } else {
            vec![MenuItem::action("&About Negs", AboutNegs)]
        };
        out.push(Menu { name: "&Help".into(), disabled: false, items });
    }
    if mac {
        // The Mac's menus have no access keys.
        for menu in &mut out {
            strip_access_keys(menu);
        }
    }
    out
}

fn strip_access_keys(menu: &mut Menu) {
    menu.name = menu_bar::plain(&menu.name).0.into();
    for item in &mut menu.items {
        match item {
            MenuItem::Action { name, .. } => *name = menu_bar::plain(name).0.into(),
            MenuItem::Submenu(sub) => strip_access_keys(sub),
            _ => {}
        }
    }
}

fn cli_photo_arg() -> Option<PathBuf> {
    std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .find(|p| !p.to_string_lossy().starts_with('-'))
}

/// Photographs Finder hands Negs: buffered, since they may come before the
/// window that opens them.
#[cfg(target_os = "macos")]
fn finder_opens() -> &'static (async_channel::Sender<PathBuf>, async_channel::Receiver<PathBuf>) {
    static CHANNEL: std::sync::OnceLock<(async_channel::Sender<PathBuf>, async_channel::Receiver<PathBuf>)> = std::sync::OnceLock::new();
    CHANNEL.get_or_init(async_channel::unbounded)
}

/// `file:///Users/me/My%20Photo.jpg` → `/Users/me/My Photo.jpg`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn file_url_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    // `file://localhost/…` names this machine too.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        match (bytes[i], bytes.get(i + 1).copied().and_then(hex), bytes.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (byte, _, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(out).ok().map(PathBuf::from)
    }
}

/// The Wayland app id / X11 class: the desktop file's name, so the dock
/// and the window switcher show its icon (`linux/*.desktop`).
pub const LINUX_APP_ID: &str = "io.github.noahhaasis.negs";

fn main() {
    // The first launch after the SwiftUI app: its presets and settings come
    // over before anything reads the profile (`negs_app::mac_import`).
    #[cfg(target_os = "macos")]
    negs_app::mac_import::import_once(|| mac_defaults::read(negs_app::mac_import::MAC_KEYS));
    // Likewise the GTK Linux app's, which shared `~/.config/negs/session.json`
    // (`negs_app::gtk_import`).
    #[cfg(target_os = "linux")]
    negs_app::gtk_import::import_once();
    let startup = StartupReport::new();
    #[cfg(not(any(target_os = "macos", windows)))]
    theme_gpui::linux_ui_font::probe();
    let cli_path = cli_photo_arg();
    win::hold_lifetime_mutex();
    // One Negs: a second hands its photograph to the first and goes.
    if std::env::var_os("NEGS_ALLOW_MULTIPLE").is_none() {
        let absolute = cli_path.as_ref().map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()));
        if win::forward_to_running(absolute.as_deref()) {
            return;
        }
    }
    win::set_app_id();
    let (gpui_host, channels) = GpuiHost::new();
    host::register(gpui_host.clone());

    let mut startup = startup;
    // Closing the main window quits, on macOS too, where the app would
    // otherwise stay in the Dock with no window to bring back. Closing it
    // also closes Settings (`on_window_should_close` below).
    let application = crate::gpui_os::application().with_quit_mode(gpui::QuitMode::LastWindowClosed);
    startup.stamp("platform_ready");
    #[cfg(target_os = "macos")]
    application.on_open_urls(|urls| {
        for path in urls.iter().filter_map(|url| file_url_path(url)) {
            let _ = finder_opens().0.try_send(path);
        }
    });
    application.run(move |cx: &mut App| {
        let mut startup = startup;
        if let Err(err) = register_fonts(cx) {
            eprintln!("warning: could not register embedded Newsreader fonts: {err:#}");
        }
        startup.stamp("fonts_registered");
        // Grey edges, as on the Mac. GPUI 0.3 would follow Windows' ClearType
        // (and fontconfig), whose coloured edges tint the words around the
        // photograph.
        cx.set_text_rendering_mode(gpui::TextRenderingMode::Grayscale);
        #[cfg(not(any(target_os = "macos", windows)))]
        theme_gpui::warm_fonts(cx);
        bind_shortcuts(cx);
        install_menus(cx);
        cx.activate(true);
        // The thumbnails left for later while it was on follow at once.
        #[cfg(target_os = "macos")]
        thumbs::machine::on_low_power_change(|| host::post(|model| model.dirty |= negs_app::model::dirty::STRIP));

        // Where it was last time, if that's still on a display.
        let saved = Preferences::load();
        let displays: Vec<_> = cx.displays().iter().map(|d| d.bounds()).collect();
        // Inside the screen less the menu bar and the Dock (macOS): a window
        // reaching under the Dock hides the tray's foot (its index, Search).
        let wanted = size(px(1380.0), px(860.0));
        let area = place::visible_area();
        let bounds = match (place::from_prefs(saved.window, saved.window_pixels, &displays), area) {
            (Some(b), Some(area)) => place::fit(b, area),
            (Some(b), None) => b,
            (None, Some(area)) => place::centred(wanted, area),
            (None, None) => WindowBounds::centered(None, wanted, cx),
        };
        let options = WindowOptions {
            window_bounds: Some(bounds),
            window_min_size: Some(size(px(inspector::CANVAS_MIN_WIDTH), px(560.0))),
            titlebar: Some(TitlebarOptions {
                title: Some(SharedString::from("Negs")),
                appears_transparent: true,
                // Matches SwiftUI traffic lights (x=12, y=13 in the 38 pt band, `L6`).
                traffic_light_position: Some(Point::new(px(12.0), px(13.0))),
            }),
            app_id: Some(LINUX_APP_ID.to_string()),
            window_decorations: titlebar::window_decorations(),
            ..Default::default()
        };

        let host_for_win = gpui_host.clone();
        startup.stamp("window_opening");
        let opening = cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| {
                NegsApp::new(host_for_win, channels, cli_path, startup, window, cx)
            });
            let view_for_focus = view.clone();
            window.focus(&view_for_focus.read(cx).focus_handle(cx), cx);

            let view_for_close = view.clone();
            window.on_window_should_close(cx, move |window, cx| {
                let (allow, settings) = view_for_close.update(cx, |app, cx| {
                    if app.quit_needs_asking() {
                        app.request_quit(window, cx);
                        (false, None)
                    } else {
                        app.shutdown_cleanly();
                        (true, app.settings_window.take())
                    }
                });
                if allow {
                    if let Some(handle) = settings {
                        let _ = handle.update(cx, |_, w, _| w.remove_window());
                    }
                }
                allow
            });

            view
        });
        // Without a window nothing can close, so `LastWindowClosed` would
        // never quit: the process would stay, unseen and saying nothing.
        cx.spawn(async move |_| {
            opening.await.expect("failed to open Negs GPUI window");
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::file_url_path;
    use std::path::PathBuf;

    #[test]
    fn a_file_url_becomes_its_path() {
        assert_eq!(file_url_path("file:///Users/me/My%20Photo.jpg"), Some(PathBuf::from("/Users/me/My Photo.jpg")));
        assert_eq!(file_url_path("file://localhost/tmp/a.NEF"), Some(PathBuf::from("/tmp/a.NEF")));
        assert_eq!(file_url_path("file:///tmp/%C3%A9t%C3%A9/100%"), Some(PathBuf::from("/tmp/été/100%")));
        assert_eq!(file_url_path("https://getnegs.com/"), None);
        assert_eq!(file_url_path("file://server/share/a.jpg"), None);
    }
}
