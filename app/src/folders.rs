//! The folder panel at the grid's left (design round 35, A · Tree): pinned
//! folders, the computer's places and its cards and drives. ⇧F, the title
//! bar's icon and the folder's name in the grid's sentence show and hide it.
//! What's in it and what to read is `negs_app::folder_tree`; this draws it
//! and does the reading, always off the UI thread, and only while it shows.
//! The grid draws it as part of its sheet (`grid::render_grid`), so it
//! opens and folds with the sheet.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use gpui::{
    AnyElement, Bounds, Context, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, PathBuilder, Pixels, ScrollDelta, ScrollEvent, StatefulInteractiveElement, Styled, Window,
    canvas, div, fill, point, prelude::FluentBuilder, px, size,
};
use negs_app::folder_tree::{self, Cursor, Folder, Key, Opening, Row, Section, Tree, Volume};
use negs_app::session::same_path;
use negs_app::sheet_rules as rules;
use negs_library::folder::Contents;

use crate::NegsApp;
use crate::library_view::Side;
use crate::library_menu::MenuState;
use crate::marks_gpui::{paint_highlighter, paint_pencil};

/// Folder reads under way at once.
const READS: usize = 8;
/// How often the cards and drives are looked for while the panel shows.
const VOLUMES: Duration = Duration::from_secs(3);
/// Answers are gathered this long before the window takes them: on Windows
/// GPUI puts every task ahead of input.
const GATHER: Duration = Duration::from_millis(50);
/// How long a note stands in the grid's foot.
const NOTE: Duration = Duration::from_secs(4);
/// A folder that takes longer than this to open says it's being read.
const SLOW: Duration = Duration::from_millis(400);

pub enum Reply {
    /// The last says the folder isn't there.
    Read(PathBuf, u64, Result<Contents, ()>, bool),
    Volumes(Vec<Volume>),
    /// A folder read to be opened.
    Opening(u64, Section, PathBuf, Result<Contents, ()>, bool),
    /// The empty folder the grid shows, read again.
    Browsed(PathBuf, Result<Contents, ()>, bool),
}

pub struct FoldersState {
    pub tree: Tree,
    pub focus: FocusHandle,
    scroll: f64,
    viewport: f64,
    cursor: Option<Cursor>,
    send: Sender<Reply>,
    /// Whether the counts were made pairing RAWs with their camera pictures.
    pairing: Option<bool>,
    /// The open folder and its photographs, to count it again as they change.
    open_count: Option<(PathBuf, usize)>,
    /// The folder being opened.
    opening: Option<u64>,
    ticket: u64,
    /// The grid's foot says this instead of the count for a moment.
    pub note: Option<(String, u64)>,
    /// The edge is being dragged: where from, and the width then.
    pub resizing: Option<(f64, f64)>,
    polling: bool,
    listing_volumes: bool,
    /// Scroll to the open folder once it's there.
    reveal: bool,
    /// Moves and copies finished when last read.
    transferred: u64,
    /// Chosen in the panel: it shows already, so the panel stays put.
    clicked: Option<PathBuf>,
}

