//! Review the checked files before changing either the Library or the disk.
mod options;

use crate::widgets::text_input::InlineTextState;
use negs_app::transfer::{self, Apply, Options, Progress};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use gpui::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, PathPromptOptions, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, px,
};
use negs_app::imports::Imports;

use crate::NegsApp;
use crate::alert::Alert;
use crate::theme_gpui::{hex_alpha, scale};
use crate::thumbs::Thumb;
use crate::widgets::controls::{GUTTER, ROW_HEIGHT, primary_button, render_outlined_button, render_tick_box, render_word_button, tracked_section_title};

struct Candidate {
    path: PathBuf,
    known: bool,
    checked: bool,
}

#[derive(Default)]
pub struct ImportCard {
    sources: Vec<PathBuf>,
    pub options: Options,
    pub apply: Apply,
    pub rename: bool,
    pub progress: Arc<Progress>,
    fields: Vec<InlineTextState>,
    dates: HashMap<usize, Option<negs_library::Taken>>,
    sequence: HashMap<PathBuf, (usize, PathBuf)>,
    scanning: bool,
    message: Option<String>,
    roots: BTreeSet<PathBuf>,
    photos: Vec<Candidate>,
    // New photographs come first. The All view includes the dimmed originals
    // from the current Library without ever making them selectable.
    new_count: usize,
    selected: usize,
    // Preserve manual exclusions even when their subfolder is hidden temporarily.
    unchecked: BTreeSet<PathBuf>,
    show_all: bool,
    previews: HashMap<usize, Option<Arc<Thumb>>>,
    pending: usize,
    cursor: usize,
    anchor: usize,
    columns: usize,
    scroll: gpui::UniformListScrollHandle,
}

impl ImportCard {
    fn replace_photos(&mut self, mut photos: Vec<Candidate>) {
        for p in self.photos.drain(..).filter(|p| !p.known) {
            if p.checked {
                self.unchecked.remove(&p.path);
            } else {
                self.unchecked.insert(p.path);
            }
        }
        for p in &mut photos {
            p.checked &= !self.unchecked.contains(&p.path);
        }
        self.new_count = photos.partition_point(|p| !p.known);
        self.selected = photos.iter().filter(|p| p.checked).count();
        self.cursor = 0;
        self.anchor = 0;
        self.photos = photos;
        self.update_sequence();
    }

    fn update_sequence(&mut self) {
        if !self.rename && !self.options.copy {
            return;
        }
        let mut paths = self.additions().photos;
        if let Some(p) = self.photos.get(self.cursor) {
            paths.insert(p.path.clone());
        }
        self.sequence.clear();
        for (i, group) in transfer::groups(&paths).into_iter().enumerate() {
            for path in &group {
                self.sequence.insert(path.clone(), (i, group[0].clone()));
            }
        }
    }

    fn check(&mut self, i: usize, on: bool, range: bool) {
        if !range {
            self.anchor = i;
        }
        self.cursor = i;
        for p in &mut self.photos[i.min(self.anchor)..=i.max(self.anchor)] {
            if !p.known && p.checked != on {
                p.checked = on;
                if on {
                    self.selected += 1;
                } else {
                    self.selected -= 1;
                }
            }
        }
        self.update_sequence();
    }

    fn additions(&self) -> Imports {
        let photos: BTreeSet<_> = self.photos.iter().filter(|p| p.checked && !p.known).map(|p| p.path.clone()).collect();
        let roots = self.roots.iter().filter(|root| photos.range((*root).clone()..).next().is_some_and(|p| p.starts_with(root))).cloned().collect();
        Imports { roots, photos, ..Default::default() }
    }
}

pub fn open(app: &mut NegsApp, paths: Vec<PathBuf>, cx: &mut Context<NegsApp>) {
    app.close_menu();
    let mut card = ImportCard { sources: paths, options: app.model.prefs.import_options.clone(), ..Default::default() };
    options::fields(&mut card, cx);
    app.library_view.card = Some(card);
    scan(app, cx);
}

