//! The library's commands at the pointer (`windows/src/ui/library.rs`,
//! `MainMenu.swift`'s Photo menu): the strip's, grid's and canvas's context
//! menu (ratings, flags, copy/paste edits, duplicate, reset, Trash) and the
//! grid sentence's filter menu and the preset menu, drawn as the Mac's own
//! menus (`widgets::menu`, L44) with submenus and type to select, and Delete's
//! question (`Delete.swift`) as SwiftUI's alert card (`alert`, L40).

use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, Window, deferred, div, px,
};
use negs_app::model::LibraryKey;
use negs_library::{EditsFilter, Facts, Filter, Flag, FlagFilter, Item, Order, RatingFilter, Version};

use crate::NegsApp;

/// One thing the menus can do.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// The menu's first item (ticket 46): "Compare 3 and 7", "Compare with
    /// 3" or "Compare with Original".
    CompareOffer,
    Rate(i64),
    Raise,
    Lower,
    Pick,
    Reject,
    Unflag,
    /// Which is kept of a RAW and its camera JPEG.
    Version(Version),
    /// The two side by side, in Loupe.
    CompareVersions,
    CopyEdits,
    PasteEdits,
    PastePrevious,
    Duplicate,
    ResetEdits,
    RenamePhotos,
    Remove,
    Trash,
    TrashRejected,
    Advance,
    ClearFilter,
    FilterRating(usize),
    FilterFlag(usize),
    FilterEdited,
    FilterUnedited,
    FilterCamera(Option<String>),
    FilterLens(Option<String>),
    /// The strip's and grid's order.
    Order(Order),
    Rotate { clockwise: bool },
    /// Move to Folder…: the files themselves.
    MoveToFolder,
    /// "Export 3 Photographs…": the export card (ticket 48).
    Export,
    /// Export Contact Sheet…: of these, if more than one, else of what the
    /// filter shows (ticket 37).
    ContactSheet,
    Lightroom(negs_app::lightroom::Kind),
    /// The `index`th entry of the film's or paper's stock menu, with the
    /// tiles off (`stock_entries`); `read_as`: Read as's films.
    Stock { paper: bool, read_as: bool, index: usize },
    /// The film menu's Your negative.
    Negative,
    /// The grid's Edit Photograph: the photograph clicked opens.
    Edit,
    /// Show in Finder (Explorer): the targets' files.
    Reveal,
    RevealFolders(Vec<PathBuf>),
    FindNew(Vec<PathBuf>),
    LocateFolder(PathBuf),
    RemoveFolders(Vec<PathBuf>),
    RemoveLastImport,
    /// A folder's row in the folder panel.
    PinFolder(std::path::PathBuf, bool),
    RevealFolder(std::path::PathBuf),
    /// The preset's menu (`PresetInspector`).
    Preset(PresetAct, negs_app::presets::PresetFile),
    /// A saved crop ratio's menu, by its place in the list.
    Ratio(RatioAct, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RatioAct {
    /// The list's own rows: crop with it.
    Use,
    Edit,
    Up,
    Down,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PresetAct {
    Apply,
    Rename,
    Export,
    CopyLink,
    Delete,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub label: SharedString,
    pub hint: Option<SharedString>,
    pub enabled: bool,
    pub checked: bool,
    pub kind: Kind,
}

#[derive(Clone, Debug)]
pub enum Kind {
    /// A rule between groups.
    Rule,
    Do(Command),
    /// A submenu (Rating, Flag), opened beside its row.
    Sub(Vec<Entry>),
}

impl Entry {
    pub fn command(&self) -> Option<&Command> {
        match &self.kind {
            Kind::Do(c) => Some(c),
            _ => None,
        }
    }

    fn rule(&self) -> bool {
        matches!(self.kind, Kind::Rule)
    }

    /// Can be lit and chosen.
    fn live(&self) -> bool {
        self.enabled && !self.rule()
    }
}

fn entry(label: impl Into<SharedString>, hint: Option<&str>, enabled: bool, checked: bool, command: Command) -> Entry {
    Entry { label: label.into(), hint: hint.map(|h| SharedString::from(h.to_string())), enabled, checked, kind: Kind::Do(command) }
}

fn sub(label: &str, enabled: bool, entries: Vec<Entry>) -> Entry {
    Entry { label: label.to_string().into(), hint: None, enabled, checked: false, kind: Kind::Sub(entries) }
}

fn rule() -> Entry {
    Entry { label: SharedString::default(), hint: None, enabled: false, checked: false, kind: Kind::Rule }
}

/// The open menu: where, what, and where the pointer or keyboard is.
pub struct MenuState {
    /// Where it opened, in the window.
    pub at: Point<Pixels>,
    pub entries: Vec<Entry>,
    /// The photograph right-clicked (Copy Edits copies it, not the open one).
    pub from: Option<Item>,
    /// What its commands act on (`contextTargets`): the clicked photograph,
    /// or the selection it's in. None: what the menu bar's would.
    pub targets: Option<Vec<Item>>,
    /// The grid's filter menu, opened before the cameras and lenses were read.
    waiting: bool,
    /// The lit row of the menu, and of the open submenu.
    pub hot: Option<usize>,
    /// The row whose submenu shows.
    pub sub: Option<usize>,
    pub sub_hot: Option<usize>,
    /// Type to select: the letters so far, and when the last came.
    typed: String,
    typed_at: Option<Instant>,
    scroll: ScrollHandle,
    /// At least this wide (a list under its row).
    min_width: f32,
}

impl MenuState {
    pub fn new(at: Point<Pixels>, entries: Vec<Entry>) -> Self {
        MenuState { at, entries, from: None, targets: None, waiting: false, hot: None, sub: None, sub_hot: None, typed: String::new(), typed_at: None, scroll: ScrollHandle::new(), min_width: 0.0 }
    }

    fn sub_entries(&self) -> Option<&[Entry]> {
        match &self.entries.get(self.sub?)?.kind {
            Kind::Sub(entries) => Some(entries),
            _ => None,
        }
    }

    /// Keys go to the submenu once the keyboard is in it.
    fn in_sub(&self) -> bool {
        self.sub.is_some() && self.sub_hot.is_some()
    }

    /// ↑ or ↓: the next row that can be chosen, round the end.
    fn step(&mut self, by: isize) {
        let in_sub = self.in_sub();
        let (rows, at) = if in_sub { (self.sub_entries().unwrap_or(&[]), self.sub_hot) } else { (&self.entries[..], self.hot) };
        let n = rows.len() as isize;
        if n == 0 {
            return;
        }
        let mut i = at.map_or(if by > 0 { -1 } else { n }, |i| i as isize);
        for _ in 0..n {
            i = (i + by).rem_euclid(n);
            if rows[i as usize].live() {
                break;
            }
        }
        let found = rows.get(i as usize).filter(|e| e.live()).map(|_| i as usize);
        if in_sub {
            self.sub_hot = found.or(self.sub_hot);
        } else {
            self.hot = found.or(self.hot);
            // A submenu shows only while its row is lit.
            self.sub = None;
            if let Some(i) = self.hot {
                self.scroll.scroll_to_item(i);
            }
        }
    }

    /// → or Return on a submenu's row: it opens, its first row lit.
    fn open_sub(&mut self, i: usize) {
        self.hot = Some(i);
        self.sub = Some(i);
        self.sub_hot = self.sub_entries().and_then(|rows| rows.iter().position(Entry::live));
    }

    /// Type to select, as the Mac's menus: the letters typed within a second
    /// of each other light the first row they begin (★ and spaces aside).
    fn type_select(&mut self, ch: &str, now: Instant) {
        if self.typed_at.is_none_or(|t| now.duration_since(t) > TYPE_PAUSE) {
            self.typed.clear();
        }
        self.typed_at = Some(now);
        self.typed.push_str(&ch.to_lowercase());
        let typed = self.typed.clone();
        let in_sub = self.in_sub();
        let rows = if in_sub { self.sub_entries().unwrap_or(&[]) } else { &self.entries[..] };
        let begins = |e: &Entry| e.live() && e.label.trim_start_matches(['★', ' ']).to_lowercase().starts_with(&typed);
        if let Some(i) = rows.iter().position(begins) {
            if in_sub {
                self.sub_hot = Some(i);
            } else {
                self.hot = Some(i);
                self.sub = None;
                self.scroll.scroll_to_item(i);
            }
        }
    }
}

/// How long type to select waits for the next letter.
const TYPE_PAUSE: Duration = Duration::from_millis(1000);

fn modifier() -> &'static str {
    if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" }
}

/// Shortcuts at the right: the Windows app's context menu shows them, the
/// Mac's (SwiftUI's) doesn't.
fn hint(text: &str) -> Option<&str> {
    (!cfg!(target_os = "macos")).then_some(text)
}

/// A photograph's context menu (`LibraryContextMenu`), for `targets`: in
/// the grid Edit Photograph first, then the compare offer; Rating and Flag
/// as submenus, ticked when all the targets agree; the edits; Export and
/// Lightroom; Duplicate and Reset Edits; the Trash; Show in Finder.
pub fn context_entries(app: &NegsApp, targets: &[Item], in_grid: bool, offer: &negs_app::compare::Offer) -> Vec<Entry> {
    let model = &app.model;
    let library = model.shelf.library.as_ref();
    let can = model.can_change_library();
    let m = modifier();
    let count = targets.len();
    let several = if count > 1 { format!(" to {count} Photographs") } else { String::new() };
    let summaries: Vec<_> = library.map(|l| targets.iter().map(|i| l.summary(i)).collect()).unwrap_or_default();
    let all = |f: &dyn Fn(&negs_library::Summary) -> bool| !summaries.is_empty() && summaries.iter().all(f);
    let mut out = vec![];
    if in_grid {
        out.push(entry("Edit Photograph", hint("Enter"), true, false, Command::Edit));
    }
    out.push(entry(offer.title.clone(), hint("C"), offer.enabled, false, Command::CompareOffer));
    out.push(rule());
    let rating = (0..=5i64)
        .map(|stars| {
            let label = if stars == 0 { "None".to_string() } else { "★".repeat(stars as usize) };
            entry(label, hint(&stars.to_string()), can, all(&|s| s.rating as i64 == stars), Command::Rate(stars))
        })
        .collect();
    out.push(sub("Rating", can, rating));
    let flag = vec![
        entry("Pick", hint("P"), can, all(&|s| s.flag == Some(Flag::Pick)), Command::Pick),
        entry("Reject", hint("X"), can, all(&|s| s.flag == Some(Flag::Reject)), Command::Reject),
        entry("Unflagged", hint("U"), can, all(&|s| s.flag.is_none()), Command::Unflag),
    ];
    out.push(sub("Flag", can, flag));
    let versions: Vec<_> = targets.iter().filter_map(|i| model.version(i)).collect();
    if !versions.is_empty() {
        let kept = |v| versions.iter().all(|&other| other == v);
        let mut words = vec![
            entry("RAW", hint("J"), can, kept(Version::Raw), Command::Version(Version::Raw)),
            entry("Camera JPEG", hint("J"), can, kept(Version::Jpeg), Command::Version(Version::Jpeg)),
            entry("Both", None, can, kept(Version::Both), Command::Version(Version::Both)),
        ];
        if in_grid && count == 1 {
            words.push(rule());
            words.push(entry("Compare RAW and JPEG", hint("C"), true, false, Command::CompareVersions));
        }
        out.push(sub("RAW + JPEG", can, words));
    }
    out.push(rule());
    if in_grid {
        out.push(entry("Rotate Clockwise", hint(&format!("{m}R")), can && count > 0, false, Command::Rotate { clockwise: true }));
        out.push(entry("Rotate Counterclockwise", None, can && count > 0, false, Command::Rotate { clockwise: false }));
        out.push(rule());
    }
    out.push(entry("Copy Edits", hint(&format!("{m}Shift+C")), can, false, Command::CopyEdits));
    out.push(entry(format!("Paste Edits{several}"), hint(&format!("{m}Shift+V")), model.can_paste_edits(), false, Command::PasteEdits));
    out.push(entry(format!("Paste from Previous{several}"), None, model.can_paste_from_previous(), false, Command::PastePrevious));
    out.push(rule());
    // Ticket 48: the batch card for these, and Lightroom when installed.
    out.push(entry(if count > 1 { format!("Export {count} Photographs…") } else { "Export…".into() }, None, model.can_export_any(), false, Command::Export));
    if in_grid {
        let sheet = if count > 1 { format!("Export Contact Sheet of {count}…") } else { "Export Contact Sheet…".into() };
        out.push(entry(sheet, None, model.can_export_sheet(), false, Command::ContactSheet));
    }
    for kind in model.lightroom_kinds() {
        out.push(entry(negs_app::lightroom::menu_title(kind, count), None, model.can_open_in_lightroom(kind), false, Command::Lightroom(kind)));
    }
    out.push(rule());
    out.push(entry(if count > 1 { format!("Duplicate {count} Photographs") } else { "Duplicate".into() }, hint(&format!("{m}D")), can, false, Command::Duplicate));
    out.push(entry(if count > 1 { format!("Reset Edits of {count} Photographs") } else { "Reset Edits".into() }, None, can, false, Command::ResetEdits));
    out.push(rule());
    if model.browsing_imports() && model.shelf.in_grid {
        out.push(entry("Move to Folder…", None, can && count > 0, false, Command::MoveToFolder));
        out.push(entry("Rename Photographs…", hint("F2"), can && count > 0, false, Command::RenamePhotos));
        out.push(entry("Remove from Library…", hint("Shift+Del"), can && count > 0, false, Command::Remove));
    }
    let trash = if cfg!(windows) { "Recycle Bin" } else { "Trash" };
    let title = if count > 1 { format!("Move {count} Photographs to {trash}…") } else { format!("Move to {trash}…") };
    out.push(entry(title, hint("Del"), can && count > 0, false, Command::Trash));
    out.push(rule());
    out.push(entry(reveal_words(), None, count > 0, false, Command::Reveal));
    out
}

fn reveal_words() -> &'static str {
    if cfg!(target_os = "macos") { "Show in Finder" } else if cfg!(windows) { "Show in Explorer" } else { "Show in Files" }
}