impl FoldersState {
    pub fn new(cx: &mut Context<NegsApp>) -> Self {
        let (send, replies): (Sender<Reply>, Receiver<Reply>) = async_channel::unbounded();
        cx.spawn(async move |this, cx| {
            while let Ok(first) = replies.recv().await {
                cx.background_executor().timer(GATHER).await;
                let mut batch = vec![first];
                while let Ok(more) = replies.try_recv() {
                    batch.push(more);
                }
                let updated = this.update(cx, |app, cx| {
                    if batch.into_iter().fold(false, |any, r| apply(app, r, cx) | any) {
                        cx.notify();
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        FoldersState {
            tree: Tree::new(folder_tree::config()),
            focus: cx.focus_handle(),
            scroll: 0.0,
            viewport: 0.0,
            cursor: None,
            send,
            pairing: None,
            open_count: None,
            opening: None,
            ticket: 0,
            note: None,
            resizing: None,
            polling: false,
            listing_volumes: false,
            reveal: false,
            transferred: 0,
            clicked: None,
        }
    }

    /// The folders `path` holds, as last read.
    pub fn held(&self, path: &std::path::Path) -> usize {
        self.tree.held(path)
    }

    /// Scrolls the least that shows `index`.
    fn show_row(&mut self, rows: &[Row], index: usize) {
        let (tops, _) = folder_tree::tops(rows);
        let (top, bottom) = (tops[index], tops[index] + rows[index].height());
        if top < self.scroll {
            self.scroll = top;
        } else if bottom > self.scroll + self.viewport {
            self.scroll = bottom - self.viewport;
        }
    }
}

fn pairing(app: &NegsApp) -> bool {
    !app.model.prefs.library.separate_camera_jpegs
}

/// The panel is on screen, so it may read.
fn showing(app: &NegsApp) -> bool {
    app.grid.shown && app.model.shelf.in_grid && crate::library_view::side(app) == Some(Side::Folders)
}

/// Reads `path` on a thread of its own: a drive that hangs holds only that.
fn read(send: Sender<Reply>, path: PathBuf, pairing: bool, reply: impl FnOnce(PathBuf, Result<Contents, ()>, bool) -> Reply + Send + 'static) {
    let _ = std::thread::Builder::new().name("folder".into()).spawn(move || {
        let result = negs_library::folder::contents(&path, pairing).map_err(|_| ());
        let gone = result.is_err() && matches!(path.try_exists(), Ok(false));
        let _ = send.send_blocking(reply(path, result, gone));
    });
}

/// An answer from a reading thread; true if the window should draw again.
fn apply(app: &mut NegsApp, reply: Reply, cx: &mut Context<NegsApp>) -> bool {
    match reply {
        Reply::Read(path, ticket, result, gone) => {
            app.folders.tree.set_gone(&path, gone);
            app.folders.tree.apply(&path, ticket, result)
        }
        Reply::Browsed(path, result, gone) => {
            app.folders.tree.set_gone(&path, gone);
            if app.model.browsed().is_none_or(|b| b.folder != path) {
                return false;
            }
            // Photographs have come: they show. Else its folders are counted.
            match folder_tree::opening(&path, &result) {
                Opening::Open(first) => app.model.open(&first),
                Opening::Empty(folders) => app.model.browse(path.clone(), folders),
                Opening::Say(words) => say(app, words, cx),
            }
            app.folders.tree.keep(&path, result);
            app.after_model_update(cx);
            true
        }
        Reply::Volumes(volumes) => {
            app.folders.listing_volumes = false;
            // Drawn if they changed, and while reads are under way (those
            // waiting their turn behind a stuck one start as it draws).
            app.folders.tree.set_volumes(volumes) | (app.folders.tree.busy() && showing(app))
        }
        Reply::Opening(ticket, section, path, result, gone) => {
            if app.folders.opening != Some(ticket) {
                return false;
            }
            app.folders.opening = None;
            app.folders.note = None;
            if !showing(app) || !app.grid.covers() {
                return true;
            }
            let outcome = if gone { Opening::Say(no_longer_there(&path)) } else { folder_tree::opening(&path, &result) };
            app.folders.tree.set_gone(&path, gone);
            app.folders.tree.keep(&path, result);
            match outcome {
                Opening::Open(first) => {
                    app.model.open(&first);
                    app.after_model_update(cx);
                    if app.model.source.as_deref() != Some(first.as_path()) {
                        say(app, format!("“{}” can’t be opened.", folder_tree::folder_name(&path)), cx);
                    }
                }
                // The folder is the chosen one all the same, and unfolds
                // where it was clicked.
                Opening::Empty(folders) => {
                    if folders > 0 {
                        app.folders.tree.expand(section, &path);
                    }
                    app.model.browse(path, folders);
                    app.after_model_update(cx);
                }
                Opening::Say(words) => say(app, words, cx),
            }
            true
        }
    }
}

pub fn no_longer_there(path: &std::path::Path) -> String {
    format!("“{}” is no longer there.", folder_tree::folder_name(path))
}

/// Reads the empty folder the grid shows again: photographs may have come.
fn look_again(app: &mut NegsApp) {
    if let Some(browsed) = app.model.browsed() {
        read(app.folders.send.clone(), browsed.folder.clone(), pairing(app), Reply::Browsed);
    }
}

/// Says something in the grid's foot for a few seconds.
fn say(app: &mut NegsApp, words: String, cx: &mut Context<NegsApp>) {
    app.folders.ticket += 1;
    let serial = app.folders.ticket;
    app.folders.note = Some((words, serial));
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(NOTE).await;
        let _ = this.update(cx, |app, cx| {
            if app.folders.note.as_ref().is_some_and(|n| n.1 == serial) {
                app.folders.note = None;
                cx.notify();
            }
        });
    })
    .detach();
}

/// Opens `path` in the grid, once it's been read.
pub fn open(app: &mut NegsApp, section: Section, path: PathBuf, cx: &mut Context<NegsApp>) {
    // Renamed or unplugged: its row stays to be found, and says so. It's
    // read once more below, in case it is back.
    if app.folders.tree.is_gone(&path) {
        say(app, no_longer_there(&path), cx);
    }
    // The folder behind the grid, with photographs: they come back as they are.
    if !app.folders.tree.is_gone(&path) && app.model.shelf.library.as_ref().is_some_and(|l| l.folder().is_some_and(|f| same_path(f, &path)) && l.item_count() > 0) {
        app.folders.opening = None;
        app.folders.note = None;
        app.model.stop_browsing();
        app.folders.tree.show_open();
        app.folders.clicked = Some(path);
        app.after_model_update(cx);
        return;
    }
    app.folders.tree.enter(&path);
    app.folders.clicked = Some(path.clone());
    app.folders.ticket += 1;
    let ticket = app.folders.ticket;
    app.folders.opening = Some(ticket);
    let name = folder_tree::folder_name(&path);
    read(app.folders.send.clone(), path, pairing(app), move |path, result, gone| Reply::Opening(ticket, section, path, result, gone));
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(SLOW).await;
        let _ = this.update(cx, |app, cx| {
            if app.folders.opening == Some(ticket) {
                app.folders.note = Some((format!("Reading “{name}”…"), ticket));
                cx.notify();
            }
        });
    })
    .detach();
}

/// ⇧F, the title bar's icon, the folder's name: the panel shows or hides
/// (remembered). Only in the grid, and not while it flies.
pub fn toggle(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    if !app.grid.covers() {
        return;
    }
    let folders = crate::library_view::side(app) != Some(Side::Folders);
    // The Library's own list takes the folders' place while it's browsed.
    show(app, if folders { Some(Side::Folders) } else { app.model.browsing_library().then_some(Side::Library) }, window, cx);
}

/// The column beside the grid shows `side`, or folds away.
pub fn show(app: &mut NegsApp, side: Option<Side>, window: &mut Window, cx: &mut Context<NegsApp>) {
    app.close_menu();
    let from = app.grid.left();
    app.library_view.tab = side;
    app.model.prefs.folders_shown = side == Some(Side::Folders);
    app.model.prefs.save();
    if side == Some(Side::Folders) {
        app.folders.tree.refresh();
        app.folders.reveal = true;
    } else {
        app.folders.opening = None;
        app.folders.note = None;
        app.folders.resizing = None;
        if app.folders.focus.is_focused(window) {
            window.focus(&app.focus_handle, cx);
        }
    }
    crate::grid::slide_panel(app, from);
    cx.notify();
}

/// Back from another app: what shows is read again.
pub fn refresh(app: &mut NegsApp) {
    app.folders.tree.refresh();
    look_again(app);
}

/// The pointer moves with the edge held.
pub fn resize(app: &mut NegsApp, x: f64) {
    if let Some((start, width)) = app.folders.resizing {
        let width = (width + x - start).clamp(rules::PANEL_WIDTHS.0, rules::PANEL_WIDTHS.1).round();
        if width != app.model.prefs.folders_width {
            app.model.prefs.folders_width = width;
            crate::grid::relayout_and_request(app);
        }
    }
}

pub fn end_resize(app: &mut NegsApp) -> bool {
    if app.folders.resizing.take().is_none() {
        return false;
    }
    app.model.prefs.save();
    true
}

/// Looks for cards and drives now and every few seconds while the panel
/// shows.
fn poll_volumes(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.folders.polling {
        return;
    }
    app.folders.polling = true;
    cx.spawn(async move |this, cx| {
        loop {
            let going = this.update(cx, |app, _| {
                if !showing(app) {
                    app.folders.polling = false;
                    return false;
                }
                // One at a time: a sick drive can keep it waiting.
                if !app.folders.listing_volumes {
                    app.folders.listing_volumes = true;
                    let send = app.folders.send.clone();
                    let _ = std::thread::Builder::new().name("volumes".into()).spawn(move || {
                        let _ = send.send_blocking(Reply::Volumes(folder_tree::volumes()));
                    });
                }
                true
            });
            if !going.unwrap_or(false) {
                break;
            }
            cx.background_executor().timer(VOLUMES).await;
        }
    })
    .detach();
}

/// Follows the model and the pins, keeps the scroll in range and starts the
/// reads the rows in view ask for. The rows.
fn follow(app: &mut NegsApp, height: f64, cx: &mut Context<NegsApp>) -> Rc<Vec<Row>> {
    poll_volumes(app, cx);
    let pairing = pairing(app);
    let open = match app.model.browsed() {
        Some(browsed) => Some((browsed.folder.clone(), 0)),
        None => app.model.shelf.library.as_ref().and_then(|l| Some((l.folder()?.to_path_buf(), l.item_count()))),
    };
    // Photographs went somewhere: every count may have changed.
    let finished = app.model.transfers_finished();
    if app.folders.transferred != finished {
        app.folders.transferred = finished;
        app.folders.tree.refresh();
        look_again(app);
    }
    let folders = &mut app.folders;
    folders.viewport = height;
    folders.tree.set_pins(&app.model.prefs.pinned_folders);
    if folders.tree.set_open(open.as_ref().map(|o| o.0.as_path())) {
        folders.reveal = open.as_ref().map(|o| &o.0) != folders.clicked.take().as_ref();
        folders.cursor = None;
    }
    if folders.pairing.replace(pairing).is_some_and(|p| p != pairing) {
        folders.tree.forget();
    }
    if folders.open_count != open {
        if let (Some(before), Some(now)) = (&folders.open_count, &open)
            && before.0 == now.0
        {
            folders.tree.stale(&now.0);
        }
        folders.open_count = open;
    }
    let rows = folders.tree.rows();
    if folders.reveal {
        let at = rows.iter().position(|r| r.folder().is_some_and(|f| f.open && f.section != folder_tree::Section::Pinned));
        if let Some(at) = at {
            folders.show_row(&rows, at);
            // Its neighbours may still be coming in above it.
            folders.reveal = rows[at].folder().is_some_and(|f| f.photos.is_none() && !f.failed);
        }
    }
    let content = folder_tree::tops(&rows).1;
    folders.scroll = folders.scroll.min((content - height).max(0.0)).max(0.0);
    let view = folder_tree::visible(&rows, folders.scroll, height);
    for (path, ticket) in folders.tree.take_jobs(&rows, view, Instant::now(), READS) {
        read(folders.send.clone(), path, pairing, move |path, result, gone| Reply::Read(path, ticket, result, gone));
    }
    rows
}

/// How wide `text` draws on one line.
pub fn text_width(window: &Window, text: &str, font: gpui::Font, size: f32) -> f64 {
    // A file's name may hold a newline; a line can't.
    let text = text.replace('\n', " ");
    let run = gpui::TextRun { len: text.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().shape_line(text.into(), px(size), &[run], None).width) as f64
}

/// The panel's top: under the title bar and the column's tabs.
fn top(app: &NegsApp) -> f64 {
    (crate::titlebar::TITLEBAR_HEIGHT + crate::library_view::tabs_height(app)) as f64
}

/// The chevron: pointing right, or down when open.
fn chevron(open: bool, color: gpui::Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window, _| {
            let (x, y) = (f32::from(b.origin.x) + (f32::from(b.size.width) - 8.0) / 2.0, f32::from(b.origin.y) + (f32::from(b.size.height) - 8.0) / 2.0);
            let points = if open { [(0.8, 2.0), (4.0, 6.0), (7.2, 2.0)] } else { [(2.0, 0.8), (6.0, 4.0), (2.0, 7.2)] };
            let mut path = PathBuilder::stroke(px(1.3));
            path.move_to(point(px(x + points[0].0), px(y + points[0].1)));
            for p in &points[1..] {
                path.line_to(point(px(x + p.0), px(y + p.1)));
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full()
}

fn folder_row(app: &NegsApp, window: &Window, index: usize, folder: &Folder, focused: bool, cx: &mut Context<NegsApp>) -> gpui::Stateful<gpui::Div> {
    let theme = &app.theme;
    let width = app.model.prefs.folders_width;
    let count = folder.photos.filter(|&n| n > 0).map(|n| n.to_string());
    let digits = count.as_ref().map_or(0, String::len);
    let indent = folder_tree::indent(folder.depth, width, digits);
    // Cut by measuring: GPUI keeps the uncut layout of text it first sized
    // freely, so its own "…" never shows.
    let room = width - 4.0 - folder_tree::ROW_PAD - indent - if digits == 0 { 0.0 } else { 8.0 + 7.0 * digits as f64 };
    let weight = if folder.open { FontWeight::SEMIBOLD } else { FontWeight::NORMAL };
    let shown_name = negs_app::sheet_rules::fit_end(&folder.name, room, |t| text_width(window, t, theme.ui_font(weight), 13.0));
    let cursor = focused && app.folders.cursor.as_ref().is_some_and(|c| c.0 == folder.section && c.1 == folder.path);
    let (plain, highlighter) = (theme.tokens.plain, theme.tokens.highlighter);
    let (accent, ink, hover, active) = (theme.accent, theme.highlighter_ink, theme.subtle_hover, theme.subtle_active);
    let name = div()
        .relative()
        .min_w_0()
        .h(px(18.0))
        // The open folder's mark: the highlighter goes under the words, the
        // pencil over them.
        .when(folder.open && highlighter, |d| d.child(highlight(plain, ink)))
        .child(
            div()
                .relative()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(13.0))
                .line_height(px(18.0))
                .when(folder.open, |d| d.font_weight(FontWeight::SEMIBOLD))
                .child(shown_name.replace('\n', " ")),
        )
        .when(folder.open && !highlighter, |d| d.child(pencil(plain, accent)));
    let (path, section, expandable) = (folder.path.clone(), folder.section, folder.expandable);
    let toggle_path = path.clone();
    let menu_path = path.clone();
    let mut box_ = div().id(("folder-chevron", index)).flex_none().w(px(20.0)).h_full();
    if expandable {
        box_ = box_.child(chevron(folder.expanded, theme.dim)).on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.folders.cursor = Some((section, toggle_path.clone()));
            app.folders.tree.toggle(section, &toggle_path);
            cx.notify();
        }));
    }
    // A drop would go here.
    let target = app.drag.target().is_some_and(|(s, p)| s == folder.section && p == folder.path);
    div()
        .id(("folder", index))
        .relative()
        .when(target, |d| d.bg(active).child(div().absolute().inset_0().border_1().border_color(accent).rounded(px(3.0))))
        .flex()
        .items_center()
        .w_full()
        .h(px(folder_tree::ROW as f32))
        .pl(px(6.0 + indent as f32))
        .pr(px(14.0))
        .text_color(if folder.gone { theme.dim } else if folder.open { theme.paper } else if folder.failed { theme.dim } else { theme.label })
        .cursor_pointer()
        .when(cursor, |d| d.bg(active))
        .when(!cursor, |d| d.hover(move |s| s.bg(hover)))
        .child(box_)
        .child(div().flex_1().min_w_0().h_full().overflow_hidden().flex().items_center().child(name))
        .children(count.map(|n| div().flex_none().ml(px(8.0)).text_size(px(11.0)).text_color(theme.dim).child(n)))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.folders.cursor = Some((section, path.clone()));
            open(app, section, path.clone(), cx);
            cx.notify();
        }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, event: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let pinned = app.model.prefs.pinned_folders.iter().any(|p| *p == menu_path);
                app.menu = Some(MenuState::new(event.position, crate::library_menu::folder_entries(&menu_path, pinned)));
                cx.notify();
            }),
        )
}

