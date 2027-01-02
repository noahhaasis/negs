//! Settings (⌘, / Ctrl+,): a window of its own, as on the Mac and Windows,
//! with the same four pages (`windows/src/ui/settings.rs`, `Settings.swift`):
//! Photographs, Speed, Upkeep and Look. It reads and changes the main
//! window's `NegsApp` through its entity, and redraws when that changes.

use gpui::{AnyElement, App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, WindowBounds, WindowHandle, WindowOptions, div, prelude::FluentBuilder, px, size};
use negs_app::lightroom::Kind;
use negs_app::state::FotufilmFilms;
use negs_app::theme::ThemeName;

use crate::NegsApp;
use crate::focus::{Ring, Stop};
use crate::crop_view::{hint, ink_rule, row_label, section};
use crate::theme_gpui::hex;
use crate::widgets::controls::{GUTTER, ROW_HEIGHT, render_outlined_button, render_tick_box};
use crate::sheet::ViewerSheet;
use negs_app::display_profile;

/// Display profile's Choose File… (not a stored value: a path is absolute).
const CHOOSE_PROFILE: &str = "choose…";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Photographs,
    Speed,
    Upkeep,
    Look,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Photographs, Tab::Speed, Tab::Upkeep, Tab::Look];
    pub fn title(self) -> &'static str {
        match self {
            Tab::Photographs => "Photographs",
            Tab::Speed => "Speed",
            Tab::Upkeep => "Upkeep",
            Tab::Look => "Look",
        }
    }
    /// As the Mac stores it (`settingsTab`); anything else is Photographs.
    pub fn parse(text: &str) -> Tab {
        Tab::ALL.into_iter().find(|t| t.title() == text).unwrap_or(Tab::Photographs)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    MatchNew,
    NegsBuilt,
    SeparateJpegs,
    JpegUntilEdited,
    Library,
    Sidecars,
    Previews,
    LimitPreview,
    LowMemory,
    AutoUpdates,
}