/// A folder's menu in the folder panel.
pub fn folder_entries(path: &std::path::Path, pinned: bool) -> Vec<Entry> {
    vec![
        entry(if pinned { "Unpin" } else { "Pin" }, None, true, false, Command::PinFolder(path.to_path_buf(), !pinned)),
        entry(reveal_words(), None, true, false, Command::RevealFolder(path.to_path_buf())),
    ]
}

/// The film or paper menu's entries, with the tiles off (`windows/`'s
/// `stock_entries`): the favourites, starred, then each group's heading
/// (None: can't be chosen) and stocks. Read as lists the colour negatives.
pub fn stock_entries(model: &negs_app::model::Model, paper: bool, read_as: bool) -> Vec<(String, Option<(String, bool)>)> {
    if model.uses_external_developer() {
        let mut entries = Vec::new();
        if !paper && !read_as && let Some(catalog) = model.active_plugin_catalog() {
            for section in catalog.profile_sections("") {
                entries.push((section.title, None));
                entries.extend(section.stocks.into_iter().map(|p| (p.name, Some((p.id, false)))));
            }
        }
        return entries;
    }
    let (films, papers) = (model.listed_films(), model.listed_papers());
    let groups = if paper { negs_app::state::paper_groups(&papers) } else { negs_app::state::film_groups(&films, &model.papers()) };
    let mut entries: Vec<(String, Option<(String, bool)>)> = Vec::new();
    if paper {
        entries.push((negs_app::tray_rules::SCANNERS.into(), None));
        entries.push(("Frontier".into(), Some((negs_app::tray_rules::SCANNER_FRONTIER.into(), false))));
        entries.push(("Noritsu".into(), Some((negs_app::tray_rules::SCANNER_NORITSU.into(), false))));
        entries.push(("Neutral".into(), Some((negs_app::tray_rules::SCANNER_NEUTRAL.into(), false))));
        if !model.film_is_positive() {
            entries.push(("Raw negative".into(), Some((negs_app::tray_rules::SCANNER_RAW.into(), false))));
        }
    }
    entries.extend(model.favorite_stocks(paper).iter().map(|s| (format!("★ {}", s.name), Some((s.id.clone(), true)))));
    for group in groups {
        entries.push((group.title.into(), None));
        entries.extend(group.stocks.iter().map(|s| (s.name.clone(), Some((s.id.clone(), false)))));
    }
    if read_as {
        let readable = |id: &str| model.stocks.iter().any(|s| s.id == id && negs_app::negative::readable(s));
        entries.retain(|(_, e)| e.as_ref().is_none_or(|(id, _)| readable(id)));
    }
    entries
}