pub fn rename(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.library_view.busy || !app.model.browsing_imports() {
        return;
    }
    let paths = crate::library_view::selected_paths(app);
    if paths.is_empty() {
        return;
    }
    let photos = paths.into_iter().map(|path| Candidate { path, known: false, checked: true }).collect();
    app.library_view.scan_id += 1;
    let mut card = ImportCard { rename: true, options: app.model.prefs.import_options.clone(), ..Default::default() };
    card.replace_photos(photos);
    options::fields(&mut card, cx);
    app.library_view.card = Some(card);
    cx.notify();
}

fn choose(directories: bool, cx: &mut Context<NegsApp>) {
    let receiver = cx.prompt_for_paths(PathPromptOptions { files: !directories, directories, multiple: true, prompt: Some("Choose".into()) });
    cx.spawn(async move |this, cx| {
        let Ok(result) = receiver.await else { return };
        let _ = this.update(cx, |app, cx| {
            let Some(card) = &mut app.library_view.card else { return };
            match result {
                Ok(Some(paths)) if !paths.is_empty() => {
                    card.sources = paths;
                    card.photos.clear();
                    card.unchecked.clear();
                    scan(app, cx);
                }
                Err(error) => app.tell(Alert::error(&error.to_string()), cx),
                _ => {}
            }
        });
    })
    .detach();
}

