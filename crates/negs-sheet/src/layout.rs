//! Where strips go on a page, in millimetres. The film is 135 as
//! `spektrafilm-io`'s `film35.rs` draws it (ISO 1007): 35 mm wide, a frame
//! every 38 mm with a 36 × 24 mm gate, eight perforations to a frame.

use serde::{Deserialize, Serialize};

pub const FILM: f64 = 35.0;
pub const PITCH: f64 = 38.0;
pub const PERF_PITCH: f64 = 4.75;
/// The gate within a frame's 38 mm: x, y, width, height.
pub const GATE: (f64, f64, f64, f64) = (1.0, 5.5, 36.0, 24.0);
/// Between two strips.
pub const GAP: f64 = 1.5;
/// Kept clear at the page's edges: no printer prints closer.
pub const MARGIN: f64 = 9.0;
/// Where the heading starts, from the top edge, on an upright page.
pub const HEAD_TOP: f64 = 7.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Paper {
    #[default]
    A4,
    Letter,
}

impl Paper {
    pub const ALL: [Paper; 2] = [Paper::A4, Paper::Letter];
    /// Upright, in millimetres.
    pub fn size(self) -> (f64, f64) {
        match self {
            Paper::A4 => (210.0, 297.0),
            Paper::Letter => (215.9, 279.4),
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Paper::A4 => "A4",
            Paper::Letter => "Letter",
        }
    }
}

/// How large the frames are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FrameSize {
    /// 36 × 24 mm: five to a strip, seven strips, on an upright page (an
    /// 8 × 10 in sheet's layout): 35 a sheet.
    #[default]
    Actual,
    /// Six to a strip, six strips, on a sideways page, shrunk to fit: a roll
    /// of 36 a sheet.
    Roll,
}

impl FrameSize {
    pub const ALL: [FrameSize; 2] = [FrameSize::Actual, FrameSize::Roll];
    pub fn title(self) -> &'static str {
        match self {
            FrameSize::Actual => "Actual size",
            FrameSize::Roll => "36 to a page",
        }
    }
}

/// What's round the strips: black, as a contact print is, or white paper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ground {
    #[default]
    Black,
    White,
}

impl Ground {
    pub const ALL: [Ground; 2] = [Ground::Black, Ground::White];
    pub fn title(self) -> &'static str {
        match self {
            Ground::Black => "Black",
            Ground::White => "White",
        }
    }
}

/// Upright photographs: on their side in the frame, as on film, or standing
/// in its middle with film either side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Upright {
    #[default]
    Side,
    Standing,
}

impl Upright {
    pub const ALL: [Upright; 2] = [Upright::Side, Upright::Standing];
    pub fn title(self) -> &'static str {
        match self {
            Upright::Side => "On their side",
            Upright::Standing => "Standing",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    #[default]
    Pdf,
    /// One JPEG a sheet, at 300 dpi.
    Jpeg,
}

impl Format {
    pub const ALL: [Format; 2] = [Format::Pdf, Format::Jpeg];
    pub fn title(self) -> &'static str {
        match self {
            Format::Pdf => "PDF",
            Format::Jpeg => "JPEG",
        }
    }
    pub fn extension(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Jpeg => "jpg",
        }
    }
}

/// The card's choices, as the preferences and a batch's journal keep them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub paper: Paper,
    pub size: FrameSize,
    pub ground: Ground,
    pub upright: Upright,
    pub format: Format,
    /// Include: rejected photographs, pick boxes and reject crosses, stars,
    /// and file names along the film.
    pub rejects: bool,
    pub flags: bool,
    pub stars: bool,
    pub names: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            paper: Paper::A4,
            size: FrameSize::Actual,
            ground: Ground::Black,
            upright: Upright::Side,
            format: Format::Pdf,
            rejects: true,
            flags: true,
            stars: true,
            names: true,
        }
    }
}

/// A sheet's heading: on an upright page above the strips, on a sideways one
/// in the margin beside them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub side: bool,
}

/// Where everything goes on one sheet, for `count` frames in all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    /// The page, in millimetres.
    pub page: (f64, f64),
    /// Frames to a strip, strips to a sheet.
    pub per: usize,
    pub rows: usize,
    /// The film's scale: 1 is real size.
    pub scale: f64,
    /// The first strip's top left.
    pub x0: f64,
    pub y0: f64,
    pub head: Head,
    pub pages: usize,
}

