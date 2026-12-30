//! Quiet darkroom title band (`L6`–`L11`): `38 px` tall in `bg`, showing the
//! inline menu bar off the Mac, the middle-truncated filename in Newsreader
//! 15 pt 600, bare italic Newsreader 17 pt `Library · Photo · Compare` view
//! switch with grease-pencil underline or Light Table highlighter, and custom
//! vector window caption buttons off the Mac.

use gpui::{
    AnyElement, Bounds, Context, Font, FontWeight, InteractiveElement, IntoElement, MouseButton,
    PathBuilder, Pixels, SharedString, Styled, TextRun, Window, WindowControlArea, canvas, div,
    fill, point, prelude::*, px, size,
};
use negs_app::theme::DISABLED_OPACITY;

use crate::NegsApp;
use crate::marks_gpui::{paint_highlighter, paint_pencil};
use crate::theme_gpui::{GpuiTheme, hex, scale};

/// Height of the title band (`L7`, matching SwiftUI `Theme.Size.titleBar` and
/// Win32 `titlebar::HEIGHT`).
pub const TITLEBAR_HEIGHT: f32 = 38.0;

/// Width of each Windows/Linux caption button (`46 × 38 DIP`, Win32 `titlebar.rs:43`).
pub const CAPTION_BUTTON_WIDTH: f32 = 46.0;

/// Left inset before the inline menu bar off the Mac (`Win32 titlebar.rs:45`).
const MENU_INSET: f32 = 6.0;

/// Gap between the menu bar (or macOS traffic lights) and the title (`14 pt`).
const NAME_GAP: f32 = 14.0;

/// The folders' icon left of the name, and the space before it.
const FOLDERS_WIDTH: f32 = 28.0;
const FOLDERS_GAP: f32 = 10.0;

/// Left inset on macOS in windowed mode (matches SwiftUI's `88 pt` = traffic
/// lights ending at `74 pt` + `14 pt` gap).
const MAC_TRAFFIC_LIGHT_CLEARANCE: f32 = 88.0;

/// Left inset on macOS in fullscreen mode (`Theme.Size.gutter`).
const MAC_FULLSCREEN_INSET: f32 = 22.0;

/// Resolves the window's title text (`L8`), matching SwiftUI
/// `EditorWindowController.swift:395-404` and Win32 `mod.rs:693-712`.
pub fn title_text(app: &NegsApp) -> String {
    if let Some(compare) = app.model.compare_title() {
        return compare;
    }
    if let Some(browsed) = app.model.browsed() {
        return negs_app::folder_tree::folder_name(&browsed.folder);
    }
    if app.model.shelf.in_grid {
        if let Some(item) = app.model.shelf.selection.current() {
            return app
                .model
                .shelf
                .library
                .as_ref()
                .map_or_else(|| item.file_name(), |lib| lib.name(item));
        }
    }
    if let Some(name) = app
        .model
        .source
        .as_deref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
    {
        return name;
    }
    "Negs".to_string()
}

