//! Vector rendering of `negs-marks` hand-drawn grease-pencil marks (rings,
//! strokes, boxes) using GPUI `PathBuilder` + `window.paint_path`.

use gpui::{BorderStyle, Bounds, Hsla, PathBuilder, Pixels, Point, Window, point, px, size, transparent_black};


/// Paints a filled `negs_marks` polygon outline translated by `origin` and scaled by `scale`.
fn paint_outline(
    window: &mut Window,
    outline: &[negs_marks::Pt],
    origin: Point<Pixels>,
    scale: f32,
    color: Hsla,
) {
    if outline.len() < 3 {
        return;
    }
    let mut builder = PathBuilder::fill();
    for (i, pt) in outline.iter().enumerate() {
        let p = point(
            origin.x + px(pt.x as f32 * scale),
            origin.y + px(pt.y as f32 * scale),
        );
        if i == 0 {
            builder.move_to(p);
        } else {
            builder.line_to(p);
        }
    }
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}


// MARK: Strip and grid marks (Phase 4)

/// Which of `negs_marks`' boxes: a pick in the strip (2 pt out, tight), a
/// pick in the grid (3 pt out), or the grid's selection (8 pt out, 4 pt).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxInk {
    Strip,
    Grid,
    Selection,
}

fn polygon(points: &[negs_marks::Pt], at: impl Fn(negs_marks::Pt) -> Point<Pixels>, builder: &mut PathBuilder) {
    for (i, p) in points.iter().enumerate() {
        if i == 0 {
            builder.move_to(at(*p));
        } else {
            builder.line_to(at(*p));
        }
    }
    builder.close();
}