/// The highlighter's swipe behind the open folder's name.
fn highlight(plain: bool, ink: gpui::Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window, _| {
            let r = Bounds { origin: point(b.origin.x, b.origin.y + b.size.height - px(7.0)), size: size(b.size.width, px(5.0)) };
            paint_highlighter(window, r, plain, 2.0, ink);
        },
    )
    .absolute()
    .inset_0()
}

/// The pencil under it.
fn pencil(plain: bool, accent: gpui::Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |b: Bounds<Pixels>, (), window, _| paint_pencil(window, b, plain, negs_marks::PENCIL_WIDTH as f32, accent),
    )
    .absolute()
    .left_0()
    .right_0()
    .bottom(px(-4.0))
    .h(px(5.0))
}

/// The panel's top and bottom in the window, if it shows and `x` is over it
/// (short of the grip at its edge).
pub fn bounds_at(app: &NegsApp, x: f64) -> Option<(f64, f64)> {
    let left = app.grid.left();
    let height = app.folders.viewport;
    (showing(app) && app.grid.covers() && x >= 0.0 && x < left - 4.0).then(|| (top(app), top(app) + height))
}

/// The folder row at a point in the window.
pub fn row_at(app: &NegsApp, x: f64, y: f64) -> Option<Folder> {
    let (top, bottom) = bounds_at(app, x)?;
    if y < top || y >= bottom {
        return None;
    }
    let rows = app.folders.tree.rows();
    let (tops, _) = folder_tree::tops(&rows);
    let at = y - top + app.folders.scroll;
    let index = (0..rows.len()).find(|&i| at >= tops[i] && at < tops[i] + rows[i].height())?;
    rows[index].folder().cloned()
}