/// Truncates `text` in the middle to keep `keep` characters split evenly
/// between head and tail, joined by `…`.
pub fn middle_cut(text: &str, keep: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if keep >= chars.len() {
        return text.to_string();
    }
    if keep == 0 {
        return String::new();
    }
    let head = keep.div_ceil(2);
    let tail = keep / 2;
    let mut out: String = chars[..head].iter().collect();
    out.push('…');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// Fits `title` into `room` DIPs using middle truncation, matching Win32
/// `titlebar::fitted` and macOS `byTruncatingMiddle` (`L8`).
fn fitted_middle(title: &str, font: &Font, font_size: f32, room: f32, window: &Window) -> String {
    if room <= 0.0 || title.is_empty() {
        return String::new();
    }
    let measure = |text: &str| -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let run = TextRun {
            len: text.len(),
            font: font.clone(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(text.to_string()),
            px(font_size),
            &[run],
            None,
        );
        f32::from(shaped.width)
    };
    if measure(title) <= room {
        return title.to_string();
    }
    let total = title.chars().count();
    let (mut low, mut high) = (0usize, total);
    while low < high {
        let mid = (low + high).div_ceil(2);
        if measure(&middle_cut(title, mid)) <= room {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    middle_cut(title, low)
}

/// Computes available horizontal DIP room for the title string.
pub fn title_room(
    viewport_w: f32,
    is_mac: bool,
    fullscreen: bool,
    has_photo: bool,
    menu_bar_width: f32,
    captions: usize,
) -> f32 {
    let left_used = if is_mac {
        if fullscreen {
            MAC_FULLSCREEN_INSET
        } else {
            MAC_TRAFFIC_LIGHT_CLEARANCE
        }
    } else {
        MENU_INSET + menu_bar_width + NAME_GAP
    };
    // With a photograph, the folders' icon stands before the name.
    let view_switch_w = if has_photo { 220.0 + 18.0 + FOLDERS_WIDTH + FOLDERS_GAP } else { 0.0 };
    let captions_w = captions as f32 * CAPTION_BUTTON_WIDTH;
    let right_gap = 16.0;
    (viewport_w - left_used - view_switch_w - captions_w - right_gap).max(0.0)
}

fn view_switch_word(
    id: &'static str,
    label: &'static str,
    selected: bool,
    disabled: bool,
    tooltip: String,
    theme: &GpuiTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let (vs_font, vs_size) = theme.serif_spec(scale::VIEW_SWITCH, 400.0, true);
    let plain = theme.tokens.plain;
    let highlighter = theme.tokens.highlighter;
    let accent = theme.accent;
    let highlighter_ink = theme.highlighter_ink;
    let label_color = theme.label;
    let text_color = if selected { theme.paper } else { theme.dim };

    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .h(px(28.0))
        .pb(px(5.0))
        .text_color(text_color)
        .when(disabled, |d| d.opacity(DISABLED_OPACITY))
        .when(!disabled && !selected, |d| {
            d.hover(move |s| s.text_color(label_color))
        })
        .when(!disabled, |d| d.active(|s| s.opacity(0.62)))
        .when(selected && highlighter, |d| {
            d.child(
                canvas(
                    move |_bounds, _window, _cx| {},
                    move |bounds: Bounds<Pixels>, (), window, _cx| {
                        let mark_rect = Bounds {
                            origin: point(bounds.origin.x, bounds.origin.y + bounds.size.height - px(6.0)),
                            size: size(bounds.size.width, px(6.0)),
                        };
                        paint_highlighter(window, mark_rect, plain, 5.0, highlighter_ink);
                    },
                )
                .absolute()
                .inset_0(),
            )
        })
        .child(
            div()
                .relative()
                .font(vs_font)
                .text_size(px(vs_size))
                .line_height(px(22.0))
                .child(label),
        )
        .when(selected && !highlighter, |d| {
            d.child(
                canvas(
                    move |_bounds, _window, _cx| {},
                    move |bounds: Bounds<Pixels>, (), window, _cx| {
                        paint_pencil(
                            window,
                            bounds,
                            plain,
                            negs_marks::PENCIL_WIDTH as f32,
                            accent,
                        );
                    },
                )
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(0.5))
                .h(px(5.0)),
            )
        })
        .when(!disabled, |d| d.cursor_pointer().on_click(on_click))
        .tooltip(crate::tooltip::tip(tooltip, theme))
        .into_any_element()
}

/// The sidebar icon: shows and hides the folders beside the grid, brighter
/// while they're open. Dimmed outside the grid, where there are none.
fn folders_button(app: &NegsApp, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = &app.theme;
    // The model's word, not the sheet's: the title bar draws before the
    // grid ends its flight.
    let in_grid = app.model.shelf.in_grid && app.model.comparison().is_none();
    let open = in_grid && crate::library_view::side(app) == Some(crate::library_view::Side::Folders);
    let (color, bright) = (if open { theme.paper } else { theme.dim }, theme.paper);
    let tip = match (in_grid, cfg!(target_os = "macos")) {
        (true, true) => "Folders (⇧F)",
        (true, false) => "Folders (Shift+F)",
        (false, _) => "Folders, in the grid (G)",
    };
    let icon = |color: gpui::Hsla| {
        canvas(
            |_, _, _| {},
            move |b: Bounds<Pixels>, (), window, _| {
                // 17 × 14: a window with its sidebar ruled off.
                let x = f32::from(b.origin.x) + (f32::from(b.size.width) - 17.0) / 2.0;
                let y = f32::from(b.origin.y) + (f32::from(b.size.height) - 14.0) / 2.0;
                let frame = Bounds { origin: point(px(x), px(y)), size: size(px(17.0), px(14.0)) };
                window.paint_quad(gpui::quad(frame, px(3.0), gpui::transparent_black(), px(1.3), color, Default::default()));
                for r in [(5.4, 1.0, 1.2, 12.0), (2.6, 3.6, 1.8, 1.2), (2.6, 6.2, 1.8, 1.2)] {
                    let line = Bounds { origin: point(px(x + r.0), px(y + r.1)), size: size(px(r.2), px(r.3)) };
                    window.paint_quad(fill(line, color));
                }
            },
        )
        .size_full()
    };
    let mut button = div()
        .id("tb-folders")
        .relative()
        .flex_none()
        .w(px(FOLDERS_WIDTH))
        .h(px(24.0))
        .group("tb-folders")
        .tooltip(crate::tooltip::tip(tip, theme));
    if in_grid {
        // Brighter under the pointer.
        button = button
            .child(icon(color))
            .child(div().absolute().inset_0().invisible().group_hover("tb-folders", |s| s.visible()).child(icon(bright)))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| crate::folders::toggle(this, window, cx)));
    } else {
        button = button.opacity(DISABLED_OPACITY).child(icon(color));
    }
    button.into_any_element()
}

