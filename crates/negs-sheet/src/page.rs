//! One sheet as SVG, in millimetres: the ground, the strips with their
//! perforations and edge print, each frame's photograph, the pencil marks
//! and the heading. A contact print is the film's negative: the holes print
//! darkest, the base a little lighter than the exposed paper round it, the
//! edge print light. The same drawing as `design/proposals/r34/sheet.js`.

use std::fmt::Write as _;

use base64::Engine as _;

use crate::fonts::{Face, Fonts};
use crate::layout::{FILM, GATE, Ground, Options, PERF_PITCH, PITCH, Plan, Upright};
use crate::{Flag, Frame, Heading, Ink};

/// Kodak Standard perforations (still films): along, across, corner radius.
const KS: (f64, f64, f64) = (1.981, 2.794, 0.51);
/// Bell & Howell (cine camera negatives): rounder ends.
const BH: (f64, f64, f64) = (1.854, 2.794, 0.92);
/// Film edge to the outside of the perforations.
const PERF_EDGE: f64 = 2.01;
/// Millimetres in a point: the marks are drawn in points, as in the grid.
const PT: f64 = 25.4 / 72.0;
/// Red grease pencil, sampled from the moodboard's sheets.
const RED: &str = "#d4502f";

const EDGE_SIZE: f64 = 1.75;
const NAME_SIZE: f64 = 1.5;
/// The file name's room in the bottom edge, before ▸12A.
const NAME_ROOM: f64 = 18.9;

struct Colours {
    ground: &'static str,
    base: &'static str,
    hole: &'static str,
    text: &'static str,
    dim: &'static str,
}

fn colours(ground: Ground) -> Colours {
    match ground {
        Ground::Black => Colours { ground: "#0b0a09", base: "#1b1917", hole: "#050505", text: "#ebe5d8", dim: "#948b7d" },
        Ground::White => Colours { ground: "#ffffff", base: "#1b1917", hole: "#050505", text: "#1d1b19", dim: "#6f6a62" },
    }
}

fn ink(ink: Ink) -> &'static str {
    match ink {
        Ink::Negative => "#c98a45",
        Ink::BlackAndWhite => "#e6e2d8",
        Ink::Slide => "#d9c27e",
    }
}

/// Text for an SVG attribute or element: escaped, without control characters.
pub(crate) fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// A small seeded number in [0, 1) from a name (FNV-1a, then mulberry32's
/// mix), so a strip is always as crooked as last time.
fn seeded(name: &str) -> f64 {
    let mut random = negs_marks::Random::new(negs_marks::hash(name));
    random.next()
}

fn points(points: &[negs_marks::Pt], out: &mut String) {
    for (i, p) in points.iter().enumerate() {
        let _ = write!(out, "{}{:.2} {:.2}", if i == 0 { 'M' } else { 'L' }, p.x, p.y);
    }
    out.push('Z');
}

fn path_data(path: &negs_marks::Path) -> String {
    let mut d = String::new();
    for seg in &path.0 {
        let _ = match *seg {
            negs_marks::Seg::Move(p) => write!(d, "M{:.2} {:.2}", p.x, p.y),
            negs_marks::Seg::Line(p) => write!(d, "L{:.2} {:.2}", p.x, p.y),
            negs_marks::Seg::Cubic(a, b, p) => write!(d, "C{:.2} {:.2} {:.2} {:.2} {:.2} {:.2}", a.x, a.y, b.x, b.y, p.x, p.y),
            negs_marks::Seg::Close => write!(d, "Z"),
        };
    }
    d
}

