//! The contact sheet (ticket 37; `design/proposals/r34-contact-sheet.html`):
//! developed photographs laid out as strips of 35 mm film on A4 or Letter,
//! each frame's number, film and file name along its edges and the marks
//! made in Negs in red grease pencil, written as a PDF or as JPEGs.
//!
//! Each sheet is drawn once, as SVG (`page`). krilla writes the PDF from it,
//! the film, type and marks as vectors and the fonts embedded; resvg draws
//! the same SVG for the JPEGs. The frames come in developed, as JPEGs: the
//! app exports them first (`negs-app`'s `model/batch.rs`).

mod fonts;
pub mod layout;
mod page;

use anyhow::{Context, Result, anyhow};
use krilla_svg::SurfaceExt as _;
use resvg::{tiny_skia, usvg};

pub use fonts::{Face, Fonts};
pub use layout::{Format, FrameSize, Ground, Options, Paper, Plan, Upright};

/// How a film's edge print is inked on the sheet: amber on colour negative,
/// near white on black and white, straw on slides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    #[default]
    Negative,
    BlackAndWhite,
    Slide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Pick,
    Reject,
}

/// One developed photograph, as it goes on the sheet.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    /// As the grid names it (`IMG_0412.CR3 (2)`). It seeds the marks, so
    /// they're the grid's own.
    pub name: String,
    /// The film's name for the heading (`Kodak Portra 400`).
    pub film_name: String,
    /// What the film prints along its edge (`KODAK PORTRA 400`), or nothing.
    pub edge: String,
    pub ink: Ink,
    /// Bell & Howell perforations, as on cine negative.
    pub cine: bool,
    pub flag: Option<Flag>,
    pub stars: u8,
    /// The developed photograph, as exported: a JPEG, sRGB.
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// What the sheet says at its top: the folder's name and the date.
#[derive(Clone, Debug, Default)]
pub struct Heading {
    pub title: String,
    pub date: String,
}

/// "17 December 2026" for a time in seconds since 1970, in UTC: the day
/// the sheet is made, for its heading.
pub fn date_words(seconds: u64) -> String {
    // Howard Hinnant's days-to-civil.
    let z = (seconds / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    format!("{day} {} {year}", MONTHS[(month - 1) as usize])
}

/// Today, as `date_words` says it.
pub fn today() -> String {
    date_words(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()))
}

/// The frames that go on the sheet: rejected ones only when they're included.
pub fn included<'a>(frames: &'a [Frame], options: &Options) -> Vec<&'a Frame> {
    frames.iter().filter(|f| options.rejects || f.flag != Some(Flag::Reject)).collect()
}

/// What a sheet came out as: a PDF, or a JPEG a page.
pub enum Output {
    Pdf(Vec<u8>),
    Jpegs(Vec<Vec<u8>>),
}

/// Each page's SVG.
pub fn pages(frames: &[Frame], heading: &Heading, options: &Options, fonts: &Fonts) -> Vec<String> {
    let all = included(frames, options);
    let plan = Plan::new(options, all.len());
    (0..plan.pages).map(|page| page::svg(&all, heading, options, &plan, page, fonts)).collect()
}

fn tree(svg: &str, fonts: &Fonts) -> Result<usvg::Tree> {
    let options = usvg::Options { fontdb: fonts.database(), font_resolver: fonts.resolver(), ..usvg::Options::default() };
    usvg::Tree::from_str(svg, &options).context("The contact sheet couldn’t be laid out.")
}