pub fn render_titlebar(
    app: &NegsApp,
    window: &mut Window,
    cx: &mut Context<NegsApp>,
) -> impl IntoElement {
    let theme = &app.theme;
    let active = window.is_window_active();
    let is_mac = cfg!(target_os = "macos");
    let fullscreen = window.is_fullscreen();
    let has_photo = app.model.source.is_some() || app.grid.covers();

    let in_grid = app.model.shelf.in_grid;
    let can_grid = app.model.shelf.library.is_some() && has_photo && !app.model.cropping();
    let comparing = app.model.comparison().is_some() || app.library_view.loupe.comparing();
    let compare_word = (!comparing && has_photo).then(|| app.model.compare_word());
    let can_compare = comparing || (in_grid && crate::loupe::can_compare(app)) || compare_word.as_ref().is_some_and(|(can, _)| *can);
    let in_grid = in_grid && !comparing;

    let left_pad = if is_mac {
        if fullscreen {
            MAC_FULLSCREEN_INSET
        } else {
            MAC_TRAFFIC_LIGHT_CLEARANCE
        }
    } else {
        MENU_INSET
    };

    let (title_font, title_size) = theme.serif_spec(scale::TITLE_NAME, 600.0, false);
    let raw_title = title_text(app);
    // Approximate menu bar width off-Mac: 5 words (`File Edit Photo View Help`).
    let menu_bar_approx = if is_mac { 0.0 } else { 232.0 };
    let captions = shown_captions(window);
    let room = title_room(
        f32::from(window.viewport_size().width),
        is_mac,
        fullscreen,
        has_photo,
        menu_bar_approx,
        captions.count(),
    );
    let shown_title = fitted_middle(&raw_title, &title_font, title_size, room, window);
    let title_color = if active { theme.paper } else { theme.dim };

    div()
        .id("titlebar")
        .relative()
        .flex()
        .items_center()
        .w_full()
        .h(px(TITLEBAR_HEIGHT))
        .pl(px(if captions.left.is_empty() { left_pad } else { 0.0 }))
        .bg(theme.canvas)
        .font(theme.ui_font(FontWeight::NORMAL))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, _w, cx| {
                if this.menu_bar.is_some() {
                    crate::menu_bar::close(this);
                    cx.notify();
                }
            }),
        )
        // Left: buttons the desktop puts there (GNOME), the off-Mac inline
        // menu bar (6 in from them or the edge), the filename.
        .when(!captions.left.is_empty(), |d| {
            d.children(caption_buttons(theme, window, Side::Left, false)).child(div().flex_none().w(px(MENU_INSET)))
        })
        .children(crate::menu_bar::render_words(app, window, cx))
        .when(has_photo, |d| d.when(!is_mac, |d| d.child(div().flex_none().w(px(FOLDERS_GAP)))).child(folders_button(app, cx)))
        .child(
            div()
                .flex()
                .items_center()
                .h_full()
                .when(has_photo, |d| d.pl(px(FOLDERS_GAP)))
                .when(!is_mac && !has_photo, |d| d.pl(px(NAME_GAP)))
                .id("titlebar-name")
                .map(drag_area)
                .child(
                    div()
                        .font(title_font)
                        .text_size(px(title_size))
                        .text_color(title_color)
                        .whitespace_nowrap()
                        .child(shown_title),
                ),
        )
        // Flexible drag region between title and ViewSwitch.
        .child(
            div()
                .id("titlebar-drag")
                .flex_1()
                .min_w(px(16.0))
                .h_full()
                .map(drag_area),
        )
        // Right: bare italic Newsreader `Library · Photo · Compare` (only when a photo is open, `L10`).
        .when(has_photo, |d| {
            let library = app.model.prefs.use_library;
            let grid_tip = match (comparing, library) {
                (true, true) => "Stop comparing and return to Library (G)".to_string(),
                (true, false) => "Stop comparing and show all photographs (G)".to_string(),
                (false, true) => "Library (G)".to_string(),
                (false, false) => "All Photographs (G)".to_string(),
            };
            let photo_tip = if comparing {
                "Stop comparing and edit the photograph".to_string()
            } else {
                "Edit Photograph (Enter)".to_string()
            };
            let compare_tip = if comparing {
                if app.library_view.loupe.comparing_versions() { "Comparing the RAW and its JPEG (C to leave)" } else { "Comparing two photographs (C to leave)" }.to_string()
            } else {
                compare_word.map_or_else(String::new, |(_, tip)| tip)
            };
            d.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(16.0))
                    .pr(px(if is_mac { 22.0 } else { 18.0 }))
                    .h_full()
                    .child(view_switch_word(
                        "tb-grid",
                        if library { "Library" } else { "Grid" },
                        in_grid,
                        !can_grid,
                        grid_tip,
                        theme,
                        cx.listener(|this, _, window, cx| {
                            if this.model.comparison().is_some() {
                                this.model.leave_compare();
                                crate::grid::open(this);
                                this.after_model_update(cx);
                                cx.notify();
                            } else if this.library_view.loupe.shown {
                                crate::loupe::hide(this);
                                cx.notify();
                            } else if !this.model.shelf.in_grid {
                                this.toggle_grid(window, cx);
                            }
                        }),
                    ))
                    .child(view_switch_word(
                        "tb-photo",
                        "Photo",
                        !in_grid && !comparing,
                        in_grid && app.model.shelf.selection.current().is_none(),
                        photo_tip,
                        theme,
                        cx.listener(|this, _, window, cx| {
                            if this.model.comparison().is_some() {
                                this.model.leave_compare();
                                this.after_model_update(cx);
                                cx.notify();
                            } else if this.grid.shown && this.model.shelf.in_grid {
                                this.toggle_grid(window, cx);
                            }
                        }),
                    ))
                    .child(view_switch_word(
                        "tb-compare",
                        "Compare",
                        comparing,
                        !can_compare,
                        compare_tip,
                        theme,
                        cx.listener(|this, _, _window, cx| {
                            if this.model.comparison().is_none() {
                                if !crate::loupe::compare(this) { crate::compare_view::toggle(this); }
                                this.after_model_update(cx);
                                cx.notify();
                            }
                        }),
                    )),
            )
        })
        .children(caption_buttons(theme, window, Side::Right, false))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptionKind {
    Min,
    Max,
    Close,
}