/// The stock menu as the library menu's rows: headings dimmed, the chosen
/// stock ticked, and the film's ends with Your negative.
pub fn stock_menu(model: &negs_app::model::Model, paper: bool, read_as: bool) -> Vec<Entry> {
    let current = model.tray_current(paper, read_as);
    let mut out: Vec<Entry> = stock_entries(model, paper, read_as)
        .into_iter()
        .enumerate()
        .map(|(index, (label, e))| {
            let command = Command::Stock { paper, read_as, index };
            match e {
                None => entry(label, None, false, false, command),
                Some((id, favourite)) => entry(label, None, true, id == current && !favourite, command),
            }
        })
        .collect();
    if !paper && !read_as && !model.uses_external_developer() {
        out.push(rule());
        out.push(entry(negs_app::negative::NAME, None, true, model.is_negative(), Command::Negative));
    }
    out
}

/// The Filter submenu's items (also the grid sentence's menu).
pub fn filter_entries(app: &NegsApp) -> Vec<Entry> {
    let model = &app.model;
    let on = model.shelf.library.is_some();
    let filter = model.library_filter();
    let mut out = vec![];
    for (i, (rating, title)) in Filter::rating_choices().iter().enumerate() {
        out.push(entry(title.clone(), None, on, filter.rating == *rating, Command::FilterRating(i)));
    }
    out.push(rule());
    for (i, (flag, title)) in FlagFilter::CHOICES.iter().enumerate() {
        out.push(entry(*title, None, on, filter.flags.contains(flag), Command::FilterFlag(i)));
    }
    out.push(rule());
    out.push(entry("Edited", None, on, filter.edits == EditsFilter::Edited, Command::FilterEdited));
    out.push(entry("Unedited", None, on, filter.edits == EditsFilter::Unedited, Command::FilterUnedited));
    out.push(rule());
    out.push(entry("Clear Filter", None, filter.active(), false, Command::ClearFilter));
    out
}

/// The filter menu in the grid: with what the files say and the order. The
/// menu bar's own Filter is a submenu, and those have none.
fn grid_filter_entries(app: &NegsApp) -> Vec<Entry> {
    let filter = app.model.library_filter();
    let mut out = filter_entries(app);
    let clear = out.split_off(out.len() - 2);
    out.push(rule());
    out.push(sub("Camera", true, facts_entries(app, "Any Camera", &filter.camera, |f| &f.camera, Command::FilterCamera)));
    out.push(sub("Lens", true, facts_entries(app, "Any Lens", &filter.lens, |f| &f.lens, Command::FilterLens)));
    out.push(rule());
    out.push(sub("Sort", true, order_entries(&app.model)));
    out.extend(clear);
    out
}