fn scan(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    let view = &mut app.library_view;
    let Some(card) = &mut view.card else { return };
    view.scan_id += 1;
    let id = view.scan_id;
    let paths = card.sources.clone();
    let recursive = card.options.recursive;
    cx.notify();
    if paths.is_empty() {
        return;
    }
    card.scanning = true;
    card.message = None;
    card.previews.clear();
    card.dates.clear();
    let skip_duplicates = card.options.skip_duplicates;
    card.pending = 0;
    let task = cx.background_executor().spawn(async move {
        let saved = Imports::load(&Imports::path())?;
        let mut candidates = Imports::default();
        let skipped = candidates.add(paths, recursive)?;
        candidates.respell(&saved);
        let probable = if skip_duplicates { transfer::probable_duplicates(&saved, &candidates.photos) } else { BTreeSet::new() };
        let mut photos: Vec<_> = candidates
            .photos
            .into_iter()
            .map(|path| {
                let known = saved.photos.contains(&path) || probable.contains(&path);
                Candidate { path, known, checked: !known }
            })
            .collect();
        photos.sort_by(|a, b| {
            a.known
                .cmp(&b.known)
                .then_with(|| a.path.parent().cmp(&b.path.parent()))
                .then_with(|| negs_library::folder::standard_compare(&negs_app::model::file_name(&a.path), &negs_app::model::file_name(&b.path)))
        });
        anyhow::Ok((candidates.roots, photos, skipped))
    });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        let _ = this.update(cx, |app, cx| {
            // A different source or subfolder setting supersedes this result.
            if id != app.library_view.scan_id {
                return;
            }
            let Some(card) = &mut app.library_view.card else { return };
            card.scanning = false;
            match result {
                Ok((roots, photos, skipped)) => {
                    card.roots = roots;
                    card.replace_photos(photos);
                    if skipped > 0 {
                        card.message = Some(format!("Skipped {skipped} inaccessible or unsupported entries."));
                    }
                }
                Err(error) => {
                    card.replace_photos(vec![]);
                    card.message = Some(format!("{error:#}"));
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn close(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.library_view.busy {
        if let Some(card) = &app.library_view.card {
            card.progress.cancel.store(true, Ordering::Relaxed);
        }
        return;
    }
    app.library_view.card = None;
    cx.notify();
}

fn confirm(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if !app.library_view.busy
        && let Some(card) = &app.library_view.card
        && !card.scanning
        && card.selected > 0
    {
        if !card.rename && card.options.copy && card.options.destination.is_none() {
            return;
        }
        let additions = card.additions();
        app.model.prefs.import_options = card.options.clone();
        if card.options.copy || card.rename {
            app.model.prefs.import_options.remember_template();
        }
        app.model.prefs.save();
        crate::library_view::load(app, Some(additions), BTreeSet::new(), cx);
        cx.notify();
    }
}

pub fn key(app: &mut NegsApp, event: &KeyDownEvent, window: &Window, cx: &mut Context<NegsApp>) -> bool {
    let Some(card) = &mut app.library_view.card else { return false };
    if (card.rename || card.options.copy) && card.fields.iter().any(|f| f.is_focused(window)) {
        return false;
    }
    let k = &event.keystroke;
    if app.library_view.busy && k.key != "escape" {
        return false;
    }
    if k.modifiers.alt || k.modifiers.platform || k.modifiers.control {
        return false;
    }
    let count = if card.show_all { card.photos.len() } else { card.new_count };
    let i = card.cursor;
    match k.key.as_str() {
        "escape" => close(app, cx),
        "enter" | "return" => confirm(app, cx),
        "space" if !card.scanning && i < count => {
            if !event.is_held {
                card.check(i, !card.photos[i].checked, k.modifiers.shift);
            }
        }
        "up" | "down" | "left" | "right" if !card.scanning && count > 0 => {
            let cols = card.columns.max(1);
            card.cursor = match k.key.as_str() {
                "up" => i.saturating_sub(cols),
                "down" => (i + cols).min(count - 1),
                "left" => i.saturating_sub(1),
                _ => (i + 1).min(count - 1),
            };
            card.scroll.scroll_to_item(card.cursor / cols, gpui::ScrollStrategy::Center);
        }
        _ => return false,
    }
    cx.notify();
    true
}

// Only the visible rows request previews. Bound both the number of decodes
// and the retained textures when scrolling a large card of RAW files.
fn request_preview(app: &mut NegsApp, i: usize, cx: &mut Context<NegsApp>) {
    let id = app.library_view.scan_id;
    let Some(card) = &mut app.library_view.card else { return };
    if card.pending >= 4 || card.previews.contains_key(&i) {
        return;
    }
    if card.previews.len() > 120 {
        card.previews.retain(|k, _| k.abs_diff(i) < 48);
    }
    let Some(photo) = card.photos.get(i) else { return };
    let path = photo.path.clone();
    let original = card.sequence.get(&path).map(|(_, p)| p).unwrap_or(&path).clone();
    card.pending += 1;
    card.previews.insert(i, None);
    let display = app.canvas.display_profile.transform.clone();
    let task = cx.background_executor().spawn(async move {
        #[cfg(windows)]
        {
            thread_local! { static COM: () = negs_app::thumbnail::com_thread(); }
            COM.with(|_| ());
        }
        // Importing one that's only in the cloud mustn't download it yet.
        if negs_app::platform::is_cloud_placeholder(&path) {
            return (None, None);
        }
        let date = transfer::taken(&original);
        let thumb = negs_app::thumbnail::read(&path, 320).and_then(|(bgra, w, h)| crate::thumbs::make_thumb(bgra, w, h, false, display.as_deref()));
        (thumb, date)
    });
    cx.spawn(async move |this, cx| {
        let (thumb, date) = task.await;
        let _ = this.update(cx, |app, cx| {
            if id == app.library_view.scan_id
                && let Some(card) = &mut app.library_view.card
            {
                card.pending -= 1;
                card.dates.insert(i, date);
                card.previews.insert(i, thumb);
                cx.notify();
            }
        });
    })
    .detach();
}

fn tile(app: &mut NegsApp, i: usize, cx: &mut Context<NegsApp>) -> gpui::Stateful<gpui::Div> {
    let card = app.library_view.card.as_ref().unwrap();
    let thumb = card.previews.get(&i).cloned().flatten();
    let t = &app.theme;
    let photo = &card.photos[i];
    let checked = photo.checked;
    let name = negs_app::model::file_name(&photo.path);
    let tip = photo.path.display().to_string();
    let picture = gpui::canvas(
        |_, _, _| {},
        move |b, _, window, _| {
            if let Some(thumb) = thumb {
                let s = (f32::from(b.size.width) / thumb.width as f32).min(f32::from(b.size.height) / thumb.height as f32);
                let size = gpui::size(px(thumb.width as f32 * s), px(thumb.height as f32 * s));
                let r = gpui::Bounds::centered_at(b.center(), size);
                let _ = window.paint_image(r, r, Default::default(), thumb.image().clone(), 0, false);
            }
        },
    )
    .size_full();
    div()
        .id(("import-photo", i))
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .flex_col()
        .p(px(TILE_PAD))
        .rounded(px(TILE_RADIUS))
        .tooltip(crate::tooltip::tip(tip, t))
        .border_1()
        .border_color(if i == card.cursor { t.label } else { gpui::transparent_black() })
        .when(checked, |d| d.bg(t.subtle_active))
        .when(photo.known, |d| d.opacity(0.48))
        .when(!photo.known, |d| {
            d.cursor_pointer().hover(|s| s.bg(t.subtle_hover)).on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, e: &gpui::MouseDownEvent, _, cx| {
                    if let Some(card) = &mut app.library_view.card {
                        // Each click toggles just this box, also with Command or Control.
                        card.check(i, !checked, e.modifiers.shift);
                        cx.notify();
                    }
                }),
            )
        })
        .child(div().flex_1().min_h_0().child(picture))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(LIST_PAD))
                .pt(px(TILE_PAD))
                .child(render_tick_box(format!("import-check-{i}").into(), checked, !photo.known, t, cx, move |app, on, _, cx| toggle(app, i, on, cx)))
                .child(div().flex_1().min_w_0().truncate().child(name)),
        )
}

fn toggle(app: &mut NegsApp, i: usize, on: bool, cx: &mut Context<NegsApp>) {
    if let Some(card) = &mut app.library_view.card
        && i < card.photos.len()
    {
        card.check(i, on, false);
        cx.notify();
    }
}

// Up to six columns and five rows, leaving the title bar and window edges clear.
const SOURCE_WIDTH: f32 = GUTTER * 9.5;
const TILE: f32 = ROW_HEIGHT * 5.;
const GAP: f32 = GUTTER / 4.;
const TILE_PAD: f32 = 6.;
const TILE_RADIUS: f32 = 3.;
const LIST_PAD: f32 = 7.;
const CARD_RADIUS: f32 = 10.;
const HEADER_HEIGHT: f32 = 52.;
const HEADER_PAD: f32 = 18.;
const FOOTER_PAD: f32 = 15.;
const FOOTER_GAP: f32 = 14.;
const CANCEL_WIDTH: f32 = 94.;
const CONFIRM_WIDTH: f32 = 140.;

pub fn render(app: &NegsApp, window: &Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    let card = app.library_view.card.as_ref()?;
    let t = &app.theme;
    let vp = window.viewport_size();
    let width = (f32::from(vp.width) - 2. * GUTTER).min(SOURCE_WIDTH + 6. * (TILE + GAP) + GUTTER);
    let height = (f32::from(vp.height) - crate::titlebar::TITLEBAR_HEIGHT - 2. * GUTTER).min(5. * TILE + 3. * ROW_HEIGHT);
    let columns = ((width - SOURCE_WIDTH - GUTTER) / (TILE + GAP)).floor().max(1.) as usize;
    let (title, size) = t.serif_spec(GUTTER, 600., false);
    let (italic, small) = t.serif_spec(scale::WORD_BUTTON, 400., true);
    let selected = card.selected;
    let count = if card.show_all { card.photos.len() } else { card.new_count };
    let go = !app.library_view.busy && !card.scanning && selected > 0 && (card.rename || !card.options.copy || card.options.destination.is_some());
    let left = options::panel(app, card, window, cx);
    let mut toolbar = div()
        .flex()
        .items_center()
        .h(px(ROW_HEIGHT + GUTTER * 0.6))
        .flex_shrink_0()
        .px(px(GUTTER * 0.6))
        .gap(px(GUTTER * 0.6))
        .border_b_1()
        .border_color(t.line);
    for (all, label) in [(false, "New"), (true, "All")].into_iter().filter(|_| !card.rename) {
        toolbar = toolbar.child(
            div()
                .id(label)
                .cursor_pointer()
                .child(crate::widgets::controls::render_row_value(
                    label,
                    t.serif_spec(scale::VALUE, 400., false),
                    if card.show_all == all { t.paper } else { t.dim },
                    card.show_all == all,
                    t,
                    window,
                ))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(card) = &mut app.library_view.card {
                        card.show_all = all;
                        if !all {
                            card.cursor = card.cursor.min(card.new_count.saturating_sub(1));
                            card.anchor = card.cursor;
                        }
                        cx.notify();
                    }
                })),
        );
    }
    toolbar = toolbar.child(div().flex_1());
    for (i, label) in ["Check All", "RAW Only", "Uncheck All"].into_iter().enumerate().filter(|&(i, _)| !card.rename || i != 1) {
        toolbar = toolbar.child(render_word_button(
            format!("import-batch-{i}"),
            label,
            scale::WORD_BUTTON,
            !card.scanning && card.new_count > 0,
            None,
            t,
            cx,
            move |app, _, cx| {
                if let Some(card) = &mut app.library_view.card {
                    for p in &mut card.photos {
                        p.checked = !p.known && (i == 0 || (i == 1 && negs_library::folder::is_raw(&p.path)));
                    }
                    card.selected = card.photos.iter().filter(|p| p.checked).count();
                    card.update_sequence();
                    cx.notify();
                }
            },
        ));
    }
    let body = if card.scanning || count == 0 {
        let message = if card.scanning {
            "Looking for photographs…"
        } else if card.sources.is_empty() {
            "Choose a folder or files to preview."
        } else if card.photos.is_empty() {
            "No photographs found."
        } else {
            "No new photographs."
        };
        div().flex_1().flex().items_center().justify_center().font(italic).text_size(px(small)).text_color(t.dim).child(message).into_any_element()
    } else {
        gpui::uniform_list(
            ("import-rows", app.library_view.scan_id as usize),
            count.div_ceil(columns),
            cx.processor(move |app, range: std::ops::Range<usize>, _, cx| {
                let visible = range.start * columns..(range.end * columns).min(count);
                let id = app.library_view.scan_id;
                let entity = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = entity.update(cx, |app, cx| {
                        if id != app.library_view.scan_id {
                            return;
                        }
                        let Some(card) = &mut app.library_view.card else { return };
                        card.columns = columns;
                        for i in visible {
                            request_preview(app, i, cx);
                        }
                    });
                });
                range
                    .map(|row| {
                        let mut line = div().w_full().h(px(TILE)).flex().gap(px(GAP)).px(px(LIST_PAD)).pt(px(TILE_PAD));
                        for i in row * columns..(row + 1) * columns {
                            if i < count {
                                line = line.child(tile(app, i, cx));
                            } else {
                                line = line.child(div().flex_1().p(px(TILE_PAD)));
                            }
                        }
                        line
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&card.scroll)
        .flex_1()
        .min_h_0()
        .w_full()
        .into_any_element()
    };
    let right = div().flex_1().min_w_0().flex().flex_col().bg(t.canvas).child(toolbar).child(body);
    let summary = if app.library_view.busy && card.options.copy && !card.rename {
        format!("Copied {} of {selected} files", card.progress.completed.load(Ordering::Relaxed))
    } else if card.rename {
        format!("{selected} files · Originals will be renamed on disk.")
    } else if card.scanning {
        "Scanning…".to_string()
    } else {
        format!("{selected} of {} new files selected", card.new_count)
    };
    let footer = div()
        .flex()
        .items_center()
        .gap(px(FOOTER_GAP))
        .p(px(FOOTER_PAD))
        .border_t_1()
        .border_color(t.line)
        .child(div().flex_1().min_w_0().child(card.message.clone().filter(|_| !app.library_view.busy).unwrap_or(summary)))
        .child(div().w(px(CANCEL_WIDTH)).child(render_outlined_button("import-cancel", "Cancel", true, None, t, cx, |app, _, cx| close(app, cx))))
        .child(
            div().w(px(CONFIRM_WIDTH)).child(
                primary_button("import-go", if card.rename { "Rename" } else { "Import" }, go, t, cx)
                    .when(go, |d| d.on_click(cx.listener(|app, _, _, cx| confirm(app, cx)))),
            ),
        );
    let panel = div()
        .id("import-panel")
        .w(px(width))
        .h(px(height))
        .rounded(px(CARD_RADIUS))
        .shadow_lg()
        .overflow_hidden()
        .border_1()
        .border_color(t.line)
        .bg(t.panel)
        .flex()
        .flex_col()
        .font(t.ui_font(FontWeight::NORMAL))
        .text_size(px(scale::ROW_LABEL))
        .text_color(t.label)
        .child(
            div()
                .flex()
                .items_center()
                .h(px(HEADER_HEIGHT))
                .px(px(HEADER_PAD))
                .border_b_1()
                .border_color(t.line)
                .font(title)
                .text_size(px(size))
                .text_color(t.paper)
                .child(if card.rename { "Rename Photographs" } else { "Import Photographs" })
                .child(div().flex_1())
                .when(!card.rename && !app.library_view.busy, |d| d.child(options::mode(card, app, window, cx))),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .flex()
                .child(left)
                .child(right)
                .when(app.library_view.busy, |d| d.child(div().absolute().inset_0().occlude().bg(t.panel.opacity(0.48)))),
        )
        .child(footer);
    let (color, alpha) = t.tokens.dimming();
    Some(
        div()
            .id("import-scrim")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(hex_alpha(color, alpha))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(panel)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescan_preserves_the_view_and_range_excludes_known_photos() {
        let mut card = ImportCard { show_all: true, ..Default::default() };
        card.replace_photos((0..4).map(|i| Candidate { path: format!("{i}.jpg").into(), known: i == 3, checked: false }).collect());
        card.check(1, true, false);
        card.check(3, true, true);
        assert_eq!(card.selected, 2);
        assert!(card.show_all);
        assert_eq!(card.additions().photos, [PathBuf::from("1.jpg"), PathBuf::from("2.jpg")].into());
        assert!(!card.photos[3].checked);
    }

    #[test]
    fn hidden_subfolders_keep_their_unchecked_photographs() {
        let mut card = ImportCard::default();
        let photo = || Candidate { path: "folder/day/a.jpg".into(), known: false, checked: true };
        card.replace_photos(vec![photo()]);
        assert_eq!(card.selected, 1);
        card.photos[0].checked = false;
        card.replace_photos(vec![]);
        card.replace_photos(vec![photo()]);
        assert_eq!(card.selected, 0);
        assert!(card.additions().photos.is_empty());
    }

    #[test]
    fn confirmation_only_adds_checked_new_paths_and_their_roots() {
        let mut card = ImportCard { roots: ["one", "two", "three"].map(PathBuf::from).into(), ..Default::default() };
        for (path, known, checked) in [("one/day/a.jpg", false, true), ("one/b.png", false, false), ("two/a.jpg", true, false), ("three/c.png", false, false)] {
            card.photos.push(Candidate { path: path.into(), known, checked });
        }
        let additions = card.additions();
        assert_eq!(additions.photos, [PathBuf::from("one/day/a.jpg")].into());
        assert_eq!(additions.roots, [PathBuf::from("one")].into());
    }
}