/// Which side of a title bar a group of caption buttons sits on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    Left,
    Right,
}

/// The caption buttons on each side, in order. Off GNOME (and on Windows)
/// Minimise, Maximise and Close on the right; on GNOME what its
/// `button-layout` setting says, as GTK windows follow it: Fedora's
/// default is Close alone, Ubuntu's all three, and some put them on the
/// left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ButtonLayout {
    pub left: Vec<CaptionKind>,
    pub right: Vec<CaptionKind>,
}

impl ButtonLayout {
    pub fn standard() -> Self {
        Self { left: Vec::new(), right: vec![CaptionKind::Min, CaptionKind::Max, CaptionKind::Close] }
    }

    /// GTK's `decoration-layout` form, which GNOME's `button-layout` uses:
    /// `left:right`, each a comma-separated list (`appmenu:minimize,close`).
    /// Without a colon all of it is the left side, as in GTK. Names Negs
    /// has no button for (`appmenu`, `icon`, `menu`, `spacer`) are skipped,
    /// and each button appears once.
    pub fn parse(value: &str) -> Self {
        let mut seen = Vec::new();
        let mut side = |part: Option<&str>| -> Vec<CaptionKind> {
            part.unwrap_or("")
                .split(',')
                .filter_map(|name| match name.trim() {
                    "minimize" => Some(CaptionKind::Min),
                    "maximize" => Some(CaptionKind::Max),
                    "close" => Some(CaptionKind::Close),
                    _ => None,
                })
                .filter(|kind| {
                    let new = !seen.contains(kind);
                    seen.push(*kind);
                    new
                })
                .collect()
        };
        let mut parts = value.trim().splitn(2, ':');
        let left = side(parts.next());
        let right = side(parts.next());
        Self { left, right }
    }