/// A list that opens under its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    NewFilm,
    NewPaper,
    Fotufilm,
    Sheet,
    DisplayProfile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Section(&'static str),
    Tick(&'static str, Tick),
    List(&'static str, List),
    Hint(Hint),
    Updates,
    Thumbnails,
    Lightroom(Kind),
    AppData,
    Themes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    Text(&'static str),
    NewPhotos,
    MatchNew,
    Pairing,
    JpegUntilEdited,
    Library,
    /// Why Use the Library waits, while it does.
    LibraryBusy,
    Sidecars,
    Theme,
    Lightroom(Kind),
    /// Why Remove All App Data waits, while it does.
    AppDataBusy,
    /// What the canvas converts to and where that came from, and a warning
    /// under it when the desktop may convert too.
    DisplayProfile,
}

/// Film's first choice: new photographs have none.
const NO_FILM: &str = "none";

const NEW_PHOTOS_NO_FILM: &str = "A photo you haven’t edited shows the camera’s own preview until you choose a film. Folders are ready at once; crop and adjustments wait for the film. Photos you’ve edited keep theirs.";
const MATCH_NEW: &str = "New photographs start with Prep › Match camera brightness on: a RAW develops about as bright as the camera's own preview, a JPEG or TIFF as the file itself.";
const MATCH_NEW_NO_FILM: &str = "A photograph that gets a film starts with Prep › Match camera brightness on, so it stays about as bright as the preview.";
const NEW_PHOTOS: &str = "A photo you haven’t edited opens with this film and paper, and its thumbnail shows them. Photos you’ve edited keep their own.";
const SEPARATE_JPEGS: &str = "A RAW and the camera’s JPEG of the same name, such as IMG_0412.CR3 and IMG_0412.JPG, are two photos.";
const PAIRED_JPEGS: &str = "A RAW and the camera’s JPEG of the same name, such as IMG_0412.CR3 and IMG_0412.JPG, are one photo: you choose which to keep, the JPEG goes to the Trash with it, and Original can show it. A JPEG you’ve already rated or edited stays a photo of its own.";
const PAIRED_JPEGS_WINDOWS: &str = "A RAW and the camera’s JPEG of the same name, such as IMG_0412.CR3 and IMG_0412.JPG, are one photo: you choose which to keep, the JPEG goes to the Recycle Bin with it, and Original can show it. A JPEG you’ve already rated or edited stays a photo of its own.";
const JPEG_UNTIL_EDITED: &str = "The grid shows the camera’s JPEG and an export copies it. Edit the photo and it’s the RAW, developed. Choose RAW, JPEG or Both yourself above the grid, or with J.";
const RAW_UNLESS_CHOSEN: &str = "An export develops the RAW. Choose RAW, JPEG or Both yourself above the grid, or with J.";
const SIDECARS_ON: &str = "Each photo remembers its own edits in a small file beside it, such as IMG_0412.CR3.negs, which travels with the folder. A photo you haven’t edited starts with the film and paper above, default Prep and Lab settings and no border; the Image Size and output colour stay.";
const SIDECARS_OFF: &str = "Ratings and edits won’t be saved. Reopening a photo starts from the defaults.";
const LIBRARY_ON: &str = "Import photographs from several folders and browse them together. Turn off to open one folder at a time.";
const LIBRARY_OFF: &str = "Negs opens one folder at a time. The photographs you imported are remembered for when you turn this on again.";
const LIGHTROOM_CLOUD: &str = "Open in Lightroom sends full-size 16-bit TIFFs. Each is deleted once Lightroom has copied it into its library, or after a week.";
const LIGHTROOM_CLASSIC: &str = "Lightroom Classic adds the TIFFs in “Negs for Lightroom” in Pictures where they are, so Negs never deletes them. Delete them only once Classic no longer needs them.";

/// Each page's rows, as the Windows app's (`settings::items`). Updates
/// show only where WinSparkle is configured (`updates.rs`).
pub fn rows(tab: Tab) -> Vec<Row> {
    match tab {
        Tab::Photographs => vec![
            Row::Section("Library"),
            Row::Tick("Use the Library", Tick::Library),
            Row::Hint(Hint::LibraryBusy),
            Row::Hint(Hint::Library),
            Row::Section("New photographs"),
            Row::List("Film", List::NewFilm),
            Row::List("Paper", List::NewPaper),
            Row::Hint(Hint::NewPhotos),
            Row::Tick("Match to camera brightness", Tick::MatchNew),
            Row::Hint(Hint::MatchNew),
            Row::Section("Films"),
            Row::List("Fotufilm films", List::Fotufilm),
            Row::Hint(Hint::Text("Films ported from Fotufilm. From datasheets hides the eight it models from sample photographs rather than the manufacturer’s data. Photos already using a hidden film keep it.")),
            Row::Tick("Show Negs-built films", Tick::NegsBuilt),
            Row::Hint(Hint::Text(negs_app::state::NEGS_BUILT_HINT)),
            Row::Section("RAW + JPEG"),
            Row::Tick("Show camera JPEGs separately", Tick::SeparateJpegs),
            Row::Hint(Hint::Pairing),
            Row::Tick("Use the JPEG until a photo is edited", Tick::JpegUntilEdited),
            Row::Hint(Hint::JpegUntilEdited),
            Row::Section("Edits"),
            Row::Tick("Save ratings and edits next to photos", Tick::Sidecars),
            Row::Hint(Hint::Sidecars),
        ],
        Tab::Speed => vec![
            Row::Section("Previews"),
            Row::Tick("Film, paper and preset previews", Tick::Previews),
            Row::Hint(Hint::Text("Show each film, paper and preset on your photograph. Turn off to use simple menus and lists on slower computers.")),
            Row::Tick("Limit preview to 12 MP", Tick::LimitPreview),
            Row::Hint(Hint::Text("Develops the preview faster on large photographs. Export keeps the full Image Size.")),
            Row::Section("Export"),
            Row::Tick("Use less memory for export", Tick::LowMemory),
            Row::Hint(Hint::Text("Develops the grain one colour at a time. Same result, less memory, longer export.")),
        ],
        Tab::Upkeep => {
            let mut rows = if crate::updates::configured() {
                vec![
                    Row::Section("Updates"),
                    Row::Tick("Automatically check for updates", Tick::AutoUpdates),
                    Row::Hint(Hint::Text("Updates are installed only when you choose to restart Negs.")),
                    Row::Updates,
                ]
            } else {
                vec![Row::Section("Updates"), Row::Updates, Row::Hint(Hint::Text("Install a release build to receive updates."))]
            };
            rows.extend([
                Row::Section("Thumbnails"),
                Row::Thumbnails,
                Row::Hint(Hint::Text("The strip and grid show each photograph as developed; the least recently shown are removed first. Emptied, the open folder’s are developed again in the background.")),
            ]);
            rows.push(Row::Section("Lightroom"));
            for kind in Kind::ALL {
                rows.push(Row::Lightroom(kind));
                rows.push(Row::Hint(Hint::Lightroom(kind)));
            }
            rows.extend([
                Row::Section("App data"),
                Row::AppData,
                Row::Hint(Hint::AppDataBusy),
                Row::Hint(Hint::Text("Removes settings, the saved editing session, and caches. Your original photographs and exported images are kept.")),
            ]);
            rows
        }
        Tab::Look => vec![
            Row::Section("Theme"),
            Row::Themes,
            Row::Hint(Hint::Theme),
            Row::Section("Viewer"),
            Row::List("Sheet", List::Sheet),
            Row::Hint(Hint::Text("The colour behind the photograph. Theme’s own follows the theme; a grey is fairer for judging a photograph. The caption and the label under it change their ink to suit.")),
            Row::List("Display profile", List::DisplayProfile),
            Row::Hint(Hint::DisplayProfile),
        ],
    }
}

pub fn ticked(model: &negs_app::model::Model, tick: Tick) -> bool {
    let prefs = &model.prefs;
    match tick {
        Tick::MatchNew => prefs.match_new_photos,
        Tick::NegsBuilt => prefs.show_negs_built_films,
        Tick::SeparateJpegs => prefs.library.separate_camera_jpegs,
        Tick::JpegUntilEdited => prefs.library.jpeg_until_edited(),
        Tick::Library => prefs.use_library,
        Tick::Sidecars => prefs.library.sidecars(),
        Tick::Previews => prefs.previews,
        Tick::LimitPreview => prefs.limits_preview(),
        Tick::LowMemory => prefs.low_memory_export,
        Tick::AutoUpdates => prefs.check_for_updates,
    }
}

fn set_tick(app: &mut NegsApp, tick: Tick, on: bool, cx: &mut Context<NegsApp>) {
    let model = &mut app.model;
    match tick {
        Tick::Library => crate::library_view::switch(app, on, cx),
        Tick::MatchNew => model.set_match_new_photos(on),
        Tick::NegsBuilt => model.set_show_negs_built_films(on),
        Tick::SeparateJpegs => model.set_separate_camera_jpegs(on),
        Tick::JpegUntilEdited => model.set_jpeg_until_edited(on),
        Tick::Sidecars => model.set_sidecars(on),
        Tick::Previews => model.set_previews(on),
        Tick::LimitPreview => model.set_limit_preview(on),
        Tick::LowMemory => model.set_low_memory_export(on),
        Tick::AutoUpdates => {
            crate::updates::set_automatic(on);
            model.prefs.check_for_updates = on;
            model.prefs.save();
        }
    }
}

pub fn hint_text(model: &negs_app::model::Model, theme: ThemeName, hint: Hint) -> &'static str {
    match hint {
        Hint::Text(text) => text,
        Hint::NewPhotos if model.new_photos_without_film() => NEW_PHOTOS_NO_FILM,
        Hint::NewPhotos => NEW_PHOTOS,
        Hint::MatchNew if model.new_photos_without_film() => MATCH_NEW_NO_FILM,
        Hint::MatchNew => MATCH_NEW,
        Hint::Pairing if model.prefs.library.separate_camera_jpegs => SEPARATE_JPEGS,
        Hint::Pairing if cfg!(target_os = "windows") => PAIRED_JPEGS_WINDOWS,
        Hint::Pairing => PAIRED_JPEGS,
        Hint::JpegUntilEdited if model.prefs.library.jpeg_until_edited() => JPEG_UNTIL_EDITED,
        Hint::JpegUntilEdited => RAW_UNLESS_CHOSEN,
        Hint::Library if model.prefs.use_library => LIBRARY_ON,
        Hint::Library => LIBRARY_OFF,
        Hint::Sidecars if model.prefs.library.sidecars() => SIDECARS_ON,
        Hint::Sidecars => SIDECARS_OFF,
        Hint::Theme => theme_hint(theme),
        Hint::Lightroom(Kind::Cloud) => LIGHTROOM_CLOUD,
        Hint::Lightroom(Kind::Classic) => LIGHTROOM_CLASSIC,
        Hint::AppDataBusy | Hint::LibraryBusy | Hint::DisplayProfile => "",
    }
}

/// "4.9 MB", as the Mac's `ByteCountFormatter` in its file style.
/// The line under the swatches: Darkroom is the default on every platform (L1).
pub fn theme_hint(theme: ThemeName) -> &'static str {
    match theme {
        ThemeName::Darkroom => "Warm black, cream ink and the yellow pencil. The default.",
        ThemeName::Plain => "Black on light grey in the system font, with plain blue marks. The easiest to read.",
        ThemeName::PlainDark => {
            if cfg!(target_os = "macos") {
                "Plain in macOS\u{2019}s dark greys: light words in the system font, blue marks."
            } else {
                "Plain in dark greys: light words in the system font, blue marks."
            }
        }
        other => other.hint(),
    }
}

pub fn byte_count(bytes: u64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    match unit {
        0 if bytes == 0 => "Zero KB".into(),
        0 => format!("{bytes} bytes"),
        1 => format!("{} KB", value.round()),
        _ => format!("{value:.1} {}", units[unit]),
    }
}

pub struct SettingsView {
    app: Entity<NegsApp>,
    focus: FocusHandle,
    open: Option<List>,
    /// The bytes each Lightroom's sent copies take, once measured.
    sent: [Option<u64>; 2],
    deleting: bool,
    /// The thumbnail cache's bytes, once measured, and while it empties.
    thumbnail_bytes: Option<u64>,
    emptying: bool,
    /// The page's height under the band, for the window to fit it.
    measured: f32,
    /// Keyboard focus among the page's controls (`focus.rs`).
    ring: Ring,
    /// The open list's option lit by ↑ ↓, when the keyboard opened it.
    lit: Option<usize>,
    /// The open list's scroll, to keep the lit option in view.
    options_scroll: gpui::ScrollHandle,
    /// The page on screen: the tab and open list. A tab or list that changes
    /// the page's height waits here until the window has its new height
    /// (`render`), so no frame shows it cut off or with a gap under it.
    shown: (Tab, Option<List>),
    /// The waiting page and its height, as `measured`, once laid out.
    next_height: Option<((Tab, Option<List>), f32)>,
    /// When the waiting page began to wait.
    waiting_since: Option<std::time::Instant>,
}

impl SettingsView {
    fn new(app: Entity<NegsApp>, cx: &mut Context<Self>) -> Self {
        cx.observe(&app, |_, _, cx| cx.notify()).detach();
        let shown = (Tab::parse(&app.read(cx).model.prefs.settings_tab), None);
        let mut view = SettingsView {
            app,
            focus: cx.focus_handle(),
            open: None,
            sent: [None, None],
            deleting: false,
            thumbnail_bytes: None,
            emptying: false,
            measured: 0.0,
            ring: Ring::default(),
            lit: None,
            options_scroll: gpui::ScrollHandle::new(),
            shown,
            next_height: None,
            waiting_since: None,
        };
        view.measure_sent(cx);
        view.measure_thumbnails(cx);
        view
    }

    fn measure_sent(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async { Kind::ALL.map(|k| negs_app::lightroom::size_of(&k.folder())) });
        cx.spawn(async move |this, cx| {
            let sizes = task.await;
            let _ = this.update(cx, |view, cx| {
                view.sent = sizes;
                cx.notify();
            });
        })
        .detach();
    }

    /// Thumbnails and kept develops together (`thumbnailCacheSize`).
    fn measure_thumbnails(&mut self, cx: &mut Context<Self>) {
        use negs_app::edited_store::{previews, renders, thumbnails};
        let task = cx.background_executor().spawn(async { thumbnails().size() + renders().size() + previews().size() });
        cx.spawn(async move |this, cx| {
            let bytes = task.await;
            let _ = this.update(cx, |view, cx| {
                view.thumbnail_bytes = Some(bytes);
                cx.notify();
            });
        })
        .detach();
    }

    /// Empty Thumbnail Cache (`emptyThumbnailCache`): the files go, and the
    /// open folder's are developed again; those on screen stay till then.
    fn empty_thumbnails(&mut self, cx: &mut Context<Self>) {
        use negs_app::edited_store::{previews, renders, thumbnails};
        if self.emptying {
            return;
        }
        self.emptying = true;
        cx.notify();
        let task = cx.background_executor().spawn(async {
            thumbnails().remove_all();
            renders().remove_all();
            previews().remove_all();
        });
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |view, cx| {
                view.change(cx, |app, _| {
                    app.thumbs.emptied();
                    app.model.forget_screens();
                    app.model.dirty |= negs_app::model::dirty::STRIP;
                });
                view.emptying = false;
                view.measure_thumbnails(cx);
            });
        })
        .detach();
    }

    /// Settings › Lightroom shows a kind that's installed, or has copies left.
    fn lightroom_shown(&self, kinds: &[Kind], kind: Kind) -> bool {
        kinds.contains(&kind) || self.sent[kind as usize].is_some_and(|b| b > 0)
    }

    fn change(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut NegsApp, &mut Context<NegsApp>)) {
        self.app.update(cx, |app, cx| {
            f(app, cx);
            app.after_model_update(cx);
            cx.notify();
        });
        cx.notify();
    }