/// The heading's words: film, then how many, picked and rejected.
fn counts(all: &[&Frame], options: &Options) -> (String, String, String) {
    let mut films: Vec<&str> = Vec::new();
    for frame in all {
        if !films.contains(&frame.film_name.as_str()) {
            films.push(&frame.film_name);
        }
    }
    let film = match films.as_slice() {
        [] => String::new(),
        [one] => (*one).to_string(),
        many => format!("{} films", many.len()),
    };
    let n = all.len();
    let many = if n == 1 { "1 photograph".to_string() } else { format!("{n} photographs") };
    let picks = all.iter().filter(|f| f.flag == Some(Flag::Pick)).count();
    let rejects = all.iter().filter(|f| f.flag == Some(Flag::Reject)).count();
    let mut marked = Vec::new();
    if options.flags && picks > 0 {
        marked.push(format!("{picks} picked"));
    }
    if options.flags && rejects > 0 {
        marked.push(format!("{rejects} rejected"));
    }
    (film, many, marked.join(", "))
}

/// Page `page` (from 0) of a sheet of `all` frames, as an SVG document.
pub fn svg(all: &[&Frame], heading: &Heading, options: &Options, plan: &Plan, page: usize, fonts: &Fonts) -> String {
    let c = colours(options.ground);
    let (w, h) = plan.page;
    let (wp, hp) = plan.page_points();
    let mut out = String::with_capacity(64 * 1024);
    let _ = write!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{wp}" height="{hp}" viewBox="0 0 {w} {h}"><rect width="{w}" height="{h}" fill="{}"/>"#,
        c.ground
    );
    let per_page = plan.per_page();
    let first = page * per_page;
    let mine = &all[first.min(all.len())..(first + per_page).min(all.len())];
    for (row, frames) in mine.chunks(plan.per).enumerate() {
        let (x, y) = plan.strip_origin(row);
        let _ = write!(out, r#"<g transform="translate({x:.3} {y:.3}) scale({:.5})">"#, plan.scale);
        strip(&mut out, frames, first + row * plan.per, options, &c, fonts);
        out.push_str("</g>");
    }
    head(&mut out, all, heading, options, plan, page, &c, fonts);
    out.push_str("</svg>");
    out
}

