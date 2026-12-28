//! Dragging photographs out of the grid onto a folder of the panel: the
//! press that may become one, the picture following the pointer, the folder
//! under it, and the drop (`Model::transfer_photos` moves or copies).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, Bounds, ContentMask, Context, InteractiveElement, IntoElement, Modifiers, MouseButton, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    ScrollDelta, ScrollEvent, Styled, Window, canvas, div, point, prelude::FluentBuilder, px, size,
};
use gpui::FontWeight;
use negs_app::folder_tree::{self, Section};
use negs_app::session::same_path;
use negs_library::Item;
use negs_library::transfer::Kind;

use crate::NegsApp;
use crate::library_view::Side;
use crate::thumbs::Thumb;

/// How far the pointer goes before a press is a drag.
const THRESHOLD: f64 = 4.0;
/// Held this long over a folded folder, it unfolds.
const UNFOLD: Duration = Duration::from_millis(700);
/// The panel scrolls with the pointer this close to its top or bottom.
const EDGE: f64 = 28.0;
const TICK: Duration = Duration::from_millis(16);
/// The picture's longest side.
const PICTURE: f64 = 88.0;

#[derive(Default)]
pub struct DragState {
    press: Option<Press>,
    drag: Option<Drag>,
    /// Counts what the pointer has been over, so a late timer is dropped.
    serial: u64,
    scrolling: bool,
}

struct Press {
    item: Item,
    at: (f64, f64),
    modifiers: Modifiers,
    /// Pressed on a selected photograph: the click waits for the release,
    /// so that the selection can be dragged.
    click_later: bool,
    thumb: Option<Arc<Thumb>>,
}

struct Drag {
    photos: Vec<PathBuf>,
    /// Some go with versions that weren't picked up.
    with_duplicates: bool,
    thumb: Option<Arc<Thumb>>,
    at: (f64, f64),
    /// The folder row under the pointer.
    over: Option<(Section, PathBuf)>,
    /// Whether that row takes a drop.
    takes: bool,
    /// Whether each folder is on the open one's volume, once known.
    same_volume: HashMap<PathBuf, Option<bool>>,
}

impl DragState {
    pub fn active(&self) -> bool {
        self.drag.is_some()
    }

    /// The row a drop would go to.
    pub fn target(&self) -> Option<(Section, &std::path::Path)> {
        self.drag.as_ref().filter(|d| d.takes).and_then(|d| d.over.as_ref()).map(|(s, p)| (*s, p.as_path()))
    }
}

/// A press on a photograph in the grid. True if the caller is to click it
/// now, false if the click waits for the release.
pub fn press(app: &mut NegsApp, item: &Item, at: (f64, f64), modifiers: Modifiers, thumb: Option<Arc<Thumb>>) -> bool {
    let click_later = app.model.shelf.selection.contains(item);
    app.drag.press = Some(Press { item: item.clone(), at, modifiers, click_later, thumb });
    !click_later
}

/// The pointer moves, over the grid or (dragging) anywhere in the window.
pub fn moved(app: &mut NegsApp, event: &MouseMoveEvent, cx: &mut Context<NegsApp>) {
    let at = (f32::from(event.position.x) as f64, f32::from(event.position.y) as f64);
    if event.pressed_button != Some(MouseButton::Left) {
        // The button came up somewhere unheard of: nothing is dropped.
        app.drag.press = None;
        if app.drag.drag.take().is_some() {
            cx.notify();
        }
        return;
    }
    if app.drag.drag.is_none() {
        let far = app.drag.press.as_ref().is_some_and(|p| (at.0 - p.at.0).hypot(at.1 - p.at.1) > THRESHOLD);
        if far && crate::library_view::side(app).is_some() && app.grid.covers() && !app.library_view.busy {
            start(app, at);
            cx.notify();
        }
        return;
    }
    if let Some(drag) = &mut app.drag.drag {
        drag.at = at;
    }
    aim(app, cx);
    cx.notify();
}