/// One of a list's choices.
    fn choose(&mut self, list: List, id: String, cx: &mut Context<Self>) {
        self.open = None;
        self.lit = None;
        let picked = id.clone();
        self.change(cx, move |app, cx| match list {
            List::NewFilm if id == NO_FILM => app.model.set_new_photos_without_film(true),
            List::NewFilm => app.model.set_new_photo_film(&id),
            List::NewPaper => app.model.set_new_photo_paper(&id),
            List::Fotufilm => app.model.set_fotufilm_films(FotufilmFilms::from_key(&id)),
            List::Sheet => {
                if let Some(sheet) = ViewerSheet::ALL.into_iter().find(|s| s.key() == id) {
                    app.choose_sheet(sheet, cx);
                }
            }
            List::DisplayProfile if id == CHOOSE_PROFILE => {}
            List::DisplayProfile => app.choose_display_profile(display_profile::Choice::from_pref(&id)),
        });
        if list == List::DisplayProfile {
            if picked == CHOOSE_PROFILE {
                self.choose_profile_file(cx);
            } else {
                self.apply_display_profile(cx);
            }
        }
    }

    /// Display profile › Choose File…: a `.icc`/`.icm` profile.
    fn choose_profile_file(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from("Choose Display Profile")),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |view, cx| {
                        view.change(cx, |app, _| app.choose_display_profile(display_profile::Choice::File(path)));
                        view.apply_display_profile(cx);
                    });
                }
            }
        })
        .detach();
    }

    /// The main window converts to the profile just chosen: its canvas,
    /// tiles and thumbnails at once.
    fn apply_display_profile(&mut self, cx: &mut Context<Self>) {
        let app = self.app.clone();
        let main = app.read(cx).main_window;
        let _ = main.update(cx, |_, window, cx| {
            app.update(cx, |app, cx| {
                app.recheck_display_profile(window, cx);
                cx.notify();
            })
        });
        cx.notify();
    }

    fn clamped_height(content_h: f32, window: &Window, cx: &App) -> f32 {
        // Wayland compositors keep a floating window at the size they
        // configured, so on Linux Settings keeps the height it opened at
        // and its page scrolls (`LINUX_HEIGHT`).
        if FIXED_HEIGHT {
            return f32::from(window.viewport_size().height);
        }
        let want = (content_h + BAND).ceil();
        match crate::place::max_window_height(window, cx) {
            Some(max_h) => want.min((max_h - 24.0).max(320.0)).floor(),
            None => want,
        }
    }

    /// Shows the waiting page once the window has its height (the frame
    /// that draws the window at its new size draws the page in it), or
    /// after `PAGE_WAIT` if it never gets it.
    fn settle_page(&mut self, wanted: (Tab, Option<List>), window: &Window, cx: &mut Context<Self>) {
        if self.shown == wanted {
            self.next_height = None;
            self.waiting_since = None;
            return;
        }
        let have = f32::from(window.viewport_size().height);
        let fits = self.next_height.is_some_and(|(page, h)| page == wanted && (Self::clamped_height(h, window, cx) - have).abs() <= 1.0);
        let late = self.waiting_since.is_some_and(|t| t.elapsed() >= PAGE_WAIT);
        if fits || late {
            self.shown = wanted;
            self.next_height = None;
            self.waiting_since = None;
        } else if self.waiting_since.is_none() {
            self.waiting_since = Some(std::time::Instant::now());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PAGE_WAIT).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
    }

    fn tab(&self, cx: &App) -> Tab {
        Tab::parse(&self.app.read(cx).model.prefs.settings_tab)
    }

    fn show_tab(&mut self, t: Tab, cx: &mut Context<Self>) {
        self.open = None;
        self.lit = None;
        self.change(cx, |app, _cx| {
            app.model.prefs.settings_tab = t.title().into();
            app.model.prefs.save();
        });
    }

    /// The window's keys: Tab into the page and round it, as the inspector
    /// (`Settings.swift`, `sendEvent`); Space or Return on a control; an
    /// open list's ↑ ↓ and Return; Esc closes the list, then the window.
    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((k, shift)) = crate::focus::plain_key(e) else { return };
        let focused = self.ring.focused(window);
        let tab = self.tab(cx);
        // A list opened from the keyboard, its row focused.
        if let (Some(list), Some(Stop::Setting(i, _))) = (self.open, focused)
            && rows(tab).get(i) == Some(&Row::List(list_title(tab, list), list))
        {
            let (choices, ..) = list_choices(&self.app.read(cx).model, list);
            match k {
                "up" | "down" => {
                    let n = choices.len() as isize;
                    if n > 0 {
                        let at = self.lit.map_or(0, |l| l as isize + if k == "down" { 1 } else { -1 });
                        let lit = at.clamp(0, n - 1) as usize;
                        self.lit = Some(lit);
                        self.options_scroll.scroll_to_item(lit);
                    }
                    self.ring.mark_keyboard();
                    cx.notify();
                    return;
                }
                "space" | "enter" => {
                    if let Some((id, _)) = self.lit.and_then(|l| choices.get(l)).cloned() {
                        self.choose(list, id, cx);
                    }
                    return;
                }
                "tab" => {
                    self.open = None;
                    self.lit = None;
                }
                _ => {}
            }
        }
        match k {
            "escape" => {
                self.lit = None;
                if self.open.take().is_none() {
                    window.remove_window();
                }
            }
            "tab" | "up" | "down" | "left" | "right" => {
                if focused.is_some() || k == "tab" {
                    self.ring.navigate(focused, k, shift, window, cx);
                }
            }
            "space" | "enter" => {
                if let Some(stop) = focused {
                    self.activate(stop, tab, window, cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    /// Space or Return on a control: what a click on it does.
    fn activate(&mut self, stop: Stop, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        match stop {
            Stop::SettingsTab(i) => {
                if let Some(&t) = Tab::ALL.get(usize::from(i)) {
                    self.show_tab(t, cx);
                }
            }
            Stop::Setting(i, part) => match rows(tab).get(i).copied() {
                Some(Row::Tick(_, tick)) => {
                    let on = ticked(&self.app.read(cx).model, tick);
                    self.change(cx, move |app, cx| set_tick(app, tick, !on, cx));
                }
                Some(Row::List(_, list)) => {
                    if self.open == Some(list) {
                        self.open = None;
                        self.lit = None;
                    } else {
                        let (choices, chosen, _) = list_choices(&self.app.read(cx).model, list);
                        self.open = Some(list);
                        let lit = choices.iter().position(|(id, _)| *id == chosen).unwrap_or(0);
                        self.lit = Some(lit);
                        self.options_scroll.scroll_to_item(lit);
                    }
                }
                Some(Row::Thumbnails) => self.empty_thumbnails(cx),
                Some(Row::AppData) => {
                    if !self.app.read(cx).app_data_busy() {
                        self.app.update(cx, |app, cx| app.remove_app_data(cx));
                    }
                }
                Some(Row::Updates) if crate::updates::configured() => crate::updates::check(true),
                Some(Row::Lightroom(kind)) => self.delete_sent(kind, window, cx),
                Some(Row::Themes) => {
                    if let Some(&name) = ThemeName::ALL.get(usize::from(part)) {
                        self.change(cx, move |app, cx| app.set_theme(name, cx));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn delete_sent(&mut self, kind: Kind, _window: &mut Window, cx: &mut Context<Self>) {
        if self.deleting || self.app.read(cx).model.batch_running() {
            return;
        }
        let go = move |view: &mut SettingsView, cx: &mut Context<SettingsView>| {
            view.deleting = true;
            cx.notify();
            let task = cx.background_executor().spawn(async move { negs_app::lightroom::delete_sent(&kind.folder()) });
            cx.spawn(async move |this, cx| {
                task.await;
                let _ = this.update(cx, |view, cx| {
                    view.deleting = false;
                    view.measure_sent(cx);
                });
            })
            .detach();
        };
        if kind == Kind::Classic {
            let alert = crate::alert::Alert::new(
                "Delete the TIFFs sent to Lightroom Classic?",
                Some("Lightroom Classic may still use them: photos it added from “Negs for Lightroom” go missing there."),
                vec![crate::alert::Button::destructive("Delete"), crate::alert::Button::cancel("Cancel")],
            );
            let answer = self.app.update(cx, |app, cx| app.ask_front(alert, cx));
            cx.spawn(async move |this, cx| {
                if answer.recv().await.is_ok_and(|a| a.button == 0) {
                    let _ = this.update(cx, |view, cx| go(view, cx));
                }
            })
            .detach();
        } else {
            go(self, cx);
        }
    }

    /// Page `tab`'s rows, with `open`'s choices under its row. `live` is the
    /// page on screen; otherwise it is laid out only to be measured, its
    /// stops on a ring of their own (`render`).
    fn page(&self, tab: Tab, open: Option<List>, ring: &Ring, live: bool, window: &Window, cx: &Context<Self>) -> gpui::Div {
        let app = self.app.read(cx);
        let theme = app.theme.clone();
        let model = &app.model;
        let kinds = model.lightroom_kinds();
        let (paper, label, dim, line) = (theme.paper, theme.label, theme.dim, theme.line);
        let (value_font, value_size) = theme.serif_spec(14.5, 400.0, false);
        let app_data_wait = app.app_data_busy().then_some("Wait for the current save or export to finish before removing app data.");
        let library_wait = !crate::library_view::can_switch(app);
        let shown_kinds: Vec<Kind> = Kind::ALL.into_iter().filter(|k| self.lightroom_shown(&kinds, *k)).collect();
        let mut page = div().relative().flex().flex_col().flex_none().w(px(WIDTH));
        let mut in_section = false;
        for (i, row) in rows(tab).into_iter().enumerate() {
            let shown = match row {
                Row::Section("Lightroom") => !shown_kinds.is_empty(),
                Row::Hint(Hint::AppDataBusy) => app_data_wait.is_some(),
                Row::Hint(Hint::LibraryBusy) => library_wait,
                Row::Lightroom(k) | Row::Hint(Hint::Lightroom(k)) => shown_kinds.contains(&k),
                _ => true,
            };
            if !shown {
                continue;
            }
            let el: AnyElement = match row {
                Row::Section(title) => {
                    let head = section(title, !in_section, &theme, window);
                    in_section = true;
                    head
                }
                Row::Hint(h @ (Hint::AppDataBusy | Hint::LibraryBusy)) => {
                    // A reason, in `label` (`HintText(reason:)`).
                    let (font, size_) = theme.serif_spec(13.0, 400.0, true);
                    let reason = if h == Hint::LibraryBusy { "Finish the current import, move or crop first." } else { app_data_wait.unwrap_or_default() };
                    div().w_full().px(px(GUTTER)).pb(px(7.0)).font(font).text_size(px(size_)).line_height(px(13.5)).text_color(label).child(reason).into_any_element()
                }
                Row::Hint(Hint::DisplayProfile) => {
                    let profile = &app.canvas.display_profile;
                    div()
                        .flex()
                        .flex_col()
                        .child(hint(profile.label.clone(), false, &theme))
                        .when_some(profile.note, |d, note| d.child(hint(note, true, &theme)))
                        .into_any_element()
                }
                Row::Hint(h) => hint(hint_text(model, theme.name, h), h == Hint::Lightroom(Kind::Classic), &theme),
                Row::Thumbnails => button_row(
                    figure_text(None, self.thumbnail_bytes.map_or_else(|| "…".to_string(), byte_count), Some("of 1 GB"), &theme),
                    {
                        let can = !self.emptying && self.thumbnail_bytes.is_some_and(|b| b > 0);
                        let look = can.then(|| ring.look(Stop::Setting(i, 0), None, paper, window, cx));
                        let button = render_outlined_button("settings-empty-thumbnails", "Empty Thumbnail Cache", can, None, &theme, cx, |view: &mut SettingsView, _w, cx| view.empty_thumbnails(cx));
                        stop(look, button)
                    },
                ),
                Row::AppData => {
                    let app_entity = self.app.clone();
                    let look = app_data_wait.is_none().then(|| ring.look(Stop::Setting(i, 0), None, paper, window, cx));
                    button_row(
                        div().into_any_element(),
                        stop(
                            look,
                            render_outlined_button("settings-remove-app-data", "Remove All App Data and Quit…", app_data_wait.is_none(), None, &theme, cx, move |_: &mut SettingsView, _window, cx| {
                                app_entity.update(cx, |app, cx| app.remove_app_data(cx));
                            }),
                        ),
                    )
                }
                Row::Tick(title, Tick::Library) if library_wait => div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(ROW_HEIGHT))
                    .px(px(GUTTER))
                    .opacity(negs_app::theme::DISABLED_OPACITY)
                    .child(row_label(title, false, &theme).flex_1())
                    .child(render_tick_box(format!("settings-box-{i}").into(), ticked(model, Tick::Library), false, &theme, cx, |_: &mut SettingsView, _, _, _| {}))
                    .into_any_element(),
                Row::Tick(title, tick) => {
                    let on = ticked(model, tick);
                    let group: SharedString = format!("settings-tick-{i}").into();
                    let look = ring.look(Stop::Setting(i, 0), None, paper, window, cx);
                    look.wrap(div()
                        .id(("settings-tick", i))
                        .group(group.clone())
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(ROW_HEIGHT))
                        .px(px(GUTTER))
                        .cursor_pointer()
                        .child(row_label(title, false, &theme).flex_1().group_hover(group, move |s| s.text_color(paper)))
                        .child(render_tick_box(format!("settings-box-{i}").into(), on, false, &theme, cx, |_: &mut SettingsView, _, _, _| {}))
                        .on_click(cx.listener(move |view, _, _w, cx| view.change(cx, move |app, cx| set_tick(app, tick, !on, cx)))))
                }
                Row::List(title, List::NewPaper) if model.new_photos_without_film() => div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .h(px(ROW_HEIGHT))
                    .px(px(GUTTER))
                    .child(row_label(title, false, &theme).flex_1())
                    .child(div().font(value_font.clone()).text_size(px(value_size)).text_color(dim).child("Comes with the film"))
                    .into_any_element(),
                Row::List(title, List::NewPaper) if model.new_photo_film_is_slide() => {
                    // A slide is scanned, without a paper: struck through.
                    let name = model.new_photo_paper_choices().into_iter().find(|(id, _)| *id == model.new_photo_stocks().1).map(|(_, n)| n).unwrap_or_default();
                    let (plain, accent) = (theme.tokens.plain, theme.accent);
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            div().flex().items_center().gap(px(8.0)).h(px(ROW_HEIGHT)).px(px(GUTTER)).child(row_label(title, false, &theme).flex_1()).child(
                                div()
                                    .relative()
                                    .font(value_font.clone())
                                    .text_size(px(value_size))
                                    .text_color(dim)
                                    .child(name)
                                    .child(
                                        gpui::canvas(
                                            |_b, _w, _cx| {},
                                            move |b: Bounds<gpui::Pixels>, (), window, _cx| {
                                                let r = Bounds { origin: gpui::point(b.origin.x, b.origin.y + b.size.height * 0.5 - px(1.5)), size: size(b.size.width, px(5.0)) };
                                                crate::marks_gpui::paint_pencil(window, r, plain, 1.8, accent);
                                            },
                                        )
                                        .absolute()
                                        .inset_0(),
                                    ),
                            ),
                        )
                        .child(hint("not printed — scanning the film", false, &theme))
                        .into_any_element()
                }
                Row::List(title, List::DisplayProfile) if cfg!(target_os = "macos") => {
                    // On macOS GPUI renders into a Display P3 CAMetalLayer and
                    // macOS converts once to the active monitor configured in
                    // System Settings › Displays, so there is no override picker.
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .h(px(ROW_HEIGHT))
                        .px(px(GUTTER))
                        .child(row_label(title, false, &theme).flex_1())
                        .child(div().font(value_font.clone()).text_size(px(value_size)).text_color(dim).child("Display P3"))
                        .into_any_element()
                }
                Row::List(title, list) => {
                    let (choices, chosen, enabled) = list_choices(model, list);
                    let shown_name = choices.iter().find(|(id, _)| *id == chosen).map(|(_, n)| n.clone()).unwrap_or_else(|| "—".into());
                    let open = open == Some(list);
                    let group: SharedString = format!("settings-list-{i}").into();
                    // `ChoiceRow`: the label, then the value in the serif and ⌄.
                    let look = enabled.then(|| ring.look(Stop::Setting(i, 0), None, paper, window, cx));
                    let mut el = div().flex().flex_col().child(stop(
                        look,
                        div()
                            .id(("settings-list", i))
                            .group(group.clone())
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .h(px(ROW_HEIGHT))
                            .px(px(GUTTER))
                            .when(!enabled, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
                            .child(row_label(title, open, &theme).flex_1().group_hover(group, move |s| s.text_color(paper)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(div().min_w_0().font(value_font.clone()).text_size(px(value_size)).text_color(paper).map(crate::theme_gpui::one_line).child(shown_name))
                                    .child(crate::widgets::controls::render_caret(if open { paper } else { dim })),
                            )
                            .when(enabled, |d| {
                                d.cursor_pointer().on_click(cx.listener(move |view, _, _w, cx| {
                                    view.open = if view.open == Some(list) { None } else { Some(list) };
                                    view.lit = None;
                                    cx.notify();
                                }))
                            }),
                    ));
                    if open {
                        // The choices under the row, as a menu would list them.
                        let (option_font, option_size) = theme.serif_spec(14.0, 400.0, false);
                        let mut options = div()
                            .id(("settings-options", i))
                            .mx(px(GUTTER))
                            .mb(px(6.0))
                            .py(px(4.0))
                            .max_h(px(240.0))
                            .overflow_y_scroll()
                            .when(live, |d| d.track_scroll(&self.options_scroll))
                            .flex()
                            .flex_col()
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(line)
                            .bg(hex(theme.tokens.hex.bg))
                            .shadow_md();
                        for (j, (id, name)) in choices.into_iter().enumerate() {
                            let on = id == chosen;
                            let lit = live && self.lit == Some(j);
                            // None stands apart from the films.
                            let apart = list == List::NewFilm && id == NO_FILM;
                            options = options.child(
                                div()
                                    .id(("settings-option", j))
                                    .when(apart, |d| d.border_b_1().border_color(line))
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .h(px(24.0))
                                    .px(px(10.0))
                                    .cursor_pointer()
                                    .when(lit, |d| d.bg(theme.subtle_hover))
                                    .hover(|s| s.bg(theme.subtle_hover))
                                    .child(div().w(px(10.0)).text_size(px(11.0)).text_color(label).child(if on { "✓" } else { "" }))
                                    .child(div().font(option_font.clone()).text_size(px(option_size)).text_color(if on { paper } else { label }).map(crate::theme_gpui::one_line).child(name))
                                    .on_click(cx.listener(move |view, _, _w, cx| view.choose(list, id.clone(), cx))),
                            );
                        }
                        el = el.child(options);
                    }
                    el.into_any_element()
                }
                Row::Updates if crate::updates::configured() => button_row(
                    crate::updates::last_check().map_or_else(|| div().into_any_element(), |when| figure_text(Some("Last checked"), when, None, &theme)),
                    stop(Some(ring.look(Stop::Setting(i, 0), None, paper, window, cx)), render_outlined_button("settings-check-updates", "Check for Updates…", true, None, &theme, cx, |_: &mut SettingsView, _w, _cx| crate::updates::check(true))),
                ),
                Row::Updates => div().flex().items_center().min_h(px(ROW_HEIGHT)).px(px(GUTTER)).child(row_label("Updates are not configured for this build.", false, &theme)).into_any_element(),
                Row::Lightroom(kind) => {
                    let bytes = self.sent[kind as usize];
                    let can = !self.deleting && !model.batch_running() && bytes.is_some_and(|b| b > 0);
                    let lead = (shown_kinds.len() > 1).then(|| kind.title());
                    let title = if self.deleting { "Deleting…" } else if kind == Kind::Classic { "Delete Copies…" } else { "Delete Sent Copies" };
                    button_row(
                        figure_text(lead, bytes.map_or_else(|| "…".to_string(), byte_count), Some("sent"), &theme),
                        stop(
                            can.then(|| ring.look(Stop::Setting(i, 0), None, paper, window, cx)),
                            render_outlined_button(format!("settings-delete-sent-{i}"), title, can, None, &theme, cx, move |view: &mut SettingsView, window, cx| view.delete_sent(kind, window, cx)),
                        ),
                    )
                }
                Row::Themes => {
                    // Three to a row, the chosen one ringed in the pencil.
                    let mut grid = div().flex().flex_col().gap(px(12.0)).px(px(GUTTER)).pt(px(12.0)).pb(px(8.0));
                    for (line_no, row_names) in ThemeName::ALL.chunks(3).enumerate() {
                        let mut line_el = div().flex().items_start().gap(px(12.0));
                        for (k, name) in row_names.iter().enumerate() {
                            let name = *name;
                            // The swatches of a line are a row of choices: ← → stay in it.
                            let look = ring.look(Stop::Setting(i, (line_no * 3 + k) as u8), Some(line_no), paper, window, cx);
                            let t = crate::theme_gpui::GpuiTheme::from_name(name);
                            let on = name == theme.name;
                            let (name_font, name_size) = theme.serif_spec(14.0, if on { 700.0 } else { 400.0 }, false);
                            let group: SharedString = format!("settings-theme-{}", name.key()).into();
                            let (plain, accent) = (theme.tokens.plain, theme.accent);
                            line_el = line_el.child(look.wrapper(
                                div()
                                    .id(group.clone())
                                    .group(group.clone())
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(7.0))
                                    .cursor_pointer()
                                    .tooltip(crate::tooltip::tip(theme_hint(name), &theme))
                                    .child(div().relative().child(theme_miniature(&t, 62.0)).when(on, |d| {
                                        d.child(
                                            gpui::canvas(
                                                |_b, _w, _cx| {},
                                                move |b: Bounds<gpui::Pixels>, (), window, _cx| {
                                                    crate::marks_gpui::paint_ring(window, b, negs_marks::Radii::BOX, -1.0, plain, accent);
                                                },
                                            )
                                            .absolute()
                                            .left(px(-7.0))
                                            .right(px(-7.0))
                                            .top(px(-6.0))
                                            .bottom(px(-6.0)),
                                        )
                                    }))
                                    .child(
                                        div()
                                            .font(name_font)
                                            .text_size(px(name_size))
                                            // SwiftUI's line, not GPUI's 1.618.
                                            .line_height(px(name_size * 1.25))
                                            .text_color(if on { paper } else { dim })
                                            .when(!on, |d| d.group_hover(group, move |s| s.text_color(label)))
                                            .child(name.title()),
                                    )
                                    .on_click(cx.listener(move |view, _, _w, cx| view.change(cx, move |app, cx| app.set_theme(name, cx)))),
                                true,
                            ).flex_1().min_w_0());
                        }
                        for _ in row_names.len()..3 {
                            line_el = line_el.child(div().flex_1());
                        }
                        grid = grid.child(line_el);
                    }
                    grid.into_any_element()
                }
            };
            page = page.child(el);
        }
        if in_section {
            page = page.child(ink_rule(&theme));
        }
        page
    }
}

/// `el` as a stop, when it takes input.
fn stop(look: Option<crate::focus::Look>, el: impl IntoElement) -> AnyElement {
    match look {
        Some(look) => look.wrap(el),
        None => el.into_any_element(),
    }
}

/// The title `list` has on page `tab`.
fn list_title(tab: Tab, list: List) -> &'static str {
    rows(tab).into_iter().find_map(|r| match r {
        Row::List(title, l) if l == list => Some(title),
        _ => None,
    }).unwrap_or("")
}

/// A list's choices (id, name), the chosen id, and whether it takes input.
fn list_choices(model: &negs_app::model::Model, list: List) -> (Vec<(String, String)>, String, bool) {
    match list {
        List::NewFilm => {
            let mut films = model.new_photo_film_choices();
            let any = !films.is_empty();
            films.insert(0, (NO_FILM.to_string(), "None".to_string()));
            let chosen = if model.new_photos_without_film() { NO_FILM.to_string() } else { model.new_photo_stocks().0 };
            (films, chosen, any)
        }
        List::NewPaper => {
            let papers = model.new_photo_paper_choices();
            let any = !papers.is_empty();
            (papers, model.new_photo_stocks().1, any)
        }
        List::Fotufilm => (
            FotufilmFilms::ALL.iter().map(|f| (f.key().to_string(), f.title().to_string())).collect(),
            FotufilmFilms::from_key(&model.prefs.fotufilm_films).key().to_string(),
            true,
        ),
        List::Sheet => (ViewerSheet::ALL.iter().map(|s| (s.key().to_string(), s.title().to_string())).collect(), crate::sheet::from_prefs(&model.prefs).key().to_string(), true),
        List::DisplayProfile => {
            let chosen = model.prefs.display_profile.clone();
            let mut choices = vec![(String::new(), "Automatic".to_string()), (display_profile::SRGB_KEY.to_string(), "sRGB".to_string())];
            if let display_profile::Choice::File(path) = display_profile::Choice::from_pref(&chosen) {
                let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| chosen.clone());
                choices.push((chosen.clone(), name));
            }
            choices.push((CHOOSE_PROFILE.to_string(), "Choose File…".to_string()));
            (choices, chosen, true)
        }
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// Settings' width (`SettingsWindowController.width`); the height fits the page.
const WIDTH: f32 = 440.0;
/// Linux: Settings' height, never changed (`clamped_height`), less on a
/// short screen. Tall enough for most pages.
const LINUX_HEIGHT: f32 = 780.0;
const FIXED_HEIGHT: bool = cfg!(not(any(target_os = "macos", windows)));
/// The title band over the tabs (`Theme.Size.titleBar`).
const BAND: f32 = 38.0;
/// The longest a page waits for the window's new height.
const PAGE_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// A figure in the serif with words before or after it in dim italic
/// (`FigureText`): "*Last checked* 10 Nov 2026, 21:14", "4.9 MB *sent*".
fn figure_text(lead: Option<&str>, figure: String, trail: Option<&str>, theme: &crate::theme_gpui::GpuiTheme) -> AnyElement {
    let (italic, size_) = theme.serif_spec(14.5, 400.0, true);
    let (upright, _) = theme.serif_spec(14.5, 400.0, false);
    div()
        .flex()
        .items_baseline()
        .gap(px(5.0))
        .whitespace_nowrap()
        .text_size(px(size_))
        .when_some(lead, |d, l| d.child(div().font(italic.clone()).text_color(theme.dim).child(l.to_string())))
        .child(div().font(upright).text_color(theme.paper).child(figure))
        .when_some(trail, |d, t| d.child(div().font(italic).text_color(theme.dim).child(t.to_string())))
        .into_any_element()
}

/// Words at the row's start and an outlined button at its end (`ButtonRow`).
fn button_row(lead: AnyElement, button: AnyElement) -> AnyElement {
    div().flex().items_center().justify_between().gap(px(8.0)).min_h(px(ROW_HEIGHT)).px(px(GUTTER)).child(lead).child(button).into_any_element()
}

/// The window in a theme's colours, `height` tall (`ThemeMiniature`, 62 in
/// Settings, 52 in the welcome card).
pub(crate) fn theme_miniature(t: &crate::theme_gpui::GpuiTheme, height: f32) -> AnyElement {
    // The sheet's height: the whole less the title band, the strip and the edges.
    let sheet_height = height - 22.0;
    let bg = hex(t.tokens.hex.bg);
    let picture = || gpui::linear_gradient(180.0, gpui::linear_color_stop(gpui::rgb(0x8cadc7), 0.0), gpui::linear_color_stop(gpui::rgb(0xdbbd8f), 1.0));
    let capsule = |w: f32, h: f32, c: gpui::Hsla| div().w(px(w)).h(px(h)).rounded_full().bg(c);
    let mut strip = div().flex().gap(px(2.0)).pt(px(2.0)).h(px(13.0)).bg(t.film);
    for i in 0..4 {
        strip = strip.child(
            div()
                .flex()
                .flex_col()
                .gap(px(1.0))
                .child(div().w(px(15.0)).flex_1().bg(picture()).opacity(if i == 1 || t.tokens.plain { 1.0 } else { 0.45 }))
                .child(div().w(px(15.0)).h(px(1.5)).when(i == 1, |d| d.bg(hex(t.tokens.film.accent)))),
        );
    }
    let sheet = div()
        .relative()
        .flex_1()
        .bg(bg)
        .child(div().absolute().left(px(8.0)).top(px(3.0)).w(px(40.0)).h(px(sheet_height - 13.0)).bg(picture()))
        .child(div().absolute().left(px(8.0)).top(px(sheet_height - 7.0)).flex().gap(px(3.0)).child(capsule(20.0, 2.5, t.paper)).child(capsule(14.0, 2.5, t.dim)));
    let mut panel = div()
        .w(px(30.0))
        .flex()
        .flex_col()
        .gap(px(4.0))
        .px(px(5.0))
        .pt(px(6.0))
        .bg(t.panel)
        .border_l_1()
        .border_t_1()
        .border_color(t.line)
        .child(div().relative().child(capsule(15.0, 3.0, t.paper)).child(div().absolute().left_0().w(px(15.0)).top(px(3.5)).h(px(1.2)).bg(t.accent)));
    for w in [0.7, 1.0, 0.6] {
        panel = panel.child(capsule(20.0 * w, 2.0, t.label.opacity(0.7)));
    }
    div()
        .h(px(height))
        .w_full()
        .flex()
        .flex_col()
        .rounded(px(4.0))
        .overflow_hidden()
        .border_1()
        .border_color(t.line)
        .child(div().h(px(7.0)).bg(bg))
        .child(div().flex_1().flex().child(div().flex_1().flex().flex_col().child(sheet).child(strip)).child(panel))
        .into_any_element()
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ring.begin_frame();
        let wanted = (self.tab(cx), self.open);
        self.settle_page(wanted, window, cx);
        let shown = self.shown;
        let app = self.app.read(cx);
        let theme = app.theme.clone();
        // The tab word follows the page.
        let tab = shown.0;
        let (paper, line) = (theme.paper, theme.line);

        // The title band: "Settings" in serif 15 600 after the traffic
        // lights (off the Mac a strip to drag by, with Close).
        let (title_font, title_size) = theme.serif_spec(15.0, 600.0, false);
        let close_left = crate::titlebar::caption_buttons(&theme, window, crate::titlebar::Side::Left, true);
        let title_pad = if cfg!(target_os = "macos") { 88.0 } else if close_left.is_some() { 6.0 } else { 16.0 };
        let band = div()
            .flex()
            .items_center()
            .h(px(BAND))
            .flex_none()
            .bg(hex(theme.tokens.hex.bg))
            .children(close_left)
            .child(
                div()
                    .id("settings-titlebar-drag")
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .pl(px(title_pad))
                    .when(!cfg!(target_os = "macos"), crate::titlebar::drag_area)
                    .font(title_font)
                    .text_size(px(title_size))
                    .text_color(paper)
                    .child("Settings"),
            )
            .children(crate::titlebar::caption_buttons(&theme, window, crate::titlebar::Side::Right, true));

        // The tabs: the inspector's serif words, the pencil under the chosen one.
        // 5 over them, not SwiftUI's 8: GPUI's taller line puts the words 3 lower.
        let mut tabs = div().flex().items_baseline().gap(px(24.0)).px(px(GUTTER)).pt(px(5.0)).h(px(50.0)).flex_none().border_b_1().border_color(line);
        for (ti, t) in Tab::ALL.into_iter().enumerate() {
            let look = self.ring.look(Stop::SettingsTab(ti as u8), None, paper, window, cx);
            tabs = tabs.child(
                look.wrap(
                    div()
                        .id(SharedString::from(format!("settings-tab-{}", t.title())))
                        .cursor_pointer()
                        .child(crate::inspector::render_tab_word(t.title(), t == tab, &theme, window))
                        .on_click(cx.listener(move |view, _, _w, cx| view.show_tab(t, cx))),
                ),
            );
        }

        let mut page = self.page(shown.0, shown.1, &self.ring, true, window, cx);
        // The page to come, laid out unseen under the one on screen, for the
        // window to take its height first. Its stops are a ring of their own.
        let waiting = shown != wanted;
        let next_page = waiting.then(|| {
            let entity = cx.entity();
            let next = self.page(wanted.0, wanted.1, &Ring::default(), false, window, cx).child(
                gpui::canvas(
                    move |b, window, cx| {
                        let h = f32::from(b.size.height) + 50.0;
                        entity.update(cx, |view, _| view.next_height = Some((wanted, h)));
                        let want = SettingsView::clamped_height(h, window, cx);
                        if (want - f32::from(window.viewport_size().height)).abs() > 1.0 {
                            window.resize(size(px(WIDTH), px(want)));
                        } else {
                            // Already the right height: show it in the next frame.
                            window.on_next_frame(move |_, cx| entity.update(cx, |_, cx| cx.notify()));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
            div().id("settings-next-page").absolute().top_0().left_0().invisible().child(next)
        });
        // Measures the page for the window's height.
        let entity = cx.entity();
        page = page.child(
            gpui::canvas(
                // The window fits the page, its top edge kept
                // (`fit(contentHeight:)`): resized as the page is laid out,
                // not at the next render, which waits for another event.
                move |b, window, cx| {
                    let h = f32::from(b.size.height) + 50.0;
                    let changed = entity.update(cx, |view, _| {
                        let changed = (view.measured - h).abs() > 0.5;
                        view.measured = h;
                        changed
                    });
                    let want = SettingsView::clamped_height(h, window, cx);
                    if changed && !waiting && (want - f32::from(window.viewport_size().height)).abs() > 1.0 {
                        window.resize(size(px(WIDTH), px(want)));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );

        // A focused control not drawn now (another page) gives the keys back.
        self.ring.settle(&self.focus, window, cx);
        div()
            .id("settings-root")
            .track_focus(&self.focus)
            .key_context("Settings")
            .on_key_down(cx.listener(|view, e: &KeyDownEvent, window, cx| view.key(e, window, cx)))
            // Any press hides the focus box; a control that had the keys gives them back.
            .capture_any_mouse_down(cx.listener(|view, _: &gpui::MouseDownEvent, window, cx| {
                view.ring.mouse_down(&view.focus, window, cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.panel)
            .text_color(paper)
            .font_family(theme.ui_family.clone())
            // First, so the page on screen is drawn, and hit, over it.
            .children(next_page)
            .child(band)
            .child(tabs)
            // A column, the page `flex_none`: it keeps its own height, so the window
            // shrinks to a shorter page as well as growing to a taller one.
            .child(div().id("settings-body").flex().flex_col().flex_1().min_h_0().overflow_y_scroll().child(page))
    }
}

thread_local! {
    /// Between asking GPUI for the window and getting it: a second press then
    /// would open a second Settings.
    static OPENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Opens Settings, or brings it to the front. The window opens after this
/// update (GPUI opens windows on a later turn of the loop), and its view reads
/// the app.
pub fn open(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if let Some(handle) = app.settings_window
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    if OPENING.replace(true) {
        return;
    }
    let entity = cx.entity();
    cx.defer(move |cx| {
        let height = if FIXED_HEIGHT {
            let screen = cx.primary_display().map_or(LINUX_HEIGHT + 80.0, |d| f32::from(d.bounds().size.height));
            LINUX_HEIGHT.min(screen - 80.0).max(400.0)
        } else {
            640.0
        };
        let bounds = Bounds::centered(None, size(px(WIDTH), px(height)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            is_resizable: false,
            titlebar: Some(gpui::TitlebarOptions { title: Some(SharedString::from("Settings")), appears_transparent: true, traffic_light_position: Some(gpui::Point::new(px(14.0), px(12.0))) }),
            app_id: Some(crate::LINUX_APP_ID.to_string()),
            window_decorations: crate::titlebar::window_decorations(),
            // On Linux a child of the main window (`xdg_toplevel.set_parent`),
            // which tiling compositors (Hyprland, Sway) float as a dialog
            // instead of tiling it beside the photograph.
            kind: if cfg!(any(target_os = "macos", windows)) { gpui::WindowKind::Normal } else { gpui::WindowKind::Floating },
            ..Default::default()
        };
        let app_entity = entity.clone();
        let opening = cx.open_window(options, move |window, cx| {
            // GPUI on Linux doesn't pass the options' title on: without
            // this GNOME's Overview and Alt+Tab show it untitled.
            window.set_window_title("Settings");
            let view = cx.new(|cx| SettingsView::new(app_entity, cx));
            window.focus(&view.read(cx).focus.clone(), cx);
            view
        });
        cx.spawn(async move |cx| {
            let handle: Option<WindowHandle<SettingsView>> = opening.await.ok();
            OPENING.set(false);
            entity.update(cx, |app, _| app.settings_window = handle);
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_hold_the_windows_apps_sections() {
        let sections = |tab| rows(tab).into_iter().filter_map(|r| if let Row::Section(s) = r { Some(s) } else { None }).collect::<Vec<_>>();
        assert_eq!(sections(Tab::Photographs), ["Library", "New photographs", "Films", "RAW + JPEG", "Edits"]);
        assert_eq!(sections(Tab::Speed), ["Previews", "Export"]);
        assert_eq!(sections(Tab::Upkeep), ["Updates", "Thumbnails", "Lightroom", "App data"]);
        assert_eq!(sections(Tab::Look), ["Theme", "Viewer"]);
        assert_eq!(Tab::parse("Look"), Tab::Look);
        assert_eq!(Tab::parse("nonsense"), Tab::Photographs);
    }

    /// Reads only: the setters save the preferences, and `negs-app`'s
    /// test-profile guard isn't compiled into this crate's tests.
    #[test]
    fn ticks_read_the_preferences() {
        let mut prefs = negs_app::session::Preferences::default();
        prefs.match_new_photos = true;
        prefs.low_memory_export = false;
        prefs.show_negs_built_films = true;
        let model = negs_app::model::Model::new(prefs);
        assert!(ticked(&model, Tick::MatchNew));
        assert!(!ticked(&model, Tick::LowMemory));
        assert!(ticked(&model, Tick::NegsBuilt));
    }

    #[test]
    fn new_photographs_film_starts_with_none() {
        let stock = |id: &str, name: &str, paper| negs_app::state::Stock {
            id: id.into(),
            name: name.into(),
            paper,
            positive: false,
            bw: false,
            target: String::new(),
            times: vec![],
            grain: serde_json::Value::Null,
            fotufilm: false,
            manufacturer_data: false,
            negs_built: false,
            cine_print: false,
        };
        let mut prefs = negs_app::session::Preferences::default();
        prefs.library.new_photo_film = Some("gold".into());
        let mut model = negs_app::model::Model::new(prefs);
        model.stocks = vec![stock("gold", "Kodak Gold 200", false), stock("endura", "Kodak Endura", true)];
        let (choices, chosen, enabled) = list_choices(&model, List::NewFilm);
        assert_eq!((choices[0].1.as_str(), choices[1].0.as_str(), chosen.as_str(), enabled), ("None", "gold", "gold", true));
        assert_eq!(hint_text(&model, ThemeName::Darkroom, Hint::NewPhotos), NEW_PHOTOS);
        model.prefs.library.new_photos_without_film = true;
        assert_eq!(list_choices(&model, List::NewFilm).1, NO_FILM);
        assert_eq!(hint_text(&model, ThemeName::Darkroom, Hint::NewPhotos), NEW_PHOTOS_NO_FILM);
        assert_eq!(hint_text(&model, ThemeName::Darkroom, Hint::MatchNew), MATCH_NEW_NO_FILM);
    }

    #[test]
    fn sizes_read_as_the_mac_writes_them() {
        assert_eq!(byte_count(0), "Zero KB");
        assert_eq!(byte_count(512), "512 bytes");
        assert_eq!(byte_count(4_900_000), "4.9 MB");
        assert_eq!(byte_count(1_200_000_000), "1.2 GB");
    }
}
