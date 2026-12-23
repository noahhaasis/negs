//! The photographs either side of the one in Loupe, in the grid's order. It
//! paints its frames as the editor's strip does, lower, and follows the
//! current photograph rather than the open one. F6 shows and hides both.
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    AnyElement, Bounds, ContentMask, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Pixels, Point,
    ScrollDelta, ScrollWheelEvent, StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, px, size,
};
use negs_app::sheet_rules::{self as rules, StripLayout, ThumbSize};
use negs_library::{Flag, Item};

use crate::{
    NegsApp, library_view,
    marks_gpui::BoxInk,
    strip::{self, FramePaint, Inks},
};

const PICTURE: f32 = 88.;
pub const HEIGHT: f32 = PICTURE + (rules::STRIP_TOP + rules::STRIP_REBATE) as f32;

#[derive(Default)]
pub struct Filmstrip {
    layout: StripLayout,
    /// The grid's list and the shapes known when `layout` was built.
    built: Option<(u64, u64)>,
    current: Option<Item>,
    index: usize,
    visible: f64,
    scroll: f64,
    /// Where it's gliding to, and when it last moved.
    glide: Option<(f64, Instant)>,
    hover: Option<usize>,
    /// The frames in view and `Thumbs::request_revision` last asked for.
    asked: Option<(Range<usize>, u64)>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

impl Filmstrip {
    fn end(&self) -> f64 {
        (self.layout.width - self.visible).max(0.)
    }

    /// Keeps the current photograph in the middle: it glides there when it's
    /// near, and is there at once when it's far or the strip has just opened.
    fn follow(&mut self, index: usize, item: &Item, relaid: bool, visible: f64, still: bool) {
        let first = self.current.is_none();
        let changed = self.current.as_ref() != Some(item);
        let resized = (visible - self.visible).abs() > 0.5;
        self.visible = visible;
        self.index = index;
        if changed || relaid || resized {
            let to = rules::centred(self.layout.middle(index), visible, self.layout.width);
            let near = (to - self.scroll).abs() < visible * 1.5;
            if changed && !first && near && !still {
                self.glide = Some((to, self.glide.map_or_else(Instant::now, |g| g.1)));
            } else if changed || resized || self.glide.is_some() {
                (self.scroll, self.glide) = (to, None);
            }
            self.current = Some(item.clone());
        }
        self.scroll = self.scroll.clamp(0., self.end());
    }

    /// True while there's further to go.
    fn step(&mut self, now: Instant) -> bool {
        let Some((to, ticked)) = self.glide else { return false };
        self.scroll = rules::wheel_glide(self.scroll, to, now.saturating_duration_since(ticked).as_secs_f64() * 1000.);
        self.glide = (self.scroll != to).then_some((to, now));
        self.glide.is_some()
    }

    fn scroll_by(&mut self, step: f64, glide: bool) {
        let (base, ticked) = self.glide.unwrap_or_else(|| (self.scroll, Instant::now()));
        let to = (if glide { base } else { self.scroll } + step).clamp(0., self.end());
        if glide {
            self.glide = Some((to, ticked));
        } else {
            (self.scroll, self.glide) = (to, None);
        }
    }