/// The cameras or lenses of the open library, each once.
fn facts_entries(app: &NegsApp, any: &str, chosen: &Option<String>, of: fn(&Facts) -> &String, command: fn(Option<String>) -> Command) -> Vec<Entry> {
    let mut out = vec![entry(any.to_string(), None, true, chosen.is_none(), command(None)), rule()];
    let Some(library) = &app.model.shelf.library else { return out };
    let mut names: std::collections::BTreeSet<&String> = library.facts().values().map(of).filter(|n| !n.is_empty()).collect();
    names.extend(chosen);
    if !library.has_facts() {
        out.push(entry("Reading photographs…", None, false, false, command(None)));
    } else if names.is_empty() {
        out.push(entry("None recorded", None, false, false, command(None)));
    }
    out.extend(names.into_iter().map(|n| entry(n.clone(), None, true, chosen.as_ref() == Some(n), command(Some(n.clone())))));
    out
}

/// The grid sentence's order menu.
pub fn order_entries(model: &negs_app::model::Model) -> Vec<Entry> {
    let (on, chosen) = (model.shelf.library.is_some(), model.library_order());
    // A folder's photographs are all in one.
    let possible = Order::CHOICES.iter().filter(|(order, _)| *order != Order::Folder || model.browsing_imports());
    possible.map(|&(order, title)| entry(title, None, on, order == chosen, Command::Order(order))).collect()
}

impl NegsApp {
    /// Right click on a frame: its menu, for it or the selection it's in
    /// (`contextTargets`); the selection stays as it is, as on the Mac.
    pub fn open_library_menu(&mut self, item: Item, at: Point<Pixels>, cx: &mut Context<Self>) {
        let targets = self.model.context_targets(&item);
        let offer = self.model.compare_offer(&item, self.grid.shown);
        self.open_context_menu(item, targets, offer, self.grid.shown, at, cx);
    }

    /// Right click on a photograph in the photo view: its menu, acting on that
    /// photograph alone so a forgotten strip selection never tags along.
    pub fn open_photo_menu(&mut self, item: Item, at: Point<Pixels>, cx: &mut Context<Self>) {
        let targets = vec![item.clone()];
        let current = self.model.library_item();
        let with_original = current.as_ref() == Some(&item) && self.model.image.is_some();
        let offer = negs_app::compare::offer(
            &targets,
            current.as_ref(),
            &item,
            &|i| self.model.frame_number(i),
            self.model.can_compare(),
            with_original,
            self.model.original_word(),
        );
        self.open_context_menu(item, targets, offer, false, at, cx);
    }

    fn open_context_menu(
        &mut self,
        item: Item,
        targets: Vec<Item>,
        offer: negs_app::compare::Offer,
        in_grid: bool,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.model.set_acting_on(Some(targets.clone()));
        let entries = context_entries(self, &targets, in_grid, &offer);
        self.model.set_acting_on(None);
        self.model.offer_compare(offer);
        let mut menu = MenuState::new(at, entries);
        menu.from = Some(item);
        menu.targets = Some(targets);
        self.menu = Some(menu);
        self.after_model_update(cx);
        cx.notify();
    }

    /// Like photograph menus, a right click outside the selection acts
    /// on the clicked row without changing the current browsing scope.
    pub fn open_folder_menu(&mut self, folder: Option<&PathBuf>, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(lib) = &self.model.shelf.library else { return };
        let enabled = !self.library_view.busy;
        let mut entries = Vec::new();
        if let Some(path) = folder {
            let paths = if lib.folders().contains(path) {
                lib.folders().iter().cloned().collect()
            } else {
                vec![path.clone()]
            };
            let row = self.library_view.folder(path);
            let online = !row.is_some_and(|f| f.offline());
            entries.push(entry(reveal_words(), None, online, false, Command::RevealFolders(paths.clone())));
            entries.push(entry("Find New Photographs", None, enabled && online, false, Command::FindNew(paths.clone())));
            if row.is_some_and(|f| f.missing > 0) {
                entries.push(entry("Locate Folder…", None, enabled, false, Command::LocateFolder(path.clone())));
            }
            entries.push(rule());
            entries.push(entry("Remove from Library…", None, enabled, false, Command::RemoveFolders(paths)));
        } else {
            entries.push(entry("Remove Last Import…", None, enabled && !self.library_view.last.is_empty(), false, Command::RemoveLastImport));
        }
        self.menu = Some(MenuState::new(at, entries));
        cx.notify();
    }

    /// With the tiles off, the film's or paper's stock menu at `at`.
    pub fn open_stock_menu(&mut self, paper: bool, read_as: bool, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(MenuState::new(at, stock_menu(&self.model, paper, read_as)));
        cx.notify();
    }