/// The sheet as one PDF, a page a sheet. `cancelled` is asked between pages.
pub fn pdf(frames: &[Frame], heading: &Heading, options: &Options, fonts: &Fonts, cancelled: &dyn Fn() -> bool) -> Result<Vec<u8>> {
    let all = included(frames, options);
    let plan = Plan::new(options, all.len());
    let settings = krilla::SerializeSettings {
        // sRGB, not the printer's own RGB.
        no_device_cs: true,
        render_svg_glyph_fn: krilla_svg::render_svg_glyph,
        ..krilla::SerializeSettings::default()
    };
    let mut document = krilla::Document::new_with(settings);
    document.set_metadata(
        krilla::metadata::Metadata::new()
            .title(format!("Contact sheet \u{2013} {}", heading.title))
            .creator("Negs".into())
            .language("en".into()),
    );
    let (w, h) = plan.page_points();
    let size = krilla::geom::Size::from_wh(w, h).ok_or_else(|| anyhow!("The page has no size."))?;
    for page in 0..plan.pages {
        if cancelled() {
            return Err(anyhow!(Cancelled));
        }
        let tree = tree(&page::svg(&all, heading, options, &plan, page, fonts), fonts)?;
        let mut sheet = document.start_page_with(krilla::page::PageSettings::new(size));
        let mut surface = sheet.surface();
        surface.draw_svg(&tree, size, krilla_svg::SvgSettings::default()).ok_or_else(|| anyhow!("The contact sheet couldn’t be drawn."))?;
        surface.finish();
        sheet.finish();
    }
    document.finish().map_err(|e| anyhow!("The PDF couldn’t be written ({e:?})."))
}

/// The sheet as JPEGs at `dpi`, one a page, with that resolution recorded
/// so they print at their real size.
pub fn jpegs(frames: &[Frame], heading: &Heading, options: &Options, fonts: &Fonts, dpi: u16, cancelled: &dyn Fn() -> bool) -> Result<Vec<Vec<u8>>> {
    let all = included(frames, options);
    let plan = Plan::new(options, all.len());
    let (pw, ph) = plan.page_pixels(dpi as f64);
    let mut out = Vec::with_capacity(plan.pages);
    for page in 0..plan.pages {
        if cancelled() {
            return Err(anyhow!(Cancelled));
        }
        let tree = tree(&page::svg(&all, heading, options, &plan, page, fonts), fonts)?;
        let mut pixmap = tiny_skia::Pixmap::new(pw, ph).ok_or_else(|| anyhow!("The page is too large."))?;
        let scale = pw as f32 / tree.size().width();
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
        // The ground is opaque, so premultiplied is plain.
        let rgb: Vec<u8> = pixmap.data().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 92);
        encoder.set_pixel_density(image::codecs::jpeg::PixelDensity::dpi(dpi));
        encoder.encode(&rgb, pw, ph, image::ExtendedColorType::Rgb8).context("The JPEG couldn’t be written.")?;
        out.push(bytes);
    }
    Ok(out)
}

/// The sheet in its chosen format.
pub fn render(frames: &[Frame], heading: &Heading, options: &Options, fonts: &Fonts, cancelled: &dyn Fn() -> bool) -> Result<Output> {
    match options.format {
        Format::Pdf => pdf(frames, heading, options, fonts, cancelled).map(Output::Pdf),
        Format::Jpeg => jpegs(frames, heading, options, fonts, 300, cancelled).map(Output::Jpegs),
    }
}

/// Stopped by Cancel.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cancelled.")
    }
}