    fn index_at(&self, at: Point<Pixels>) -> Option<usize> {
        let b = self.bounds.get();
        let y = f32::from(at.y - b.origin.y) - rules::STRIP_TOP as f32;
        if !b.contains(&at) || !(0. ..PICTURE).contains(&y) {
            return None;
        }
        self.layout.hit(f32::from(at.x - b.origin.x) as f64 + self.scroll)
    }
}

pub fn shown(app: &NegsApp) -> bool {
    app.model.prefs.filmstrip_visible && app.library_view.loupe.shown && app.grid.shown
}

pub fn render(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !shown(app) {
        return None;
    }
    let current = app.model.shelf.selection.current()?.clone();
    let NegsApp { grid, thumbs, sprites, model, library_view: view, theme, .. } = app;
    let film = &mut view.loupe.film;
    let index = Some(film.index).filter(|&i| grid.cells.get(i).is_some_and(|c| c.want.item == current)).or_else(|| grid.cells.iter().position(|c| c.want.item == current))?;
    let built = (grid.list_revision, thumbs.ratio_revision);
    let relaid = film.built != Some(built);
    if relaid {
        // Shapes arrive while it's scrolled elsewhere: what's in the middle stays.
        let middle = film.layout.index_at(film.scroll + film.visible / 2.);
        let widths = grid.cells.iter().map(|c| (rules::frame_width(thumbs.ratio(&c.want)) * PICTURE as f64 / rules::PICTURE).round()).collect();
        let layout = StripLayout::new(widths);
        if let Some(middle) = middle.filter(|_| film.layout.count() == layout.count()) {
            film.scroll = rules::hold(&film.layout, &layout, middle, film.scroll, film.visible);
        }
        film.layout = layout;
        film.built = Some(built);
        film.hover = None;
    }
    let width = f32::from(window.viewport_size().width) as f64;
    film.follow(index, &current, relaid, width - library_view::width(width), crate::motion::reduced());
    if film.step(Instant::now()) {
        window.request_animation_frame();
    }

    let in_view = film.layout.indices(film.scroll, film.scroll + film.visible);
    let asked = (in_view.clone(), thumbs.request_revision);
    if relaid || film.asked.as_ref() != Some(&asked) {
        let on_screen: Vec<usize> = in_view.collect();
        let ahead = rules::prefetch_order(grid.cells.len(), &on_screen, Some(index));
        let wants: Vec<_> = on_screen.iter().chain(&ahead).map(|&i| &grid.cells[i].want).collect();
        thumbs.read(&wants, ThumbSize::Strip);
        film.asked = Some(asked);
    }

    let inks = Inks::of(theme);
    let scale = window.scale_factor();
    let pinned = view.loupe.pinned.as_ref();
    let film = &view.loupe.film;
    let range = film.layout.indices(film.scroll - rules::STRIP_MARGIN, film.scroll + film.visible + rules::STRIP_MARGIN);
    let frames: Vec<(f32, f32, FramePaint, f32)> = range
        .map(|i| {
            let cell = &grid.cells[i];
            let w = film.layout.widths[i] as f32;
            let selected = model.shelf.selection.contains(&cell.want.item) || pinned == Some(&cell.want.item);
            let mut f = FramePaint::of(cell, thumbs, ThumbSize::Strip, selected).with_sprites(sprites, w, PICTURE, scale, &inks, false);
            f.open = i == index;
            let opacity = strip::strip_opacity(&f, film.hover == Some(i), false, inks.plain);
            ((film.layout.xs[i] - film.scroll) as f32, w, f, opacity)
        })
        .collect();
    let ui = theme.ui_family.clone();
    let bounds_cell = film.bounds.clone();
    let picture = canvas(
        move |bounds, _, _| bounds_cell.set(bounds),
        move |bounds, (), window, cx| {
            window.paint_quad(fill(bounds, inks.film));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let rect = |x: f32, w: f32| Bounds {
                    origin: bounds.origin + point(px(x), px(rules::STRIP_TOP as f32)),
                    size: size(px(w), px(PICTURE)),
                };
                for (x, w, f, opacity) in &frames {
                    strip::paint_strip_frame(window, cx, f, rect(*x, *w), *opacity, &inks, &ui);
                }
                // A pick's box reaches over the frames beside it.
                for (x, w, f, _) in frames.iter().filter(|f| f.2.flag == Some(Flag::Pick)) {
                    strip::paint_frame_box(window, f, rect(*x, *w), BoxInk::Strip, inks.paper, 1., inks.plain);
                }
            });
        },
    )
    .size_full();
    Some(
        div()
            .id("loupe-filmstrip")
            .w_full()
            .h(px(HEIGHT))
            .flex_shrink_0()
            .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, cx| {
                let film = &mut app.library_view.loupe.film;
                let hover = film.index_at(e.position);
                if std::mem::replace(&mut film.hover, hover) != hover {
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|app, inside: &bool, _, cx| {
                if !*inside && app.library_view.loupe.film.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|app, e: &MouseDownEvent, _, cx| {
                    app.close_menu();
                    if let Some(i) = app.library_view.loupe.film.index_at(e.position) {
                        let item = app.grid.cells[i].want.item.clone();
                        strip::click(&mut app.model, &item, &e.modifiers, false);
                        app.after_model_update(cx);
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|app, e: &MouseDownEvent, _, cx| {
                    if let Some(i) = app.library_view.loupe.film.index_at(e.position) {
                        let item = app.grid.cells[i].want.item.clone();
                        app.open_library_menu(item, e.position, cx);
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(|app, e: &ScrollWheelEvent, _, cx| {
                let (dx, dy, notch) = match e.delta {
                    ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y), false),
                    ScrollDelta::Lines(l) => (l.x, l.y, true),
                };
                let step = -(if dx.abs() > dy.abs() { dx } else { dy }) as f64;
                let step = if notch { step * rules::WHEEL_STEP } else { step };
                app.library_view.loupe.film.scroll_by(step, notch && !crate::motion::reduced());
                cx.notify();
            }))
            .child(picture)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(frames: usize) -> (Filmstrip, Vec<Item>) {
        let film = Filmstrip { layout: StripLayout::new(vec![100.; frames]), ..Default::default() };
        (film, (0..frames).map(|i| Item::photo(format!("/roll/{i}.jpg"))).collect())
    }

    #[test]
    fn it_opens_on_the_current_photograph_and_glides_to_the_next() {
        let (mut film, items) = film(100);
        film.follow(50, &items[50], true, 600., false);
        let middle = |film: &Filmstrip, i| film.layout.middle(i) - film.scroll;
        assert_eq!(middle(&film, 50), 300.);
        assert!(film.glide.is_none());

        film.follow(51, &items[51], false, 600., false);
        assert_eq!(middle(&film, 50), 300., "not moved yet");
        let start = Instant::now();
        assert!(film.step(start + std::time::Duration::from_millis(16)));
        assert!(!film.step(start + std::time::Duration::from_secs(2)));
        assert_eq!(middle(&film, 51), 300.);

        // Far away, resized, or with motion reduced: at once.
        film.follow(2, &items[2], false, 600., false);
        assert_eq!((film.scroll, film.glide.is_some()), (0., false), "the first ones can't be in the middle");
        film.follow(50, &items[50], false, 600., true);
        film.follow(50, &items[50], false, 800., false);
        assert_eq!(middle(&film, 50), 400.);
        film.follow(99, &items[99], false, 800., true);
        assert_eq!(film.scroll, film.end());
    }

    #[test]
    fn scrolling_by_hand_lasts_until_another_photograph() {
        let (mut film, items) = film(100);
        film.follow(50, &items[50], true, 600., false);
        film.scroll_by(-700., false);
        let looked_at = film.scroll;
        film.follow(50, &items[50], false, 600., false);
        film.follow(50, &items[50], true, 600., false);
        assert_eq!(film.scroll, looked_at);
        film.scroll_by(-1e9, false);
        assert_eq!(film.scroll, 0.);
    }
}