/// Scrolls the panel; false at an end.
pub fn scroll_by(app: &mut NegsApp, by: f64) -> bool {
    let content = folder_tree::tops(&app.folders.tree.rows()).1;
    let to = (app.folders.scroll + by).clamp(0.0, (content - app.folders.viewport).max(0.0));
    let moved = to != app.folders.scroll;
    app.folders.scroll = to;
    app.folders.reveal = false;
    moved
}

/// The panel, `width` × `height`, for the grid to place.
pub fn render(app: &mut NegsApp, width: f64, height: f64, window: &mut Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let rows = if showing(app) { follow(app, height, cx) } else { app.folders.tree.rows() };
    let (tops, content) = folder_tree::tops(&rows);
    let scroll = app.folders.scroll;
    let view = folder_tree::visible(&rows, scroll, height);
    let focused = app.folders.focus.is_focused(window);
    let mut panel = div()
        .id("folders")
        .relative()
        .w(px(width as f32))
        .h(px(height as f32))
        .overflow_hidden()
        .bg(app.theme.panel)
        .font(app.theme.ui_font(FontWeight::NORMAL))
        .track_focus(&app.folders.focus)
        .on_key_down(cx.listener(key_down))
        .on_scroll(cx.listener(|app, event: &ScrollEvent, _, cx| {
            cx.stop_propagation();
            let dy = match event.delta {
                ScrollDelta::Pixels(p) => f32::from(p.y) as f64,
                ScrollDelta::Lines(l) => l.y as f64 * folder_tree::ROW,
            };
            app.folders.reveal = false;
            app.folders.scroll = (app.folders.scroll - dy).max(0.0);
            cx.notify();
        }))
        // The sheet's under it takes none of these.
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, window, cx| {
                cx.stop_propagation();
                app.close_menu();
                window.focus(&app.folders.focus, cx);
                cx.notify();
            }),
        )
        .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.stop_propagation()));
    for index in view {
        // Short of the edge, which is the grip's.
        let slot = div().absolute().left_0().right(px(4.0)).top(px((tops[index] - scroll) as f32)).h(px(rows[index].height() as f32));
        let slot = match &rows[index] {
            Row::Heading(section) => slot.flex().items_end().px(px(16.0)).pb(px(4.0)).child(
                div().text_size(px(11.0)).font_weight(FontWeight::SEMIBOLD).text_color(app.theme.dim).child(section.title()),
            ),
            Row::Folder(folder) => slot.child(folder_row(app, window, index, folder, focused, cx)),
        };
        panel = panel.child(slot);
    }
    // A thin knob at the right while there's more than fits.
    if let Some((y, length)) = rules::bar_knob(scroll, content, height) {
        let color = app.theme.track;
        panel = panel.child(
            canvas(|_, _, _| {}, move |b: Bounds<Pixels>, (), window, _| window.paint_quad(fill(b, color).corner_radii(px(2.0))))
                .absolute()
                .right(px(3.0))
                .top(px(y as f32))
                .w(px(4.0))
                .h(px(length as f32)),
        );
    }
    // The rules at the top and the right, over the rows.
    let line = app.theme.line;
    panel
        .child(div().absolute().top_0().left_0().right_0().h(px(1.0)).bg(line))
        .child(div().absolute().top_0().bottom_0().right_0().w(px(1.0)).bg(line))
        .into_any_element()
}