fn start(app: &mut NegsApp, at: (f64, f64)) {
    let Some(press) = app.drag.press.take() else { return };
    let selection = &app.model.shelf.selection;
    // Part of the selection, the whole selection comes; else it alone.
    let items = if selection.contains(&press.item) { app.model.ordered_selection() } else { vec![press.item.clone()] };
    let mut seen = HashSet::new();
    let photos: Vec<PathBuf> = items.iter().map(|i| i.photo.clone()).filter(|p| seen.insert(p.clone())).collect();
    if photos.is_empty() {
        return;
    }
    let picked: HashSet<&Item> = items.iter().collect();
    let with_duplicates = app.model.shelf.library.as_ref().is_some_and(|l| {
        photos.iter().any(|photo| {
            let versions = l.duplicates(photo);
            !versions.is_empty()
                && (!picked.contains(&Item::photo(photo)) || versions.iter().any(|id| !picked.contains(&Item::duplicate(photo, id.as_str()))))
        })
    });
    app.close_menu();
    app.drag.drag = Some(Drag { photos, with_duplicates, thumb: press.thumb, at, over: None, takes: false, same_volume: HashMap::new() });
}

/// Finds the row under the pointer, and starts what hovering there does.
fn aim(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    let Some(drag) = &app.drag.drag else { return };
    let at = drag.at;
    let library = crate::library_view::side(app) == Some(Side::Library);
    let (over, failed) = if library {
        (crate::library_view::folder_at(app, at).map(|path| (Section::Places, path)), false)
    } else {
        let row = crate::folders::row_at(app, at.0, at.1);
        (row.as_ref().map(|r| (r.section, r.path.clone())), row.is_some_and(|r| r.failed))
    };
    // The folder the grid shows takes nothing.
    let open = app.model.browsed().map(|b| b.folder.clone()).or_else(|| app.model.shelf.library.as_ref().and_then(|l| l.folder()).map(PathBuf::from));
    let takes = !failed && over.as_ref().is_some_and(|(_, path)| open.as_deref().is_none_or(|o| !same_path(o, path)));
    let changed = app.drag.drag.as_ref().is_some_and(|d| d.over != over);
    if let Some(drag) = &mut app.drag.drag {
        drag.over = over.clone();
        drag.takes = takes;
    }
    if changed {
        app.drag.serial += 1;
        if let (Some(open), Some((_, path))) = (open, over.as_ref()) {
            ask_volume(app, open, path.clone(), cx);
        }
        unfold_later(app, cx);
    }
    scroll_near_edges(app, cx);
}

/// Asks, off the UI thread, whether `folder` is on the open one's volume.
fn ask_volume(app: &mut NegsApp, open: PathBuf, folder: PathBuf, cx: &mut Context<NegsApp>) {
    let Some(drag) = &mut app.drag.drag else { return };
    if drag.same_volume.contains_key(&folder) {
        return;
    }
    drag.same_volume.insert(folder.clone(), None);
    let (send, answer) = async_channel::bounded(1);
    let asked = folder.clone();
    // A thread of its own: a drive that hangs holds only that.
    let _ = std::thread::Builder::new().name("volume".into()).spawn(move || {
        let _ = send.send_blocking(negs_library::transfer::same_volume(&open, &asked));
    });
    cx.spawn(async move |this, cx| {
        let Ok(same) = answer.recv().await else { return };
        let _ = this.update(cx, |app, cx| {
            if let Some(drag) = &mut app.drag.drag {
                drag.same_volume.insert(folder, same);
                cx.notify();
            }
        });
    })
    .detach();
}

fn unfold_later(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    let serial = app.drag.serial;
    cx.spawn(async move |this, cx| {
        cx.background_executor().timer(UNFOLD).await;
        let _ = this.update(cx, |app, cx| {
            if app.drag.serial != serial {
                return;
            }
            let Some((section, path)) = app.drag.drag.as_ref().and_then(|d| d.over.clone()) else { return };
            if crate::library_view::side(app) == Some(Side::Library) {
                app.library_view.unfold(&path);
            } else {
                app.folders.tree.expand(section, &path);
            }
            cx.notify();
        });
    })
    .detach();
}

/// How far the panel scrolls each tick with the pointer here: faster nearer
/// the edge.
fn edge_speed(y: f64, top: f64, bottom: f64) -> f64 {
    let into = |d: f64| ((EDGE - d) / EDGE).clamp(0.0, 1.0) * 12.0;
    if y < top + EDGE {
        -into(y - top)
    } else if y > bottom - EDGE {
        into(bottom - y)
    } else {
        0.0
    }
}

