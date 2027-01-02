//! View › Guides: lines over the photograph to compose and level by. They
//! lie on the photograph as cropped, without its border, in the viewer, in
//! Crop (on the crop) and in Compare (on each photograph), and stay with it
//! through zoom and pan. Only on screen: exports never have them.

use gpui::{Hsla, PathBuilder, Window, point, px};
use negs_app::crop::Rect;

use crate::print;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Guide {
    #[default]
    None,
    Thirds,
    Golden,
    Centre,
    Diagonals,
    /// Squares, for levelling and lining up.
    Squares,
}

/// A line from one point to another, as fractions of the photograph.
type Line = [(f64, f64); 2];

/// 1/φ², where the golden ratio cuts an edge.
const GOLDEN: f64 = 0.381_966_011_250_105;
/// Squares along the photograph's short side.
const SQUARES: f64 = 8.0;

impl Guide {
    pub const ALL: [Guide; 6] = [Self::None, Self::Thirds, Self::Golden, Self::Centre, Self::Diagonals, Self::Squares];

    /// The choice as the settings store it.
    pub fn key(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Thirds => "thirds",
            Self::Golden => "golden",
            Self::Centre => "centre",
            Self::Diagonals => "diagonals",
            Self::Squares => "squares",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|g| g.key() == key).unwrap_or_default()
    }

    /// The lines on a photograph `width` by `height` (any unit).
    pub fn lines(self, width: f64, height: f64) -> Vec<Line> {
        let down = |x: f64| [(x, 0.0), (x, 1.0)];
        let across = |y: f64| [(0.0, y), (1.0, y)];
        let both = |cuts: &[f64]| cuts.iter().flat_map(|&c| [down(c), across(c)]).collect();
        match self {
            Self::None => vec![],
            Self::Thirds => both(&[1.0 / 3.0, 2.0 / 3.0]),
            Self::Golden => both(&[GOLDEN, 1.0 - GOLDEN]),
            Self::Centre => both(&[0.5]),
            Self::Diagonals => vec![[(0.0, 0.0), (1.0, 1.0)], [(1.0, 0.0), (0.0, 1.0)]],
            Self::Squares => {
                if width <= 0.0 || height <= 0.0 {
                    return vec![];
                }
                // Out from the middle, so both edges cut the squares alike.
                let cell = width.min(height) / SQUARES;
                let cuts = |side: f64| {
                    let step = cell / side;
                    let n = (0.5 / step - 1e-6).floor() as i32;
                    (-n..=n).map(move |i| 0.5 + i as f64 * step)
                };
                cuts(width).map(down).chain(cuts(height).map(across)).collect()
            }
        }
    }
}

/// Draws `guide` over the photograph at `photo` (window DIPs), one DIP wide
/// at any zoom: white, with a soft dark edge that holds it on a white sky.
pub fn paint(window: &mut Window, photo: Rect, guide: Guide) {
    let sf = window.scale_factor().max(1.0) as f64;
    let snap = |v: f64| (v * sf).round() / sf;
    let lines = guide.lines(photo.width, photo.height);
    // The edges first, so no crossing is darkened over a white line.
    for (width, color) in [(3.0, gpui::black().opacity(0.22)), (1.0, gpui::white().opacity(0.62))] {
        for &[(x0, y0), (x1, y1)] in &lines {
            let (x0, y0) = (photo.x + photo.width * x0, photo.y + photo.height * y0);
            let (x1, y1) = (photo.x + photo.width * x1, photo.y + photo.height * y1);
            // The white line starts on a whole pixel, its edge a DIP around it.
            if x0 == x1 {
                fill(window, Rect::new(snap(x0 - 0.5) - (width - 1.0) / 2.0, y0, width, y1 - y0), color);
            } else if y0 == y1 {
                fill(window, Rect::new(x0, snap(y0 - 0.5) - (width - 1.0) / 2.0, x1 - x0, width), color);
            } else {
                let mut path = PathBuilder::stroke(px(width as f32));
                path.move_to(point(px(x0 as f32), px(y0 as f32)));
                path.line_to(point(px(x1 as f32), px(y1 as f32)));
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        }
    }
}

fn fill(window: &mut Window, r: Rect, color: Hsla) {
    window.paint_quad(gpui::fill(print::bounds(r), color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guide_is_remembered_by_its_key() {
        for guide in Guide::ALL {
            assert_eq!(Guide::from_key(guide.key()), guide);
        }
        assert_eq!(Guide::from_key("nonsense"), Guide::None);
    }

    #[test]
    fn guides_are_the_same_from_either_side() {
        for (w, h) in [(6000.0, 4000.0), (4000.0, 6000.0), (4000.0, 4000.0), (6500.0, 2400.0)] {
            for guide in Guide::ALL {
                let lines = guide.lines(w, h);
                assert_eq!(lines.is_empty(), guide == Guide::None);
                for [a, b] in &lines {
                    let mirrored = [(1.0 - a.0, a.1), (1.0 - b.0, b.1)];
                    let same = |p: (f64, f64), q: (f64, f64)| (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9;
                    assert!(lines.iter().any(|[c, d]| (same(*c, mirrored[0]) && same(*d, mirrored[1])) || (same(*c, mirrored[1]) && same(*d, mirrored[0]))), "{guide:?} {w}×{h}");
                }
            }
        }
    }

    #[test]
    fn squares_are_square_and_leave_the_edges_alone() {
        for (w, h) in [(6000.0, 4000.0), (4000.0, 5000.0), (4000.0, 4000.0)] {
            let lines = Guide::Squares.lines(w, h);
            let xs: Vec<f64> = lines.iter().filter(|[a, b]| a.0 == b.0).map(|[a, _]| a.0 * w).collect();
            let ys: Vec<f64> = lines.iter().filter(|[a, b]| a.1 == b.1).map(|[a, _]| a.1 * h).collect();
            assert!((xs[1] - xs[0] - (ys[1] - ys[0])).abs() < 1e-6);
            assert!(xs.iter().all(|&x| x > 1.0 && x < w - 1.0) && ys.iter().all(|&y| y > 1.0 && y < h - 1.0), "{w}×{h}");
        }
    }
}