    pub fn side(&self, side: Side) -> &[CaptionKind] {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn count(&self) -> usize {
        self.left.len() + self.right.len()
    }
}

/// GNOME's `button-layout`, read at launch by `linux_ui_font::probe`.
static DESKTOP_BUTTON_LAYOUT: std::sync::OnceLock<ButtonLayout> = std::sync::OnceLock::new();

/// Records the desktop's `button-layout` value (GTK's form).
#[cfg_attr(any(target_os = "macos", windows), allow(dead_code))]
pub fn set_desktop_button_layout(value: &str) {
    let _ = DESKTOP_BUTTON_LAYOUT.set(ButtonLayout::parse(value));
}

/// The caption buttons this platform shows (see `ButtonLayout`).
pub fn button_layout() -> ButtonLayout {
    if cfg!(windows) {
        return ButtonLayout::standard();
    }
    DESKTOP_BUTTON_LAYOUT.get().cloned().unwrap_or_else(ButtonLayout::standard)
}

fn paint_caption_glyph(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    kind: CaptionKind,
    maximized: bool,
    color: gpui::Hsla,
) {
    let s = window.scale_factor();
    let snap = |v: f32| ((v * s).round() + 0.5) / s;
    let cx = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
    let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
    let stroke = (s.round().max(1.0)) / s;

    let stroke_line = |window: &mut Window, x0: f32, y0: f32, x1: f32, y1: f32| {
        let mut b = PathBuilder::stroke(px(stroke));
        b.move_to(point(px(x0), px(y0)));
        b.line_to(point(px(x1), px(y1)));
        if let Ok(path) = b.build() {
            window.paint_path(path, color);
        }
    };

    let stroke_rect = |window: &mut Window, x: f32, y: f32, w: f32, h: f32| {
        let mut b = PathBuilder::stroke(px(stroke));
        b.move_to(point(px(x), px(y)));
        b.line_to(point(px(x + w), px(y)));
        b.line_to(point(px(x + w), px(y + h)));
        b.line_to(point(px(x), px(y + h)));
        b.close();
        if let Ok(path) = b.build() {
            window.paint_path(path, color);
        }
    };

    match kind {
        CaptionKind::Min => {
            let y = snap(cy) - stroke * 0.5;
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(cx - 5.0), px(y)),
                    size: size(px(10.0), px(stroke)),
                },
                color,
            ));
        }
        CaptionKind::Max if maximized => {
            let (x, y) = (snap(cx - 5.0), snap(cy - 3.0));
            stroke_rect(window, x, y, 8.0, 8.0);
            stroke_line(window, x + 2.0, y - 2.0, x + 10.0, y - 2.0);
            stroke_line(window, x + 10.0, y - 2.0, x + 10.0, y + 6.0);
        }
        CaptionKind::Max => {
            stroke_rect(window, snap(cx - 5.0), snap(cy - 5.0), 10.0, 10.0);
        }
        CaptionKind::Close => {
            stroke_line(window, cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0);
            stroke_line(window, cx + 5.0, cy - 5.0, cx - 5.0, cy + 5.0);
        }
    }
}