    pub fn open_filter_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.model.read_facts(true);
        let mut menu = MenuState::new(at, grid_filter_entries(self));
        menu.waiting = self.model.shelf.library.as_ref().is_some_and(|l| !l.has_facts());
        self.menu = Some(menu);
        cx.notify();
    }

    /// The cameras and lenses arrived with the menu still open: its rows
    /// keep their places.
    pub fn refresh_filter_menu(&mut self) {
        let read = self.model.shelf.library.as_ref().is_some_and(|l| l.has_facts());
        if read && self.menu.as_ref().is_some_and(|m| m.waiting) {
            let entries = grid_filter_entries(self);
            if let Some(menu) = &mut self.menu {
                (menu.entries, menu.waiting) = (entries, false);
            }
        }
    }

    pub fn open_order_menu(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = Some(MenuState::new(at, order_entries(&self.model)));
        cx.notify();
    }

    /// A preset's menu: Apply, Rename, Export…, Copy Link, Delete… (`PresetInspector`).
    pub fn open_preset_menu(&mut self, file: negs_app::presets::PresetFile, valid: bool, at: Point<Pixels>, cx: &mut Context<Self>) {
        let can = self.model.can_change_presets();
        let item = |label: &str, act: PresetAct, enabled: bool| entry(label.to_string(), None, enabled, false, Command::Preset(act, file.clone()));
        let entries = vec![
            item("Apply", PresetAct::Apply, valid && can),
            entry("Rename".to_string(), hint("F2"), can, false, Command::Preset(PresetAct::Rename, file.clone())),
            item("Export…", PresetAct::Export, true),
            item("Copy Link", PresetAct::CopyLink, valid),
            rule(),
            item("Delete…", PresetAct::Delete, can),
        ];
        self.menu = Some(MenuState::new(at, entries));
        cx.notify();
    }

    /// The saved crop ratios as a list under `row`: name, numbers, in use.
    pub fn open_ratio_list(&mut self, ratios: Vec<(String, String, bool)>, lit: Option<usize>, row: gpui::Bounds<Pixels>, cx: &mut Context<Self>) {
        let entries = ratios.into_iter().enumerate().map(|(i, (name, numbers, used))| entry(name, Some(&numbers), true, used, Command::Ratio(RatioAct::Use, i))).collect();
        let inset = px(12.0);
        let mut menu = MenuState::new(gpui::point(row.origin.x + inset, row.origin.y + row.size.height), entries);
        menu.min_width = f32::from(row.size.width - inset * 2.0);
        menu.hot = lit;
        if let Some(i) = lit {
            menu.scroll.scroll_to_item(i);
        }
        self.menu = Some(menu);
        cx.notify();
    }

    /// A saved crop ratio's menu: Edit…, Move Up, Move Down, Delete….
    pub fn open_ratio_menu(&mut self, index: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let last = self.model.prefs.crop_ratios.len().saturating_sub(1);
        let item = |label: &str, key: Option<&str>, act: RatioAct, enabled: bool| entry(label.to_string(), key, enabled, false, Command::Ratio(act, index));
        let entries = vec![
            item("Edit…", hint("F2"), RatioAct::Edit, true),
            item("Move Up", None, RatioAct::Up, index > 0),
            item("Move Down", None, RatioAct::Down, index < last),
            rule(),
            item("Delete…", hint("Del"), RatioAct::Delete, true),
        ];
        self.menu = Some(MenuState::new(at, entries));
        cx.notify();
    }

    pub fn close_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }

    /// A menu row chosen: its command, acting on the menu's targets.
    fn choose(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.menu.take() else { return };
        self.model.set_acting_on(menu.targets);
        self.run_command(command, menu.from, window, cx);
        self.model.set_acting_on(None);
    }

    pub fn run_command(&mut self, command: Command, from: Option<Item>, window: &mut Window, cx: &mut Context<Self>) {
        match &command {
            Command::Edit => {
                if let Some(item) = from {
                    self.model.shelf.selection.select(&item);
                    crate::grid::close(self, true);
                    self.after_model_update(cx);
                    cx.notify();
                }
                return;
            }
            Command::Reveal => {
                reveal(self.model.rating_targets().into_iter().map(|i| i.photo).collect());
                return;
            }
            Command::PinFolder(path, pin) => {
                crate::folders::set_pinned(self, path, *pin);
                cx.notify();
                return;
            }
            Command::RevealFolder(path) => {
                negs_app::platform::reveal_in_file_manager(std::slice::from_ref(path));
                return;
            }
            Command::Preset(act, file) => {
                let file = file.clone();
                match act {
                    PresetAct::Apply => self.model.apply_preset(&file),
                    PresetAct::Rename => self.presets.begin_rename(&file, window, cx),
                    PresetAct::Export => crate::presets::PresetsState::prompt_export_preset(file, window, cx),
                    PresetAct::CopyLink => crate::presets::PresetsState::copy_link(self, &file, cx),
                    PresetAct::Delete => self.ask_delete_preset(file, window, cx),
                }
                self.after_model_update(cx);
                cx.notify();
                return;
            }
            Command::Ratio(act, index) => {
                let index = *index;
                match act {
                    RatioAct::Use => crate::crop_view::choose_ratio(self, index, cx),
                    RatioAct::Edit => crate::crop_view::edit_ratio(self, Some(index), window, cx),
                    RatioAct::Up => crate::crop_view::move_ratio(self, index, false, cx),
                    RatioAct::Down => crate::crop_view::move_ratio(self, index, true, cx),
                    RatioAct::Delete => self.ask_delete_ratio(index, cx),
                }
                return;
            }
            _ => {}
        }
        if command == Command::CompareOffer {
            if !crate::loupe::compare(self) { crate::compare_view::take_offer(self); }
            self.after_model_update(cx);
            cx.notify();
            return;
        }
        if command == Command::CompareVersions {
            if let Some(item) = self.model.rating_targets().into_iter().next() {
                crate::loupe::compare_versions(self, &item);
            }
            self.after_model_update(cx);
            cx.notify();
            return;
        }
        let model = &mut self.model;
        match command {
            Command::CompareVersions | Command::CompareOffer | Command::Edit | Command::Reveal | Command::Preset(..) | Command::PinFolder(..) | Command::RevealFolder(..) | Command::Ratio(..) => {}
            Command::RevealFolders(paths) => return reveal(paths),
            Command::FindNew(paths) => return crate::library_view::import(self, paths, cx),
            Command::LocateFolder(path) => return crate::library_view::locate_folder(path, cx),
            Command::RemoveFolders(folders) => {
                let Some(photos) = model.shelf.library.as_ref().and_then(|l| l.imports()) else { return };
                let targets = photos.iter().filter(|p| folders.iter().any(|dir| p.starts_with(dir))).cloned().collect();
                return crate::library_view::remove(self, targets, cx);
            }
            Command::RemoveLastImport => return crate::library_view::remove(self, (*self.library_view.last).clone(), cx),
            Command::Export => return crate::export_card::open(self, true, cx),
            Command::ContactSheet => return crate::export_card::open_sheet(self, cx),
            Command::Lightroom(kind) => model.open_in_lightroom(kind),
            Command::Negative => model.choose_negative(),
            Command::Stock { paper, read_as, index } => {
                if let Some(Some((id, _))) = stock_entries(model, paper, read_as).get(index).map(|(_, e)| e.clone()) {
                    if model.uses_external_developer() {
                        model.set_developer_profile(&id);
                    } else if paper {
                        if let Some(scanner) = negs_app::tray_rules::scanner_model_for_tile(&id) {
                            model.choose_lab_scanner(scanner);
                        } else if id == negs_app::tray_rules::SCANNER_RAW {
                            model.choose_raw_negative();
                        } else {
                            model.choose_paper(&id);
                        }
                    } else if read_as {
                        model.choose_negative_film(&id)
                    } else {
                        model.choose_film(&id)
                    }
                }
            }
            Command::Rate(stars) => model.library_key(LibraryKey::Rate(stars)),
            Command::Raise => model.library_key(LibraryKey::Raise),
            Command::Lower => model.library_key(LibraryKey::Lower),
            Command::Pick => model.library_key(LibraryKey::Pick),
            Command::Reject => model.library_key(LibraryKey::Reject),
            Command::Unflag => model.library_key(LibraryKey::Unflag),
            Command::Version(version) => model.set_version(version),
            Command::CopyEdits => model.copy_edits(from, None),
            Command::PasteEdits => model.paste_edits(),
            Command::PastePrevious => model.paste_from_previous(),
            Command::Duplicate => model.duplicate_photos(),
            Command::ResetEdits => model.reset_photo_edits(),
            Command::Rotate { clockwise } => return crate::grid::rotate(self, clockwise, cx),
            Command::MoveToFolder => return crate::library_view::choose_and_move(self, cx),
            Command::FilterCamera(camera) => {
                let filter = model.library_filter();
                model.set_library_filter(Filter { camera, ..filter });
            }
            Command::FilterLens(lens) => {
                let filter = model.library_filter();
                model.set_library_filter(Filter { lens, ..filter });
            }
            Command::RenamePhotos => crate::import_card::rename(self, cx),
            Command::Remove => crate::library_view::remove(self, crate::library_view::selected_paths(self), cx),
            Command::Trash => self.request_delete(None, true, window, cx),
            Command::TrashRejected => {
                let rejected = self.model.rejected();
                self.request_delete(Some(rejected), true, window, cx);
            }
            Command::Advance => model.toggle_advance_after_rating(),
            Command::Order(order) => {
                model.set_library_order(order);
                self.grid.reordered();
            }
            Command::ClearFilter => model.set_library_filter(Filter::default()),
            Command::FilterRating(i) => {
                let mut filter = model.library_filter();
                filter.rating = Filter::rating_choices().get(i).map_or(RatingFilter::Any, |(r, _)| *r);
                model.set_library_filter(filter);
            }
            Command::FilterFlag(i) => {
                let mut filter = model.library_filter();
                filter.toggle_flag(FlagFilter::CHOICES[i].0);
                model.set_library_filter(filter);
            }
            Command::FilterEdited | Command::FilterUnedited => {
                let mut filter = model.library_filter();
                filter.toggle_edits(if command == Command::FilterEdited { EditsFilter::Edited } else { EditsFilter::Unedited });
                model.set_library_filter(filter);
            }
        }
        self.after_model_update(cx);
        cx.notify();
    }

    /// Photo › Copy Edits…: the groups to copy as tick boxes in the alert
    /// sheet, the last choice ticked; Copy remembers the choice and copies
    /// (`copyEditsChoosing`).
    pub fn copy_edits_choosing(&mut self, cx: &mut Context<Self>) {
        use negs_library::EditGroup;
        if !self.model.can_copy_edits() {
            return;
        }
        let chosen = self.model.prefs.library.copy_groups();
        let mut alert = crate::alert::Alert::new(
            "Copy Edits",
            Some("Choose the edits Paste Edits applies."),
            vec![crate::alert::Button::new("Copy"), crate::alert::Button::cancel("Cancel")],
        );
        alert.choices = EditGroup::ALL.iter().map(|g| (g.title().to_string(), chosen.contains(g))).collect();
        let answer = self.ask(alert, cx);
        cx.spawn(async move |this, cx| {
            let Ok(answer) = answer.recv().await else { return };
            if answer.button != 0 {
                return;
            }
            let groups = EditGroup::ALL.iter().zip(answer.choices).filter(|(_, on)| *on).map(|(g, _)| *g).collect();
            let _ = this.update(cx, |app, cx| {
                app.model.copy_edits(None, Some(groups));
                app.after_model_update(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// A preset's Delete…: asks first, as on the Mac (`deletePreset`).
    pub(crate) fn ask_delete_preset(&mut self, file: negs_app::presets::PresetFile, _window: &mut Window, cx: &mut Context<Self>) {
        let alert = crate::alert::Alert::new(
            format!("Delete the preset “{}”?", file.name()),
            Some("This can’t be undone. Photographs edited with it keep their settings."),
            vec![crate::alert::Button::destructive("Delete"), crate::alert::Button::cancel("Cancel")],
        );
        let answer = self.ask(alert, cx);
        cx.spawn(async move |this, cx| {
            if answer.recv().await.is_ok_and(|a| a.button == 0) {
                let _ = this.update(cx, |app, cx| {
                    app.model.delete_preset(&file);
                    app.after_model_update(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// A saved crop ratio's Delete…: asks first, as for a preset.
    pub(crate) fn ask_delete_ratio(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(ratio) = self.model.prefs.crop_ratios.get(index).cloned() else { return };
        let alert = crate::alert::Alert::new(
            format!("Delete the ratio “{}”?", ratio.name),
            Some("This can’t be undone. Photographs cropped with it keep their crop."),
            vec![crate::alert::Button::destructive("Delete"), crate::alert::Button::cancel("Cancel")],
        );
        let answer = self.ask(alert, cx);
        cx.spawn(async move |this, cx| {
            if answer.recv().await.is_ok_and(|a| a.button == 0) {
                let _ = this.update(cx, |app, cx| crate::crop_view::delete_ratio(app, &ratio, cx));
            }
        })
        .detach();
    }

    /// Deletes the rating targets, or `items`, asking first when `asking`
    /// or when their volume has no Trash (`requestDelete`). Undo puts them
    /// back.
    pub fn request_delete(&mut self, items: Option<Vec<negs_library::Item>>, asking: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.model.can_change_library() {
            return;
        }
        let items = items.unwrap_or_else(|| self.model.delete_targets());
        let Some((plan, question, permanent)) = self.model.delete_question(&items) else { return };
        if !(asking || permanent) {
            self.model.delete_photos(plan);
            self.after_model_update(cx);
            cx.notify();
            return;
        }
        let _ = window;
        let alert = crate::alert::Alert::new(question.message.clone(), Some(&question.information), vec![crate::alert::Button::destructive(&question.button), crate::alert::Button::cancel("Cancel")]);
        let answer = self.ask(alert, cx);
        cx.spawn(async move |this, cx| {
            if answer.recv().await.is_ok_and(|a| a.button == 0) {
                let _ = this.update(cx, |app, cx| {
                    app.model.delete_photos(plan);
                    app.after_model_update(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

/// Shows the photographs' files in Finder (Explorer): their folder with
/// them selected.
fn reveal(mut files: Vec<PathBuf>) {
    files.sort();
    files.dedup();
    if !files.is_empty() {
        negs_app::platform::reveal_in_file_manager(&files);
    }
}

/// The open menu over everything, and its submenu when one is open; a
/// click anywhere else closes it (and goes no further, as on the Mac).
pub fn render_menu(app: &NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    use crate::widgets::menu as dress;
    let menu = app.menu.as_ref()?;
    let theme = &app.theme;
    let viewport = window.viewport_size();
    let view = (dress::f(viewport.width), dress::f(viewport.height));
    let ticked = |rows: &[Entry]| rows.iter().any(|e| e.checked);
    let measure = |window: &mut Window, rows: &[Entry]| {
        let w = dress::width(window, theme, rows.iter().filter(|e| !e.rule()).map(|e| (e.label.as_ref(), e.hint.as_ref().map(|h| h.as_ref()), matches!(e.kind, Kind::Sub(_)))), ticked(rows));
        // A long menu (the stocks) scrolls inside the window.
        let h = dress::height(rows.iter().map(Entry::rule)).min(view.1 - 16.0);
        (w, h)
    };
    let (w, h) = measure(window, &menu.entries);
    let w = w.max(menu.min_width);
    let (x, y) = dress::place((dress::f(menu.at.x), dress::f(menu.at.y)), (w, h), view);
    let main_ticked = ticked(&menu.entries);
    let mut list = dress::panel(theme).id("library-menu").absolute().left(px(x)).top(px(y)).w(px(w)).max_h(px(h)).overflow_y_scroll().track_scroll(&menu.scroll);
    let mut sub_top = None;
    let mut row_y = y + 1.0 + dress::PAD - f32::from(menu.scroll.offset().y);
    for (i, e) in menu.entries.iter().enumerate() {
        if e.rule() {
            list = list.child(dress::rule(theme));
            row_y += dress::RULE;
            continue;
        }
        let is_sub = matches!(e.kind, Kind::Sub(_));
        if menu.sub == Some(i) {
            sub_top = Some(row_y);
        }
        let lit = menu.hot == Some(i) || menu.sub == Some(i);
        let row = dress::row(theme, dress::Row { label: &e.label, hint: e.hint.as_ref().map(|h| h.as_ref()), enabled: e.enabled, checked: e.checked, sub: is_sub, lit, ticked: main_ticked })
            .id(("library-menu-row", i))
            .on_hover(cx.listener(move |this, hovered: &bool, _w, cx| {
                let Some(menu) = this.menu.as_mut() else { return };
                if !*hovered {
                    // Off a row: the lit row stays only while its submenu shows.
                    if menu.hot == Some(i) && menu.sub != Some(i) {
                        menu.hot = None;
                        cx.notify();
                    }
                    return;
                }
                let live = menu.entries[i].live();
                menu.hot = live.then_some(i);
                menu.sub = (live && matches!(menu.entries[i].kind, Kind::Sub(_))).then_some(i);
                menu.sub_hot = None;
                cx.notify();
            }));
        let row = match (&e.kind, e.enabled) {
            (Kind::Do(command), true) => {
                let command = command.clone();
                row.on_click(cx.listener(move |this, _, window, cx| this.choose(command.clone(), window, cx)))
            }
            _ => row,
        };
        let row = match &e.kind {
            // A saved ratio in the list has a menu of its own.
            Kind::Do(Command::Ratio(RatioAct::Use, index)) => {
                let index = *index;
                row.on_mouse_down(MouseButton::Right, cx.listener(move |this, event: &gpui::MouseDownEvent, _w, cx| {
                    cx.stop_propagation();
                    this.open_ratio_menu(index, event.position, cx);
                }))
            }
            _ => row,
        };
        list = list.child(row);
        row_y += dress::ROW;
    }
    let mut layer = div()
        .id("library-menu-layer")
        .absolute()
        .inset_0()
        // What's under it neither lights nor shows its tooltip.
        .occlude()
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _w, cx| {
            this.close_menu();
            cx.stop_propagation();
            cx.notify();
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _w, cx| {
            this.close_menu();
            cx.stop_propagation();
            cx.notify();
        }))
        .child(list.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()));
    if let (Some(rows), Some(top)) = (menu.sub_entries(), sub_top) {
        let (sw, sh) = measure(window, rows);
        let (sx, sy) = dress::place_sub(x, w, top, (sw, sh), view);
        let sub_ticked = ticked(rows);
        let mut panel = dress::panel(theme).id("library-submenu").absolute().left(px(sx)).top(px(sy)).w(px(sw));
        for (j, e) in rows.iter().enumerate() {
            if e.rule() {
                panel = panel.child(dress::rule(theme));
                continue;
            }
            let row = dress::row(theme, dress::Row { label: &e.label, hint: e.hint.as_ref().map(|h| h.as_ref()), enabled: e.enabled, checked: e.checked, sub: false, lit: menu.sub_hot == Some(j), ticked: sub_ticked })
                .id(("library-submenu-row", j))
                .on_hover(cx.listener(move |this, hovered: &bool, _w, cx| {
                    let Some(menu) = this.menu.as_mut() else { return };
                    let live = menu.sub_entries().and_then(|r| r.get(j)).is_some_and(Entry::live);
                    if *hovered && live {
                        menu.sub_hot = Some(j);
                    } else if !*hovered && menu.sub_hot == Some(j) {
                        menu.sub_hot = None;
                    }
                    cx.notify();
                }));
            let row = match (&e.kind, e.enabled) {
                (Kind::Do(command), true) => {
                    let command = command.clone();
                    row.on_click(cx.listener(move |this, _, window, cx| this.choose(command.clone(), window, cx)))
                }
                _ => row,
            };
            panel = panel.child(row);
        }
        layer = layer.child(panel.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation()));
    }
    Some(deferred(layer).with_priority(10).into_any_element())
}

/// The open menu's keys, as the Mac's menus: ↑ ↓ move, → and ← into and
/// out of a submenu, Return or Space chooses, Esc closes (a submenu first),
/// letters select the row they begin. It takes every key while open; a
/// shortcut with ⌘ or Ctrl closes it and goes on.
pub fn menu_key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) -> bool {
    let Some(menu) = app.menu.as_mut() else { return false };
    let k = &event.keystroke;
    if k.modifiers.platform || k.modifiers.control {
        app.menu = None;
        cx.notify();
        return false;
    }
    let mut chosen = None;
    let ratio = match menu.hot.and_then(|i| menu.entries[i].command()) {
        Some(Command::Ratio(RatioAct::Use, index)) => Some(*index),
        _ => None,
    };
    match k.key.as_str() {
        // On a saved ratio in the list, as its own menu's.
        "f2" if ratio.is_some() => chosen = ratio.map(|i| Command::Ratio(RatioAct::Edit, i)),
        "delete" | "backspace" if ratio.is_some() => chosen = ratio.map(|i| Command::Ratio(RatioAct::Delete, i)),
        "escape" => {
            if menu.in_sub() {
                menu.sub_hot = None;
                menu.sub = None;
            } else {
                app.menu = None;
            }
        }
        "down" => menu.step(1),
        "up" => menu.step(-1),
        "right" => {
            if !menu.in_sub()
                && let Some(i) = menu.hot
                && matches!(menu.entries[i].kind, Kind::Sub(_))
            {
                menu.open_sub(i);
            }
        }
        "left" => {
            if menu.in_sub() {
                menu.sub_hot = None;
                menu.sub = None;
            }
        }
        "enter" | "space" => {
            if menu.in_sub() {
                chosen = menu.sub_entries().and_then(|r| r.get(menu.sub_hot?)).filter(|e| e.live()).and_then(|e| e.command().cloned());
            } else if let Some(i) = menu.hot {
                match &menu.entries[i].kind {
                    Kind::Sub(_) => menu.open_sub(i),
                    Kind::Do(c) if menu.entries[i].enabled => chosen = Some(c.clone()),
                    _ => {}
                }
            }
        }
        _ => {
            if let Some(ch) = k.key_char.as_deref().filter(|c| c.chars().count() == 1 && !c.chars().all(char::is_control)) {
                menu.type_select(ch, Instant::now());
            }
        }
    }
    if let Some(command) = chosen {
        app.choose(command, window, cx);
    }
    cx.notify();
    true
}

#[cfg(test)]
mod stock_menu_tests {
    use super::*;
    use negs_app::session::Preferences;
    use negs_app::state::Stock;

    fn stock(id: &str, name: &str, paper: bool, bw: bool) -> Stock {
        Stock {
            id: id.into(),
            name: name.into(),
            paper,
            positive: false,
            bw,
            target: if paper { String::new() } else { "kodak_portra_endura".into() },
            times: vec![1.0, 2.0],
            grain: serde_json::Value::Null,
            fotufilm: false,
            manufacturer_data: false,
            negs_built: false,
            cine_print: false,
        }
    }

    fn model() -> negs_app::model::Model {
        let mut model = negs_app::model::Model::new(Preferences::default());
        model.stocks = vec![stock("kodak_gold_200", "Kodak Gold 200", false, false), stock("ilford_hp5", "Ilford HP5 Plus", false, true), stock("kodak_portra_endura", "Kodak Portra Endura", true, false)];
        model.state.film = "kodak_gold_200".into();
        model
    }

    #[test]
    fn the_stock_menu_ticks_the_film_and_ends_with_your_negative() {
        let model = model();
        let menu = stock_menu(&model, false, false);
        let names: Vec<_> = menu.iter().filter(|e| e.enabled).map(|e| e.label.to_string()).collect();
        assert!(names.contains(&"Kodak Gold 200".to_string()) && names.contains(&"Ilford HP5 Plus".to_string()), "{names:?}");
        assert!(menu.iter().any(|e| e.checked && e.label.as_ref() == "Kodak Gold 200"));
        assert_eq!(menu.last().map(|e| e.label.to_string()), Some(negs_app::negative::NAME.to_string()));
        // Headings can't be chosen.
        assert!(menu.iter().any(|e| !e.enabled && e.command().is_some()));
    }

    #[test]
    fn the_order_menu_ticks_the_order_kept() {
        let mut model = model();
        let ticked = |model: &negs_app::model::Model| order_entries(model).iter().filter(|e| e.checked).map(|e| e.label.to_string()).collect::<Vec<_>>();
        assert_eq!(ticked(&model), ["Name"]);
        model.prefs.library.set_order(Order::NewestFirst, false);
        assert_eq!(ticked(&model), ["Date Taken, Newest First"]);
        assert!(order_entries(&model).iter().all(|e| !e.enabled), "no folder is open");
    }

    #[test]
    fn read_as_lists_only_colour_negatives() {
        let model = model();
        let entries = stock_entries(&model, false, true);
        assert!(entries.iter().all(|(_, e)| e.as_ref().is_none_or(|(id, _)| id != "ilford_hp5")));
        assert!(entries.iter().any(|(_, e)| e.as_ref().is_some_and(|(id, _)| id == "kodak_gold_200")));
        let papers = stock_entries(&model, true, false);
        assert!(papers.iter().any(|(_, e)| e.as_ref().is_some_and(|(id, _)| id == "kodak_portra_endura")));
    }
}

#[cfg(test)]
mod keys_tests {
    use super::*;

    fn menu() -> MenuState {
        let rate = (0..=2).map(|n| entry(if n == 0 { "None".to_string() } else { "★".repeat(n) }, None, true, false, Command::Rate(n as i64))).collect();
        let entries = vec![
            entry("Compare with 1", None, false, false, Command::CompareOffer),
            rule(),
            sub("Rating", true, rate),
            entry("Copy Edits", None, true, false, Command::CopyEdits),
            entry("Paste Edits", None, false, false, Command::PasteEdits),
            entry("Duplicate", None, true, false, Command::Duplicate),
            entry("Delete", None, true, false, Command::Trash),
        ];
        MenuState::new(Point::default(), entries)
    }

    #[test]
    fn arrows_skip_rules_and_dimmed_rows_and_go_into_a_submenu() {
        let mut m = menu();
        m.step(1);
        assert_eq!(m.hot, Some(2), "Compare is dimmed, then a rule");
        m.open_sub(2);
        assert_eq!((m.sub, m.sub_hot), (Some(2), Some(0)));
        m.step(1);
        assert_eq!(m.sub_hot, Some(1));
        m.step(-1);
        m.step(-1);
        assert_eq!(m.sub_hot, Some(2), "round the end");
        m.sub = None;
        m.sub_hot = None;
        m.step(1);
        assert_eq!(m.hot, Some(3));
        m.step(1);
        assert_eq!(m.hot, Some(5), "Paste Edits is dimmed");
    }

    #[test]
    fn typing_lights_the_first_row_the_letters_begin() {
        let mut m = menu();
        let t = Instant::now();
        m.type_select("d", t);
        assert_eq!(m.hot, Some(5));
        m.type_select("e", t + Duration::from_millis(200));
        assert_eq!(m.hot, Some(6), "\"de\": Delete");
        m.type_select("c", t + Duration::from_millis(2000));
        assert_eq!(m.hot, Some(3), "after a pause a new word; Compare is dimmed");
        m.type_select("p", t + Duration::from_millis(4000));
        assert_eq!(m.hot, Some(3), "nothing live begins with p: stays");
        m.open_sub(2);
        m.type_select("n", t + Duration::from_millis(6000));
        assert_eq!(m.sub_hot, Some(0), "in a submenu, its rows");
    }
}