fn scroll_near_edges(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.drag.scrolling {
        return;
    }
    app.drag.scrolling = true;
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(TICK).await;
            let going = this.update(cx, |app, cx| {
                let speed = app.drag.drag.as_ref().and_then(|d| crate::folders::bounds_at(app, d.at.0).map(|(top, bottom)| edge_speed(d.at.1, top, bottom)));
                match speed.filter(|&s| s != 0.0) {
                    Some(speed) => {
                        if crate::folders::scroll_by(app, speed) {
                            aim(app, cx);
                            cx.notify();
                        }
                        true
                    }
                    None => {
                        app.drag.scrolling = false;
                        false
                    }
                }
            });
            if !going.unwrap_or(false) {
                break;
            }
        }
    })
    .detach();
}

/// The button comes up: a drop, or the click that waited.
pub fn release(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if let Some(press) = app.drag.press.take() {
        if press.click_later && app.drag.drag.is_none() {
            crate::strip::click(&mut app.model, &press.item, &press.modifiers, false);
            app.after_model_update(cx);
            cx.notify();
        }
        return;
    }
    let Some(drag) = app.drag.drag.take() else { return };
    app.drag.serial += 1;
    if let (true, Some((_, folder)), true) = (drag.takes, &drag.over, app.grid.covers())
        && !app.folders.tree.is_gone(folder)
    {
        if app.model.browsing_imports() {
            // Their places in the Library change with them.
            crate::library_view::ask_to_move(app, drag.photos.into_iter().collect(), folder.clone(), cx);
        } else {
            let kind = kind_for(&drag, folder);
            app.folders.tree.enter(folder);
            app.model.transfer_photos(&drag.photos, folder.clone(), kind);
            app.after_model_update(cx);
        }
    }
    cx.notify();
}

/// Esc: nothing is dropped. True if something was being dragged.
pub fn cancel(app: &mut NegsApp) -> bool {
    app.drag.press = None;
    app.drag.serial += 1;
    app.drag.drag.take().is_some()
}

/// A move within a volume, a copy to another, and a copy while that's
/// unknown: the originals stay when in doubt.
fn kind_for(drag: &Drag, folder: &PathBuf) -> Kind {
    if drag.same_volume.get(folder) == Some(&Some(true)) { Kind::Move } else { Kind::Copy }
}

fn label(kind: Kind, photos: usize, folder: &str, with_duplicates: bool) -> String {
    let verb = if kind == Kind::Move { "Move" } else { "Copy" };
    let duplicates = if with_duplicates { ", duplicates too" } else { "" };
    format!("{verb} {photos} to “{folder}”{duplicates}")
}