/// A titlebar area that moves the window. Windows and the Mac hit-test
/// `WindowControlArea::Drag`; GPUI on Linux doesn't, so there a press
/// moves the window, a double click maximises it and a right click shows
/// the compositor's window menu, as GTK's header bars do.
pub fn drag_area(d: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    let d = d.window_control_area(WindowControlArea::Drag);
    if cfg!(any(target_os = "macos", windows)) {
        return d;
    }
    d.on_mouse_down(MouseButton::Left, |event, window, _cx| {
        if event.click_count == 2 {
            window.zoom_window();
        } else {
            window.start_window_move();
        }
    })
    .on_mouse_down(MouseButton::Right, |event, window, _cx| window.show_window_menu(event.position))
}

/// Whether Negs draws the window's buttons: always on Windows; on Linux
/// only when the compositor leaves the decorations to the app (GNOME).
/// Hyprland, Sway and KDE decorate the window themselves.
pub fn draws_own_controls(window: &Window) -> bool {
    cfg!(windows) || matches!(window.window_decorations(), gpui::Decorations::Client { .. })
}

/// The decorations a Linux window asks for. GPUI asks the compositor to
/// decorate (`xdg-decoration`), and without that protocol (GNOME's Mutter)
/// still reports server decorations, leaving the window with none: there
/// Negs asks for client decorations and draws its own buttons.
pub fn window_decorations() -> Option<gpui::WindowDecorations> {
    if cfg!(any(target_os = "macos", windows)) {
        return None;
    }
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let gnome = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|d| d.eq_ignore_ascii_case("GNOME")));
    Some(if wayland && gnome { gpui::WindowDecorations::Client } else { gpui::WindowDecorations::Server })
}

/// How far inside a client-decorated window's edge a press resizes it.
const RESIZE_BAND: f32 = 5.0;
/// The corners' square: wider, so a diagonal is easy to catch.
const RESIZE_CORNER: f32 = 10.0;