impl Plan {
    pub fn new(options: &Options, count: usize) -> Plan {
        let (w, h) = options.paper.size();
        let block = |rows: usize| rows as f64 * FILM + (rows - 1) as f64 * GAP;
        let (page, per, rows, scale, x0, y0, head) = match options.size {
            FrameSize::Actual => {
                let (per, rows) = (5, 7);
                let x0 = (w - per as f64 * PITCH) / 2.0;
                let y0 = h - MARGIN - block(rows);
                let head = Head { x: x0, y: HEAD_TOP, w: per as f64 * PITCH, h: y0 - HEAD_TOP - 3.0, side: false };
                ((w, h), per, rows, 1.0, x0, y0, head)
            }
            FrameSize::Roll => {
                let (w, h) = (h, w);
                let (per, rows) = (6, 6);
                let scale = (h - 2.0 * MARGIN) / block(rows);
                let x0 = w - MARGIN - per as f64 * PITCH * scale;
                let head = Head { x: MARGIN, y: MARGIN, w: x0 - MARGIN - 8.0, h: h - 2.0 * MARGIN, side: true };
                ((w, h), per, rows, scale, x0, MARGIN, head)
            }
        };
        let per_page = per * rows;
        Plan { page, per, rows, scale, x0, y0, head, pages: count.div_ceil(per_page).max(1) }
    }

    pub fn per_page(&self) -> usize {
        self.per * self.rows
    }

    /// The page in points, as a PDF measures it.
    pub fn page_points(&self) -> (f32, f32) {
        ((self.page.0 / 25.4 * 72.0) as f32, (self.page.1 / 25.4 * 72.0) as f32)
    }

    /// The page in pixels at `dpi`.
    pub fn page_pixels(&self, dpi: f64) -> (u32, u32) {
        ((self.page.0 / 25.4 * dpi).round() as u32, (self.page.1 / 25.4 * dpi).round() as u32)
    }

    /// The top left of strip `row` (0 at the top of the sheet).
    pub fn strip_origin(&self, row: usize) -> (f64, f64) {
        (self.x0, self.y0 + row as f64 * (FILM + GAP) * self.scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(paper: Paper, size: FrameSize) -> Options {
        Options { paper, size, ..Options::default() }
    }

    #[test]
    fn actual_size_puts_35_frames_on_an_upright_page_inside_the_margins() {
        for paper in Paper::ALL {
            let plan = Plan::new(&opts(paper, FrameSize::Actual), 36);
            let (w, h) = paper.size();
            assert_eq!(plan.page, (w, h));
            assert_eq!((plan.per, plan.rows, plan.scale), (5, 7, 1.0));
            assert_eq!(plan.per_page(), 35);
            assert_eq!(plan.pages, 2, "the 36th frame goes on a second sheet");
            assert!(plan.x0 >= MARGIN, "{paper:?}: side margin {}", plan.x0);
            let bottom = plan.strip_origin(6).1 + FILM;
            assert!((h - bottom - MARGIN).abs() < 1e-9, "{paper:?}: strips end at the bottom margin");
            assert!(plan.head.h >= 6.0, "{paper:?}: room for a heading, {} mm", plan.head.h);
        }
    }

    #[test]
    fn a_roll_to_a_page_fits_36_frames_sideways_at_about_ninety_percent() {
        let a4 = Plan::new(&opts(Paper::A4, FrameSize::Roll), 36);
        assert_eq!(a4.page, (297.0, 210.0));
        assert_eq!((a4.per_page(), a4.pages), (36, 1));
        assert!((a4.scale - 0.8828).abs() < 1e-3, "{}", a4.scale);
        let letter = Plan::new(&opts(Paper::Letter, FrameSize::Roll), 36);
        assert!((letter.scale - 0.9099).abs() < 1e-3, "{}", letter.scale);
        for plan in [a4, letter] {
            let bottom = plan.strip_origin(5).1 + FILM * plan.scale;
            assert!(bottom <= plan.page.1 - MARGIN + 1e-9);
            assert!(plan.x0 + 6.0 * PITCH * plan.scale <= plan.page.0 - MARGIN + 1e-9);
            assert!(plan.head.w > 40.0, "the heading's column: {} mm", plan.head.w);
        }
    }

    #[test]
    fn pages_round_up_and_an_empty_sheet_still_has_one() {
        let o = opts(Paper::A4, FrameSize::Actual);
        assert_eq!(Plan::new(&o, 0).pages, 1);
        assert_eq!(Plan::new(&o, 35).pages, 1);
        assert_eq!(Plan::new(&o, 200).pages, 6);
        assert_eq!(Plan::new(&opts(Paper::A4, FrameSize::Roll), 200).pages, 6);
    }

    #[test]
    fn page_sizes_in_points_and_pixels() {
        let plan = Plan::new(&opts(Paper::A4, FrameSize::Actual), 1);
        let (w, h) = plan.page_points();
        assert!((w - 595.28).abs() < 0.01 && (h - 841.89).abs() < 0.01);
        assert_eq!(plan.page_pixels(300.0), (2480, 3508));
    }

    #[test]
    fn options_read_back_from_older_or_partial_json() {
        let o: Options = serde_json::from_str(r#"{"paper":"letter","stars":false}"#).unwrap();
        assert_eq!(o.paper, Paper::Letter);
        assert!(!o.stars && o.rejects && o.flags && o.names);
        assert_eq!(o.size, FrameSize::Actual);
    }
}