/// Over everything while dragging: it hears the pointer wherever it is, and
/// draws what follows it.
pub fn render(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if app.drag.drag.is_some() && !app.grid.covers() {
        cancel(app);
    }
    let drag = app.drag.drag.as_ref()?;
    let theme = &app.theme;
    let window_size = window.viewport_size();
    let (w, h) = (f32::from(window_size.width) as f64, f32::from(window_size.height) as f64);
    let words = match &drag.over {
        Some((_, folder)) if app.folders.tree.is_gone(folder) => Some(crate::folders::no_longer_there(folder)),
        Some((_, folder)) if drag.takes => {
            let kind = if app.model.browsing_imports() { Kind::Move } else { kind_for(drag, folder) };
            let refused = app.model.transfer_refusal(kind);
            Some(refused.map(str::to_string).unwrap_or_else(|| label(kind, drag.photos.len(), &folder_tree::folder_name(folder), drag.with_duplicates)))
        }
        _ => None,
    };
    // To the window's room, the folder's name first.
    let words = words.map(|words| negs_app::sheet_rules::fit_words(&words, w - 36.0, |t| crate::folders::text_width(window, t, theme.ui_font(FontWeight::NORMAL), 12.0)));
    let tag_width = words.as_ref().map_or(0.0, |t| crate::folders::text_width(window, t, theme.ui_font(FontWeight::NORMAL), 12.0) + 18.0);
    let ratio = drag.thumb.as_ref().map_or(1.5, |t| t.ratio());
    let (pw, ph) = if ratio >= 1.0 { (PICTURE, PICTURE / ratio) } else { (PICTURE * ratio, PICTURE) };
    let (x, y) = ((drag.at.0 + 12.0).min(w - pw - 8.0), (drag.at.1 + 8.0).min(h - ph - 34.0));
    let thumb = drag.thumb.clone();
    let picture = div()
        .absolute()
        .left(px(x as f32))
        .top(px(y as f32))
        .w(px(pw as f32))
        .h(px(ph as f32))
        .opacity(0.9)
        .bg(theme.panel)
        .child(
            canvas(
                |_, _, _| {},
                move |b: Bounds<Pixels>, _, window, _| {
                    let Some(thumb) = &thumb else { return };
                    window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                        let at = cover(b, thumb.width, thumb.height);
                        let _ = window.paint_image(at, at, Default::default(), thumb.image().clone(), 0, false);
                    });
                },
            )
            .size_full(),
        )
        .child(div().absolute().inset_0().border_1().border_color(theme.paper));
    let count = (drag.photos.len() > 1).then(|| {
        div()
            .absolute()
            .left(px((x + pw - 12.0) as f32))
            .top(px((y - 8.0) as f32))
            .min_w(px(20.0))
            .h(px(20.0))
            .px(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.0))
            .bg(theme.accent)
            .text_color(theme.panel)
            .text_size(px(11.0))
            .child(drag.photos.len().to_string())
    });
    let tag = words.map(|words| {
        div().absolute().left(px(x.min(w - tag_width - 8.0).max(8.0) as f32)).top(px((y + ph + 6.0) as f32)).child(
            div().px(px(8.0)).py(px(3.0)).rounded(px(4.0)).bg(theme.panel).border_1().border_color(theme.line).whitespace_nowrap().text_size(px(12.0)).text_color(theme.paper).child(words),
        )
    });
    Some(
        div()
            .id("drag")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .font(theme.ui_font(gpui::FontWeight::NORMAL))
            .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| moved(app, event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|app, _: &MouseUpEvent, _, cx| release(app, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|app, _: &MouseUpEvent, _, cx| release(app, cx)))
            .on_scroll(cx.listener(|app, event: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let dy = match event.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y) as f64,
                    ScrollDelta::Lines(l) => l.y as f64 * folder_tree::ROW,
                };
                if app.drag.drag.as_ref().is_some_and(|d| crate::folders::bounds_at(app, d.at.0).is_some()) && crate::folders::scroll_by(app, -dy) {
                    aim(app, cx);
                    cx.notify();
                }
            }))
            .child(picture)
            .when_some(count, |d, count| d.child(count))
            .when_some(tag, |d, tag| d.child(tag))
            .into_any_element(),
    )
}

/// `b` covered by a picture of this shape, cut at the sides or ends.
fn cover(b: Bounds<Pixels>, width: u32, height: u32) -> Bounds<Pixels> {
    let (bw, bh) = (f32::from(b.size.width), f32::from(b.size.height));
    let scale = (bw / width.max(1) as f32).max(bh / height.max(1) as f32);
    let (w, h) = (width as f32 * scale, height as f32 * scale);
    Bounds { origin: point(b.origin.x + px((bw - w) / 2.0), b.origin.y + px((bh - h) / 2.0)), size: size(px(w), px(h)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_label_says_which_and_doubt_copies() {
        let mut drag = Drag { photos: vec![], with_duplicates: false, thumb: None, at: (0.0, 0.0), over: None, takes: false, same_volume: HashMap::new() };
        let folder = PathBuf::from("/x/Roll 12");
        assert_eq!(kind_for(&drag, &folder), Kind::Copy);
        drag.same_volume.insert(folder.clone(), None);
        assert_eq!(kind_for(&drag, &folder), Kind::Copy);
        drag.same_volume.insert(folder.clone(), Some(false));
        assert_eq!(kind_for(&drag, &folder), Kind::Copy);
        drag.same_volume.insert(folder.clone(), Some(true));
        assert_eq!(kind_for(&drag, &folder), Kind::Move);
        assert_eq!(label(Kind::Move, 3, "Roll 12", false), "Move 3 to “Roll 12”");
        assert_eq!(label(Kind::Copy, 1, "Card", true), "Copy 1 to “Card”, duplicates too");
    }

    #[test]
    fn the_panel_scrolls_near_its_ends() {
        assert_eq!(edge_speed(300.0, 40.0, 800.0), 0.0);
        assert!(edge_speed(45.0, 40.0, 800.0) < edge_speed(60.0, 40.0, 800.0));
        assert!(edge_speed(795.0, 40.0, 800.0) > 0.0);
    }
}