/// Edges that resize a client-decorated Linux window (GNOME). Mutter gives
/// such a window no frame, so without these it can't be resized with the
/// mouse at all. GTK puts its handles in a shadow outside the window
/// (`set_client_inset`), which would move the whole app off the window's
/// origin; Negs keeps them just inside the edge, as Windows' frame does.
/// None on tiled or maximised sides and in fullscreen.
pub fn resize_edges(window: &Window) -> Option<AnyElement> {
    use gpui::{CursorStyle, ResizeEdge};
    if cfg!(any(target_os = "macos", windows)) || window.is_fullscreen() {
        return None;
    }
    let gpui::Decorations::Client { tiling } = window.window_decorations() else {
        return None;
    };
    let (band, corner) = (px(RESIZE_BAND), px(RESIZE_CORNER));
    let handle = |id: &'static str, edge: ResizeEdge, cursor: CursorStyle| {
        div()
            .id(id)
            .absolute()
            .occlude()
            .cursor(cursor)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                window.start_window_resize(edge);
            })
    };
    let (top, bottom, left, right) = (!tiling.top, !tiling.bottom, !tiling.left, !tiling.right);
    let mut layer = div().absolute().top_0().left_0().size_full();
    if top {
        layer = layer.child(handle("resize-top", ResizeEdge::Top, CursorStyle::ResizeUpDown).top_0().left_0().right_0().h(band));
    }
    if bottom {
        layer = layer.child(handle("resize-bottom", ResizeEdge::Bottom, CursorStyle::ResizeUpDown).bottom_0().left_0().right_0().h(band));
    }
    if left {
        layer = layer.child(handle("resize-left", ResizeEdge::Left, CursorStyle::ResizeLeftRight).top_0().bottom_0().left_0().w(band));
    }
    if right {
        layer = layer.child(handle("resize-right", ResizeEdge::Right, CursorStyle::ResizeLeftRight).top_0().bottom_0().right_0().w(band));
    }
    let diagonal = |a: ResizeEdge| match a {
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        _ => CursorStyle::ResizeUpRightDownLeft,
    };
    for (id, edge, on, v_top, h_left) in [
        ("resize-top-left", ResizeEdge::TopLeft, top && left, true, true),
        ("resize-top-right", ResizeEdge::TopRight, top && right, true, false),
        ("resize-bottom-left", ResizeEdge::BottomLeft, bottom && left, false, true),
        ("resize-bottom-right", ResizeEdge::BottomRight, bottom && right, false, false),
    ] {
        if on {
            let h = handle(id, edge, diagonal(edge)).size(corner);
            let h = if v_top { h.top_0() } else { h.bottom_0() };
            layer = layer.child(if h_left { h.left_0() } else { h.right_0() });
        }
    }
    Some(layer.into_any_element())
}

/// Linux's Close: the main window asks to quit as the menu's Exit does,
/// Settings just closes.
fn close_window(close_only: bool, window: &mut Window, cx: &mut gpui::App) {
    if close_only {
        window.remove_window();
    } else {
        window.dispatch_action(Box::new(crate::QuitApp), cx);
    }
}

/// Custom-drawn vector Minimise, Maximise, and Close caption buttons off the
/// Mac (`46 × 38 DIP`, `L11`, matching Win32 `windows/src/ui/titlebar.rs:440-479`)
/// for one `side` of the title bar, as `button_layout` places them. Hidden
/// in fullscreen. Settings passes `close_only: true`: Close alone, where the
/// layout puts it.
pub fn caption_buttons(
    theme: &GpuiTheme,
    window: &Window,
    side: Side,
    close_only: bool,
) -> Option<AnyElement> {
    let kinds: Vec<CaptionKind> = shown_captions(window).side(side).iter().copied().filter(|k| !close_only || *k == CaptionKind::Close).collect();
    if kinds.is_empty() {
        return None;
    }
    let active = window.is_window_active();
    let maximised = window.is_maximized();
    let idle_ink = if active { theme.label } else { theme.dim };
    let paper = theme.paper;
    let hover_bg = paper.opacity(0.08);
    let press_bg = paper.opacity(0.14);

    let button = |id: &'static str, area: WindowControlArea, kind: CaptionKind| {
        let close = kind == CaptionKind::Close;
        div()
            .id(id)
            .w(px(CAPTION_BUTTON_WIDTH))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .window_control_area(area)
            // Windows hit-tests the areas; Linux needs the clicks.
            .when(cfg!(not(any(target_os = "macos", windows))), |d| {
                d.on_click(move |_, window, cx| match kind {
                    CaptionKind::Min => window.minimize_window(),
                    CaptionKind::Max => window.zoom_window(),
                    CaptionKind::Close => close_window(close_only, window, cx),
                })
            })
            .when(close, |d| {
                d.hover(|s| s.bg(hex(0xc42b1c)))
                    .active(|s| s.bg(hex(0xc83c30)))
            })
            .when(!close, |d| {
                d.hover(move |s| s.bg(hover_bg))
                    .active(move |s| s.bg(press_bg))
            })
            .child(
                canvas(
                    move |_bounds, _window, _cx| {},
                    move |bounds: Bounds<Pixels>, (), window, _cx| {
                        let hot = bounds.contains(&window.mouse_position());
                        let glyph = if hot {
                            if close { gpui::white() } else { paper }
                        } else {
                            idle_ink
                        };
                        paint_caption_glyph(window, bounds, kind, maximised, glyph);
                    },
                )
                .size_full(),
            )
    };

    let mut row = div().flex().flex_none().h_full();
    for kind in kinds {
        row = row.child(match kind {
            CaptionKind::Min => button("caption-min", WindowControlArea::Min, kind),
            CaptionKind::Max => button("caption-max", WindowControlArea::Max, kind),
            CaptionKind::Close => button("caption-close", WindowControlArea::Close, kind),
        });
    }
    Some(row.into_any_element())
}