/// ↑ ↓ move, → ← expand and fold, Enter opens, Esc gives the keys back to
/// the grid. Every other key goes on.
fn key_down(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) {
    if event.keystroke.modifiers.modified() || !app.grid.covers() {
        return;
    }
    let key = match event.keystroke.key.as_str() {
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "enter" => Key::Enter,
        "escape" => {
            window.focus(&app.focus_handle, cx);
            cx.stop_propagation();
            return cx.notify();
        }
        _ => return,
    };
    cx.stop_propagation();
    let folders = &mut app.folders;
    folders.reveal = false;
    let chosen = folders.tree.key(key, &mut folders.cursor);
    let rows = folders.tree.rows();
    if let Some((section, path)) = folders.cursor.clone()
        && let Some(at) = rows.iter().position(|r| r.folder().is_some_and(|f| f.section == section && f.path == path))
    {
        folders.show_row(&rows, at);
    }
    if let Some(path) = chosen {
        let section = app.folders.cursor.as_ref().map_or(Section::Places, |c| c.0);
        open(app, section, path, cx);
    }
    cx.notify();
}

/// Pin or Unpin, from a row's menu.
pub fn set_pinned(app: &mut NegsApp, path: &Path, pinned: bool) {
    let pins = &mut app.model.prefs.pinned_folders;
    pins.retain(|p| p != path);
    if pinned {
        pins.push(path.to_path_buf());
    }
    app.model.prefs.save();
}