/// A `negs_marks::Path` from `origin`: filled, or stroked `stroke` wide.
pub fn paint_marks_path(window: &mut Window, path: &negs_marks::Path, origin: Point<Pixels>, stroke: Option<f32>, color: Hsla) {
    let at = |p: negs_marks::Pt| point(origin.x + px(p.x as f32), origin.y + px(p.y as f32));
    let mut builder = match stroke {
        Some(w) => PathBuilder::stroke(px(w)),
        None => PathBuilder::fill(),
    };
    for seg in &path.0 {
        match *seg {
            negs_marks::Seg::Move(p) => builder.move_to(at(p)),
            negs_marks::Seg::Line(p) => builder.line_to(at(p)),
            negs_marks::Seg::Cubic(a, b, p) => builder.cubic_bezier_to(at(p), at(a), at(b)),
            negs_marks::Seg::Close => builder.close(),
        }
    }
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

/// A filled dot of radius `r` at `centre`.
pub fn paint_dot(window: &mut Window, centre: Point<Pixels>, r: f32, color: Hsla) {
    let bounds = Bounds { origin: point(centre.x - px(r), centre.y - px(r)), size: gpui::size(px(2.0 * r), px(2.0 * r)) };
    window.paint_quad(gpui::fill(bounds, color).corner_radii(px(r)));
}

/// The pencil stroke stretched along `rect` (`negs_marks::pencil`), `width`
/// wide with round ends; straight in Plain.
pub fn paint_pencil(window: &mut Window, rect: Bounds<Pixels>, plain: bool, width: f32, color: Hsla) {
    let r = negs_marks::Rect::new(0.0, 0.0, f32::from(rect.size.width) as f64, f32::from(rect.size.height) as f64);
    let path = negs_marks::pencil(r, plain);
    paint_marks_path(window, &path, rect.origin, Some(width), color);
    // Round caps: lyon's cap style isn't reachable through GPUI's builder.
    let ends = [path.0.first(), path.0.last()];
    for seg in ends.into_iter().flatten() {
        let p = match *seg {
            negs_marks::Seg::Move(p) | negs_marks::Seg::Line(p) | negs_marks::Seg::Cubic(_, _, p) => p,
            negs_marks::Seg::Close => continue,
        };
        paint_dot(window, point(rect.origin.x + px(p.x as f32), rect.origin.y + px(p.y as f32)), width / 2.0, color);
    }
}

/// Light Table's yellow highlighter swipe (`#ffd23f @ 0.85`, 8.5 pt wide,
/// outset horizontally by half its width, lifted `lift` DIPs behind the word).
/// Paint BEFORE the text so the dark ink sits cleanly on top (`L3`).
pub fn paint_highlighter(window: &mut Window, rect: Bounds<Pixels>, plain: bool, lift: f32, color: Hsla) {
    let w = negs_marks::HIGHLIGHTER_WIDTH as f32;
    let reach = w / 2.0;
    let shifted = Bounds {
        origin: point(rect.origin.x - px(reach * 0.35), rect.origin.y - px(lift)),
        size: gpui::size(rect.size.width + px(reach * 0.7), rect.size.height),
    };
    paint_pencil(window, shifted, plain, w, color);
}

/// Active word underline: Light Table yellow highlighter (lifted behind the
/// word's lower half) or standard grease-pencil / Plain straight bar (`L3`).
#[allow(dead_code)]
pub fn paint_word_underline(
    window: &mut Window,
    rect: Bounds<Pixels>,
    plain: bool,
    highlighter: bool,
    accent: Hsla,
    highlighter_ink: Hsla,
    lift: f32,
) {
    if highlighter {
        paint_highlighter(window, rect, plain, lift, highlighter_ink);
    } else {
        paint_pencil(window, rect, plain, negs_marks::PENCIL_WIDTH as f32, accent);
    }
}

/// The mark's dark halo where there's no blur (`halo_on` on Windows): two
/// soft outlines under it.
fn halo_strokes(window: &mut Window, outline: &[negs_marks::Pt], at: &impl Fn(negs_marks::Pt) -> Point<Pixels>) {
    for (width, alpha) in [(4.0, 0.22), (1.5, 0.6)] {
        let mut builder = PathBuilder::stroke(px(width));
        polygon(outline, at, &mut builder);
        if let Ok(path) = builder.build() {
            window.paint_path(path, gpui::black().opacity(alpha));
        }
    }
}

/// The `index`th hand-drawn star of `name`'s row centred on `centre`, with
/// its halo over a picture.
pub fn paint_star(window: &mut Window, name: &str, index: usize, centre: Point<Pixels>, color: Hsla, halo: bool) {
    let at = |p: negs_marks::Pt| point(centre.x + px(p.x as f32), centre.y + px(p.y as f32));
    let strokes = negs_marks::star_strokes(name, index);
    if halo {
        for stroke in &strokes {
            halo_strokes(window, stroke, &at);
        }
    }
    for stroke in &strokes {
        paint_outline(window, stroke, centre, 1.0, color);
    }
}

/// A reject's cross over the picture at `frame`, with its halo.
pub fn paint_cross(window: &mut Window, frame: Bounds<Pixels>, name: &str, color: Hsla, halo: bool) {
    let (w, h) = (f32::from(frame.size.width) as f64, f32::from(frame.size.height) as f64);
    let strokes = negs_marks::cross_strokes(w, h, name);
    let origin = frame.origin;
    let at = |p: negs_marks::Pt| point(origin.x + px(p.x as f32), origin.y + px(p.y as f32));
    if halo {
        for s in &strokes {
            halo_strokes(window, &s.outline, &at);
        }
    }
    for s in &strokes {
        paint_outline(window, &s.outline, origin, 1.0, color.opacity(color.a * s.opacity as f32));
    }
}

/// Plain's box round the picture at `frame` (PickBox.swift's plain branch):
/// a straight rounded line, centred `outset` outside the picture — a pick's
/// 2 wide (2 out in the strip, 3 in the grid), the selection's 3 wide, 7 out.
pub fn paint_plain_box(window: &mut Window, kind: BoxInk, frame: Bounds<Pixels>, color: Hsla) {
    let (outset, width) = match kind {
        BoxInk::Strip => (2.0, 2.0),
        BoxInk::Grid => (3.0, 2.0),
        BoxInk::Selection => (7.0, 3.0),
    };
    // A quad's border lies inside its bounds: grow them by half the line too.
    let grow = outset + width / 2.0;
    let bounds = Bounds {
        origin: point(frame.origin.x - px(grow), frame.origin.y - px(grow)),
        size: size(frame.size.width + px(2.0 * grow), frame.size.height + px(2.0 * grow)),
    };
    window.paint_quad(gpui::quad(bounds, px(4.0 + width / 2.0), transparent_black(), px(width), color, BorderStyle::Solid));
}

/// Plain's star: its width and the gap between stars in a row.
pub const PLAIN_STAR: f32 = 15.0;
pub const PLAIN_STAR_GAP: f32 = 3.0;
/// Plain's pill behind the stars, and the reject's round badge: how far in
/// from the picture's corner, and the pill's padding round the stars.
pub const PLAIN_INSET: f32 = 8.0;
const PILL_PAD: (f32, f32) = (6.0, 4.0);
const BADGE: f32 = 28.0;

/// The stars' and the reject cross's ink in Plain: they sit on their own
/// dark pill or badge, so light in both Plain themes (Plain's paper is black).
pub fn plain_mark_ink() -> Hsla {
    gpui::rgb(0xf2f2f2).into()
}

/// A filled five-pointed star `PLAIN_STAR` wide, centred on `(cx, cy)`: ten
/// points, the inner ones at 0.47 of the outer radius, nudged down so the
/// star sits in the middle of its box.
pub fn plain_star_points(cx: f32, cy: f32) -> Vec<(f32, f32)> {
    let outer = PLAIN_STAR / 2.0;
    let dy = outer * (1.0 - (36f32).to_radians().cos()) / 2.0;
    (0..10)
        .map(|i| {
            let r = if i % 2 == 0 { outer } else { outer * 0.47 };
            let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
            (cx + r * a.cos(), cy + dy + r * a.sin())
        })
        .collect()
}

/// The pill behind `rating` stars at the foot of `frame`, and the first
/// star's centre.
pub fn plain_stars_place(frame: Bounds<Pixels>, rating: u8) -> (Bounds<Pixels>, Point<Pixels>) {
    let n = rating.min(5) as f32;
    let w = n * PLAIN_STAR + (n - 1.0).max(0.0) * PLAIN_STAR_GAP + 2.0 * PILL_PAD.0;
    let h = PLAIN_STAR + 2.0 * PILL_PAD.1;
    let origin = point(frame.origin.x + px(PLAIN_INSET), frame.origin.y + frame.size.height - px(PLAIN_INSET + h));
    let first = point(origin.x + px(PILL_PAD.0 + PLAIN_STAR / 2.0), origin.y + px(h / 2.0));
    (Bounds { origin, size: size(px(w), px(h)) }, first)
}

/// Plain's stars at the foot of `frame`: a dark pill, then the stars as a
/// sprite when there is one, else as paths.
pub fn paint_plain_stars(window: &mut Window, frame: Bounds<Pixels>, rating: u8, sprite: Option<&crate::marks_raster::Sprite>, color: Hsla) {
    let (pill, first) = plain_stars_place(frame, rating);
    window.paint_quad(gpui::fill(pill, gpui::black().opacity(0.55)).corner_radii(pill.size.height / 2.0));
    if let Some(s) = sprite {
        s.paint(window, first);
        return;
    }
    for i in 0..rating.min(5) {
        let cx = f32::from(first.x) + i as f32 * (PLAIN_STAR + PLAIN_STAR_GAP);
        let points: Vec<negs_marks::Pt> = plain_star_points(cx, f32::from(first.y)).into_iter().map(|(x, y)| negs_marks::pt(x as f64, y as f64)).collect();
        paint_outline(window, &points, point(px(0.0), px(0.0)), 1.0, color);
    }
}

/// Plain's mark on a reject (the picture is already dimmed): a round dark
/// badge with a small cross, in the picture's top left corner.
pub fn paint_plain_reject(window: &mut Window, frame: Bounds<Pixels>, color: Hsla) {
    let origin = point(frame.origin.x + px(PLAIN_INSET), frame.origin.y + px(PLAIN_INSET));
    let badge = Bounds { origin, size: size(px(BADGE), px(BADGE)) };
    window.paint_quad(gpui::fill(badge, gpui::black().opacity(0.62)).corner_radii(px(BADGE / 2.0)));
    let (cx, cy, arm) = (f32::from(origin.x) + BADGE / 2.0, f32::from(origin.y) + BADGE / 2.0, 5.5);
    let mut b = PathBuilder::stroke(px(2.0));
    b.move_to(point(px(cx - arm), px(cy - arm)));
    b.line_to(point(px(cx + arm), px(cy + arm)));
    b.move_to(point(px(cx + arm), px(cy - arm)));
    b.line_to(point(px(cx - arm), px(cy + arm)));
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// A pick's (or the selection's) box round the picture at `frame`.
pub fn paint_box(window: &mut Window, kind: BoxInk, frame: Bounds<Pixels>, name: &str, color: Hsla) {
    let (w, h) = (f32::from(frame.size.width) as f64, f32::from(frame.size.height) as f64);
    let pick = match kind {
        BoxInk::Strip => negs_marks::pick_box_strip(w, h, name),
        BoxInk::Grid => negs_marks::pick_box_grid(w, h, name),
        BoxInk::Selection => negs_marks::pick_box_selection(w, h, name),
    };
    let (sin, cos) = pick.tilt.to_radians().sin_cos();
    let (cx, cy) = (w * 0.5, h * 0.5);
    let origin = frame.origin;
    let at = |p: negs_marks::Pt| {
        let (dx, dy) = (p.x - cx, p.y - cy);
        point(origin.x + px((dx * cos - dy * sin + cx) as f32), origin.y + px((dx * sin + dy * cos + cy) as f32))
    };
    for stroke in &pick.strokes {
        if stroke.len() < 3 {
            continue;
        }
        let mut builder = PathBuilder::fill();
        polygon(stroke, at, &mut builder);
        if let Ok(path) = builder.build() {
            window.paint_path(path, color);
        }
    }
}


/// A pencil ring round `rect` (`negs_marks::ring`), turned `tilt` degrees
/// about its centre (upright in Plain), `RING_LINE_WIDTH` wide.
pub fn paint_ring(window: &mut Window, rect: Bounds<Pixels>, radii: negs_marks::Radii, tilt: f64, plain: bool, color: Hsla) {
    paint_ring_width(window, rect, radii, tilt, plain, negs_marks::RING_LINE_WIDTH as f32, color);
}

/// A ring drawn as `PencilRing().pencil()`: Light Table's highlighter
/// (8.5 wide, `#ffd23f @ 0.85`), else the pencil in `accent`.
pub fn paint_ink_ring(window: &mut Window, rect: Bounds<Pixels>, radii: negs_marks::Radii, tilt: f64, theme: &crate::theme_gpui::GpuiTheme) {
    let plain = theme.tokens.plain;
    if theme.tokens.highlighter {
        paint_ring_width(window, rect, radii, tilt, plain, negs_marks::HIGHLIGHTER_WIDTH as f32, theme.highlighter_ink);
    } else {
        paint_ring(window, rect, radii, tilt, plain, theme.accent);
    }
}

/// `paint_ring` with its line `width` wide.
pub fn paint_ring_width(window: &mut Window, rect: Bounds<Pixels>, radii: negs_marks::Radii, tilt: f64, plain: bool, width: f32, color: Hsla) {
    let (w, h) = (f32::from(rect.size.width) as f64, f32::from(rect.size.height) as f64);
    let path = negs_marks::ring(negs_marks::Rect::new(0.0, 0.0, w, h), radii, plain);
    let (s, c) = negs_marks::ring_tilt(tilt, plain).to_radians().sin_cos();
    let turn = |p: negs_marks::Pt| {
        let (dx, dy) = (p.x - w / 2.0, p.y - h / 2.0);
        negs_marks::Pt { x: w / 2.0 + dx * c - dy * s, y: h / 2.0 + dx * s + dy * c }
    };
    let turned = negs_marks::Path(
        path.0
            .into_iter()
            .map(|seg| match seg {
                negs_marks::Seg::Move(p) => negs_marks::Seg::Move(turn(p)),
                negs_marks::Seg::Line(p) => negs_marks::Seg::Line(turn(p)),
                negs_marks::Seg::Cubic(a, b, p) => negs_marks::Seg::Cubic(turn(a), turn(b), turn(p)),
                negs_marks::Seg::Close => negs_marks::Seg::Close,
            })
            .collect(),
    );
    paint_marks_path(window, &turned, rect.origin, Some(width), color);
}