/// The caption buttons the window draws: none on the Mac, in fullscreen or
/// where the system decorates it, else `button_layout`.
pub fn shown_captions(window: &Window) -> ButtonLayout {
    if cfg!(target_os = "macos") || window.is_fullscreen() || !draws_own_controls(window) {
        return ButtonLayout { left: Vec::new(), right: Vec::new() };
    }
    button_layout()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn middle_cut_keeps_head_and_tail_around_ellipsis() {
        assert_eq!(middle_cut("DSC_0262.NEF", 12), "DSC_0262.NEF");
        assert_eq!(middle_cut("DSC_0262.NEF", 8), "DSC_….NEF");
        assert_eq!(middle_cut("DSC_0262.NEF", 7), "DSC_…NEF");
        assert_eq!(middle_cut("DSC_0262.NEF", 1), "D…");
        assert_eq!(middle_cut("DSC_0262.NEF", 0), "");
        // UTF-8 safety
        assert_eq!(middle_cut("Ångström_2026.NEF", 6), "Ång…NEF");
    }

    #[test]
    fn title_room_accounts_for_platform_chrome_and_view_switch() {
        let mac_room = title_room(1280.0, true, false, true, 0.0, 0);
        let mac_empty = title_room(1280.0, true, false, false, 0.0, 0);
        assert!(mac_empty > mac_room + 180.0);

        let win_room = title_room(1280.0, false, false, true, 232.0, 3);
        let win_full = title_room(1280.0, false, true, true, 232.0, 0);
        assert!((win_full - win_room - 3.0 * CAPTION_BUTTON_WIDTH).abs() < 1e-3);
        let close_only = title_room(1280.0, false, false, true, 232.0, 1);
        assert!((close_only - win_room - 2.0 * CAPTION_BUTTON_WIDTH).abs() < 1e-3);
    }

    #[test]
    fn button_layout_follows_gnome_setting() {
        use CaptionKind::{Close, Max, Min};
        let layout = |l: Vec<CaptionKind>, r: Vec<CaptionKind>| ButtonLayout { left: l, right: r };
        // Fedora's (GNOME's) default, Ubuntu's, and buttons on the left.
        assert_eq!(ButtonLayout::parse("appmenu:close"), layout(vec![], vec![Close]));
        assert_eq!(ButtonLayout::parse("appmenu:minimize,maximize,close"), layout(vec![], vec![Min, Max, Close]));
        assert_eq!(ButtonLayout::parse("close,minimize,maximize:appmenu"), layout(vec![Close, Min, Max], vec![]));
        assert_eq!(ButtonLayout::parse("close:maximize"), layout(vec![Close], vec![Max]));
        // Spacers and unknown names are skipped, repeats kept once, spaces trimmed.
        assert_eq!(ButtonLayout::parse(" icon,spacer : minimize, close,close "), layout(vec![], vec![Min, Close]));
        // GTK reads a value without a colon as the left side.
        assert_eq!(ButtonLayout::parse("close"), layout(vec![Close], vec![]));
        // An empty setting shows no buttons, as in GTK.
        assert_eq!(ButtonLayout::parse(":").count(), 0);
        assert_eq!(ButtonLayout::standard(), layout(vec![], vec![Min, Max, Close]));
    }
}