fn strip(out: &mut String, frames: &[&Frame], start: usize, options: &Options, c: &Colours, fonts: &Fonts) {
    let len = frames.len() as f64 * PITCH;
    // Strips lie a little off straight, as they do in a contact printer.
    let skew = (seeded(&format!("{}\u{00B7}strip", frames[0].name)) - 0.5) * 0.3;
    let _ = write!(out, r#"<g transform="rotate({skew:.3} {:.2} {:.2})"><rect width="{len}" height="{FILM}" fill="{}"/>"#, len / 2.0, FILM / 2.0, c.base);
    let (gx, gy, gw, gh) = GATE;
    for (i, frame) in frames.iter().enumerate() {
        let u = i as f64 * PITCH;
        let (pw, ph, pr) = if frame.cine { BH } else { KS };
        for k in 0..8 {
            let px = u + PERF_PITCH * k as f64 + (PERF_PITCH - pw) / 2.0;
            for py in [PERF_EDGE, FILM - PERF_EDGE - ph] {
                let _ = write!(out, r#"<rect x="{px:.3}" y="{py:.3}" width="{pw}" height="{ph}" rx="{pr}" fill="{}"/>"#, c.hole);
            }
        }
        // The photograph, whole, in the gate.
        let (x, y) = (u + gx, gy);
        let _ = write!(out, r##"<rect x="{x}" y="{y}" width="{gw}" height="{gh}" fill="#000"/>"##);
        let upright = frame.height > frame.width;
        let data = base64::engine::general_purpose::STANDARD.encode(&frame.jpeg);
        if upright && options.upright == Upright::Side {
            let (cx, cy) = (x + gw / 2.0, y + gh / 2.0);
            let _ = write!(
                out,
                r#"<image x="{:.3}" y="{:.3}" width="{gh}" height="{gw}" preserveAspectRatio="xMidYMid meet" transform="rotate(-90 {cx:.3} {cy:.3})" xlink:href="data:image/jpeg;base64,{data}"/>"#,
                cx - gh / 2.0,
                cy - gw / 2.0
            );
        } else {
            let _ = write!(out, r#"<image x="{x}" y="{y}" width="{gw}" height="{gh}" preserveAspectRatio="xMidYMid meet" xlink:href="data:image/jpeg;base64,{data}"/>"#);
        }
        // Edge print: the frame's number and film along the top, as the
        // film has it; the file's name along the bottom, where a still film
        // has its DX code.
        let ink = ink(frame.ink);
        let number = start + i + 1;
        let edge = fonts.css_family(Face::Edge);
        let _ = write!(out, r#"<text x="{:.2}" y="1.62" font-family="{edge}" font-weight="600" font-size="{EDGE_SIZE}" letter-spacing="0.105" fill="{ink}">{number}</text>"#, u + 1.3);
        if !frame.edge.is_empty() {
            let _ = write!(out, r#"<text x="{:.2}" y="1.62" font-family="{edge}" font-weight="600" font-size="{EDGE_SIZE}" letter-spacing="0.105" fill="{ink}">{}</text>"#, u + 6.5, esc(&fonts.printable(&frame.edge, Face::Edge)));
        }
        // ▸12A, the frame's number by the DX code. The arrow is drawn: the
        // face hasn't one, and a fallback face would take the number too.
        let _ = write!(out, r#"<path d="M{:.2} 33.72 l0.62 0.36 l-0.62 0.36 Z" fill="{ink}"/>"#, u + 21.3);
        let _ = write!(out, r#"<text x="{:.2}" y="34.55" font-family="{edge}" font-weight="600" font-size="{NAME_SIZE}" letter-spacing="0.09" fill="{ink}">{number}A</text>"#, u + 22.1);
        if options.names {
            let name = fonts.fit(&fonts.printable(&frame.name, Face::Edge), Face::Edge, NAME_SIZE, 0.03, NAME_ROOM);
            let _ = write!(out, r#"<text x="{:.2}" y="34.55" font-family="{edge}" font-weight="600" font-size="{NAME_SIZE}" letter-spacing="0.03" fill="{ink}">{}</text>"#, u + 1.3, esc(&name));
        }
        marks(out, frame, u, upright && options.upright == Upright::Standing, options);
    }
    out.push_str("</g>");
}

/// Red grease pencil: the pick's box round the picture and the reject's
/// cross over it, the shapes the grid draws for the same file name; the
/// stars at the right-hand end of the bottom edge.
fn marks(out: &mut String, frame: &Frame, u: f64, standing: bool, options: &Options) {
    let (gx, gy, gw, gh) = GATE;
    let pw = if standing { 16.0 } else { gw };
    let x = u + gx + (gw - pw) / 2.0;
    let (w, h) = (pw / PT, gh / PT);
    let place = format!(r#"transform="translate({x:.3} {gy}) scale({PT:.6})""#);
    if options.flags && frame.flag == Some(Flag::Pick) {
        let pick = negs_marks::pick_box_grid(w, h, &frame.name);
        let (sin, cos) = pick.tilt.to_radians().sin_cos();
        let (cx, cy) = (w / 2.0, h / 2.0);
        let mut d = String::new();
        for stroke in pick.strokes.iter().filter(|s| s.len() >= 3) {
            let turned: Vec<negs_marks::Pt> = stroke
                .iter()
                .map(|p| {
                    let (dx, dy) = (p.x - cx, p.y - cy);
                    negs_marks::Pt { x: dx * cos - dy * sin + cx, y: dx * sin + dy * cos + cy }
                })
                .collect();
            points(&turned, &mut d);
        }
        let _ = write!(out, r#"<path {place} d="{d}" fill="{RED}" fill-opacity="0.93"/>"#);
    }
    if options.flags && frame.flag == Some(Flag::Reject) {
        for stroke in negs_marks::cross_strokes(w, h, &frame.name) {
            let mut d = String::new();
            points(&stroke.outline, &mut d);
            let _ = write!(out, r#"<path {place} d="{d}" fill="{RED}" fill-opacity="{:.2}"/>"#, stroke.opacity);
        }
    }
    if options.stars {
        for j in 0..frame.stars.min(5) as usize {
            let d = path_data(&negs_marks::star_path(&frame.name, j));
            let _ = write!(out, r#"<path transform="translate({:.2} 33.9) scale({:.5})" d="{d}" fill="{RED}"/>"#, u + 26.2 + j as f64 * 2.35, PT * 0.5);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn head(out: &mut String, all: &[&Frame], heading: &Heading, options: &Options, plan: &Plan, page: usize, c: &Colours, fonts: &Fonts) {
    let head = plan.head;
    let serif = fonts.css_family(Face::Serif);
    let (film, many, marked) = counts(all, options);
    let title = fonts.printable(&heading.title, Face::Serif);
    let sheet = if plan.pages > 1 { format!("Sheet {} of {}", page + 1, plan.pages) } else { String::new() };
    let text = |out: &mut String, x: f64, y: f64, size: f64, colour: &str, italic: bool, end: bool, words: &str| {
        let _ = write!(
            out,
            r#"<text x="{x:.2}" y="{y:.2}" font-family="{serif}" font-size="{size}" fill="{colour}"{}{}>{}</text>"#,
            if italic { r#" font-style="italic""# } else { "" },
            if end { r#" text-anchor="end""# } else { "" },
            esc(words)
        );
    };
    if !head.side {
        let line = [heading.date.as_str(), film.as_str(), &[many.as_str(), marked.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(", ")]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join("  \u{00B7}  ");
        if head.h >= 14.0 {
            // Two lines, sitting on the strips.
            let base = head.y + head.h - 1.5;
            let title = fonts.fit(&title, Face::Serif, 7.0, 0.0, head.w - 40.0);
            text(out, head.x, base - 6.6, 7.0, c.text, false, false, &title);
            text(out, head.x, base, 3.0, c.dim, true, false, &line);
            if !sheet.is_empty() {
                text(out, head.x + head.w, base - 6.6, 3.0, c.dim, true, true, &sheet);
            }
        } else {
            // One line: the title, and the rest at the right.
            let rest = if sheet.is_empty() { line } else { format!("{line}  \u{00B7}  {sheet}") };
            let room = head.w - fonts.width(&rest, Face::Italic, 2.7, 0.0) - 6.0;
            let title = fonts.fit(&title, Face::Serif, 5.4, 0.0, room.max(20.0));
            text(out, head.x, head.y + 5.2, 5.4, c.text, false, false, &title);
            text(out, head.x + head.w, head.y + 5.2, 2.7, c.dim, true, true, &rest);
        }
    } else {
        let mut y = head.y + 7.0;
        for line in fonts.wrap(&title, Face::Serif, 7.0, head.w).into_iter().take(4) {
            text(out, head.x, y, 7.0, c.text, false, false, &line);
            y += 8.0;
        }
        y += 2.0;
        for part in [heading.date.as_str(), &film, &many, &marked, &sheet] {
            if part.is_empty() {
                continue;
            }
            for line in fonts.wrap(part, Face::Italic, 3.2, head.w) {
                text(out, head.x, y, 3.2, c.dim, true, false, &line);
                y += 4.6;
            }
        }
    }
    // Who made it, small, in the bottom margin.
    let x = if head.side { head.x } else { plan.x0 };
    text(out, x, plan.page.1 - 4.2, 2.3, c.dim, false, false, "Negs");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_drops_control_characters_and_escapes_markup() {
        assert_eq!(esc("a<b>&\"c'\u{7}d"), "a&lt;b&gt;&amp;&quot;c&#39;d");
    }

    #[test]
    fn the_seed_is_stable() {
        assert_eq!(seeded("DSC_0001.NEF"), seeded("DSC_0001.NEF"));
        assert_ne!(seeded("DSC_0001.NEF"), seeded("DSC_0002.NEF"));
    }
}