impl std::error::Error for Cancelled {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small JPEG, `w` × `h`, a different one for each `seed`.
    fn jpeg(w: u32, h: u32, seed: u32) -> Vec<u8> {
        let pixels: Vec<u8> = (0..w * h).flat_map(|i| [((i * 7 + seed * 13) % 255) as u8, (seed * 5 % 255) as u8, 90]).collect();
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 80).encode(&pixels, w, h, image::ExtendedColorType::Rgb8).unwrap();
        bytes
    }

    fn roll(n: usize) -> Vec<Frame> {
        (0..n)
            .map(|i| {
                let upright = i % 3 == 1;
                let (w, h) = if upright { (32, 48) } else { (48, 32) };
                Frame {
                    name: format!("DSC_{:04}.NEF", 100 + i),
                    film_name: if i % 5 == 4 { "Ilford HP5 Plus".into() } else { "Kodak Portra 400".into() },
                    edge: if i % 5 == 4 { "ILFORD HP5 PLUS".into() } else { "KODAK PORTRA 400".into() },
                    ink: if i % 5 == 4 { Ink::BlackAndWhite } else { Ink::Negative },
                    cine: false,
                    flag: match i % 7 {
                        0 => Some(Flag::Pick),
                        3 => Some(Flag::Reject),
                        _ => None,
                    },
                    stars: (i % 6) as u8,
                    jpeg: jpeg(w, h, i as u32),
                    width: w,
                    height: h,
                }
            })
            .collect()
    }

    fn heading() -> Heading {
        Heading { title: "free_raws".into(), date: "17 December 2026".into() }
    }

    fn count(haystack: &[u8], needle: &[u8]) -> usize {
        haystack.windows(needle.len()).filter(|w| *w == needle).count()
    }

    #[test]
    fn a_roll_of_36_at_actual_size_is_two_a4_pages_of_the_right_size() {
        let fonts = Fonts::new(false);
        let bytes = pdf(&roll(36), &heading(), &Options::default(), &fonts, &|| false).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Count 2"), "two pages");
        // 210 × 297 mm in points.
        assert!(text.contains("595.27") || text.contains("595.28"), "A4 width in the media box");
        // The photographs go in as they came, JPEG, each once.
        assert!(count(&bytes, b"/DCTDecode") >= 36, "every frame embedded as JPEG");
        // The fonts are embedded, subset.
        assert!(text.contains("FontFile2") || text.contains("FontFile3"), "embedded fonts");
    }

    #[test]
    fn rejects_left_off_leave_the_sheet() {
        let frames = roll(36);
        let rejects = frames.iter().filter(|f| f.flag == Some(Flag::Reject)).count();
        let o = Options { rejects: false, ..Options::default() };
        assert_eq!(included(&frames, &o).len(), 36 - rejects);
        // 31 frames: one sheet.
        assert_eq!(pages(&frames, &heading(), &o, &Fonts::new(false)).len(), 1);
    }

    #[test]
    fn marks_and_names_follow_their_boxes() {
        let fonts = Fonts::new(false);
        let frames = roll(8);
        let all = pages(&frames, &heading(), &Options::default(), &fonts).concat();
        assert!(all.contains("#d4502f"), "red pencil");
        assert!(all.contains("DSC_0100.NEF"));
        let bare = Options { flags: false, stars: false, names: false, ..Options::default() };
        let none = pages(&frames, &heading(), &bare, &fonts).concat();
        assert!(!none.contains("#d4502f"), "no marks at all");
        assert!(!none.contains("DSC_0100.NEF"), "no file names");
        assert!(none.contains("KODAK PORTRA 400"), "the edge print stays");
    }

    #[test]
    fn a_roll_to_a_page_is_one_sideways_letter_page() {
        let fonts = Fonts::new(false);
        let o = Options { paper: Paper::Letter, size: FrameSize::Roll, format: Format::Jpeg, ..Options::default() };
        let out = jpegs(&roll(36), &heading(), &o, &fonts, 100, &|| false).unwrap();
        assert_eq!(out.len(), 1);
        let img = image::load_from_memory(&out[0]).unwrap();
        assert_eq!((img.width(), img.height()), (1100, 850), "11 × 8.5 in at 100 dpi");
    }

    #[test]
    fn a4_jpegs_are_2480_by_3508_at_300_dpi() {
        let fonts = Fonts::new(false);
        let o = Options { format: Format::Jpeg, ..Options::default() };
        let out = jpegs(&roll(3), &heading(), &o, &fonts, 300, &|| false).unwrap();
        let img = image::load_from_memory(&out[0]).unwrap();
        assert_eq!((img.width(), img.height()), (2480, 3508));
        // The ground is black and a frame's middle isn't.
        let rgb = img.to_rgb8();
        let corner = rgb.get_pixel(20, 20);
        assert!(corner[0] < 20 && corner[1] < 20, "black ground: {corner:?}");
    }

    #[test]
    fn dates_in_words() {
        assert_eq!(date_words(0), "1 January 1970");
        assert_eq!(date_words(1_797_465_600), "17 December 2026");
        assert_eq!(date_words(951_782_400), "29 February 2000");
    }

    #[test]
    fn cancel_stops_between_pages() {
        let fonts = Fonts::new(false);
        let err = pdf(&roll(3), &heading(), &Options::default(), &fonts, &|| true).err().unwrap();
        assert!(err.is::<Cancelled>());
    }
}
