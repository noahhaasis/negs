//! The sheet's type: Barlow Condensed for the edge print (the face
//! `film35.rs` prints with) and Newsreader for the heading, both SIL OFL
//! with their embedding flag at 0, so they can be subset into a PDF. Neither
//! has Japanese, Chinese or emoji: with the system's fonts loaded, usvg
//! falls back to one that has the character, and krilla embeds that too.

use std::sync::Arc;

use resvg::usvg::fontdb;

const BARLOW: &[u8] = include_bytes!("../../spektrafilm-io/fonts/BarlowCondensed-SemiBold.ttf");
const NEWSREADER: &[u8] = include_bytes!("../../../app/fonts/Newsreader-Negs-400.ttf");
const NEWSREADER_ITALIC: &[u8] = include_bytes!("../../../app/fonts/Newsreader-Negs-Italic-400.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Edge,
    Serif,
    Italic,
}

impl Face {
    fn data(self) -> &'static [u8] {
        match self {
            Face::Edge => BARLOW,
            Face::Serif => NEWSREADER,
            Face::Italic => NEWSREADER_ITALIC,
        }
    }
}

pub struct Fonts {
    db: Arc<fontdb::Database>,
    edge: String,
    serif: String,
    /// Where a character the bundled faces lack is looked for, in order.
    fallback: Arc<Vec<fontdb::ID>>,
}

/// Looked at first for a character the bundled faces lack: each platform's
/// faces for Japanese, Chinese and Korean, its emoji, then its symbols. Any
/// other face that has the character comes after, except two of Apple's:
/// LastResort, which has a box for every character and so would win over
/// all of them, and Apple Color Emoji, whose pictures are in a compressed
/// format (`emjc`) that only Apple's own text drawing reads: resvg and krilla
/// print an empty box. Windows's Segoe UI Emoji (COLR) and Linux's Noto
/// Color Emoji (CBDT) are formats they draw.
const PREFERRED: &[&str] = &[
    "Hiragino Sans",
    "Hiragino Kaku Gothic ProN",
    "PingFang SC",
    "Apple SD Gothic Neo",
    "Yu Gothic",
    "Microsoft YaHei",
    "Malgun Gothic",
    "Noto Sans CJK JP",
    "Noto Sans CJK SC",
    "Segoe UI Emoji",
    "Noto Color Emoji",
    "Apple Symbols",
    "Segoe UI Symbol",
    "Arial Unicode MS",
    "DejaVu Sans",
];

const UNUSABLE: [&str; 2] = ["LastResort", "Apple Color Emoji"];

fn has_char(db: &fontdb::Database, id: fontdb::ID, c: char) -> bool {
    db.with_face_data(id, |data, index| ttf_parser::Face::parse(data, index).ok().and_then(|f| f.glyph_index(c)).is_some()).unwrap_or(false)
}

fn fallback_order(db: &fontdb::Database) -> Vec<fontdb::ID> {
    let named = |face: &fontdb::FaceInfo, name: &str| face.families.iter().any(|(n, _)| n == name);
    let mut order: Vec<fontdb::ID> = Vec::new();
    for name in PREFERRED {
        // The regular face of a family before its others.
        let mut faces: Vec<&fontdb::FaceInfo> = db.faces().filter(|f| named(f, name)).collect();
        faces.sort_by_key(|f| (f.style != fontdb::Style::Normal, f.weight.0.abs_diff(400)));
        order.extend(faces.iter().map(|f| f.id));
    }
    for face in db.faces() {
        if !order.contains(&face.id) && !face.families.iter().any(|(n, _)| UNUSABLE.iter().any(|u| n.contains(u))) {
            order.push(face.id);
        }
    }
    order
}

fn family_of(db: &fontdb::Database) -> String {
    db.faces().last().and_then(|f| f.families.first()).map(|(name, _)| name.clone()).unwrap_or_default()
}

impl Fonts {
    /// The bundled faces, and with `system` the system's too, for the
    /// characters they lack (the export loads them; the tests don't).
    pub fn new(system: bool) -> Fonts {
        let mut db = fontdb::Database::new();
        if system {
            db.load_system_fonts();
        }
        db.load_font_data(BARLOW.to_vec());
        let edge = family_of(&db);
        db.load_font_data(NEWSREADER.to_vec());
        let serif = family_of(&db);
        db.load_font_data(NEWSREADER_ITALIC.to_vec());
        let fallback = Arc::new(fallback_order(&db));
        Fonts { db: Arc::new(db), edge, serif, fallback }
    }

    pub fn database(&self) -> Arc<fontdb::Database> {
        self.db.clone()
    }

    /// How usvg finds the faces: by name, and for a missing character
    /// through `PREFERRED`.
    pub fn resolver(&self) -> resvg::usvg::FontResolver<'static> {
        let order = self.fallback.clone();
        resvg::usvg::FontResolver {
            select_font: resvg::usvg::FontResolver::default_font_selector(),
            select_fallback: Box::new(move |c, exclude, db| order.iter().find(|id| !exclude.contains(id) && has_char(db, **id, c)).copied()),
        }
    }

    /// `text` without the characters no face here can draw, so a name with
    /// an emoji in it doesn't print an empty box; runs of spaces left behind
    /// become one.
    pub fn printable(&self, text: &str, face: Face) -> String {
        let parsed = ttf_parser::Face::parse(face.data(), 0).ok();
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            let drawn = c == ' '
                || parsed.as_ref().is_some_and(|f| f.glyph_index(c).is_some())
                || self.fallback.iter().any(|id| has_char(&self.db, *id, c));
            if drawn && !(c == ' ' && out.ends_with(' ')) {
                out.push(c);
            }
        }
        out.trim().to_string()
    }

    /// The family's name as it was read from the face (`Newsreader 16pt`).
    pub fn family(&self, face: Face) -> &str {
        match face {
            Face::Edge => &self.edge,
            Face::Serif | Face::Italic => &self.serif,
        }
    }

    /// The family for an SVG `font-family`, quoted: a name with a digit in
    /// it isn't a CSS identifier.
    pub fn css_family(&self, face: Face) -> String {
        format!("'{}'", self.family(face).replace(['\'', '"', '<', '>', '&'], ""))
    }

    /// The width of `text` at `size` mm with `spacing` mm between letters.
    /// A character the face lacks is guessed: full width for the wide
    /// scripts and emoji, a little over half otherwise.
    pub fn width(&self, text: &str, face: Face, size: f64, spacing: f64) -> f64 {
        let Ok(parsed) = ttf_parser::Face::parse(face.data(), 0) else { return text.chars().count() as f64 * size * 0.55 };
        let em = parsed.units_per_em() as f64;
        let advance = |c: char| parsed.glyph_index(c).and_then(|g| parsed.glyph_hor_advance(g)).map(|a| a as f64 / em);
        // A run with a character the face lacks is drawn in the fallback
        // face whole, whose Latin is wider than a condensed face's.
        let falls_back = text.chars().any(|c| advance(c).is_none());
        text.chars()
            .map(|c| {
                let own = advance(c).unwrap_or(if c as u32 >= 0x2E80 { 1.0 } else { 0.62 });
                (if falls_back { own.max(0.62) } else { own }) * size + spacing
            })
            .sum()
    }

    /// `text`, shortened in the middle to fit `room` mm: a file name keeps
    /// its extension (`Signature Edi…IMG_7837.cr2`).
    pub fn fit(&self, text: &str, face: Face, size: f64, spacing: f64, room: f64) -> String {
        if self.width(text, face, size, spacing) <= room {
            return text.to_string();
        }
        let (stem, ext) = match text.rfind('.') {
            Some(dot) if dot > 0 && text.len() - dot <= 6 => (&text[..dot], &text[dot..]),
            _ => (text, ""),
        };
        let chars: Vec<char> = stem.chars().collect();
        let mut keep = chars.len();
        while keep > 2 {
            keep -= 1;
            let head_len = (keep * 3).div_ceil(5);
            let head: String = chars[..head_len].iter().collect();
            let tail: String = chars[chars.len() - (keep - head_len)..].iter().collect();
            let candidate = format!("{head}\u{2026}{tail}{ext}");
            if self.width(&candidate, face, size, spacing) <= room {
                return candidate;
            }
        }
        format!("\u{2026}{ext}")
    }

    /// `text` broken into lines no wider than `room` mm, at spaces.
    pub fn wrap(&self, text: &str, face: Face, size: f64, room: f64) -> Vec<String> {
        let mut lines = Vec::new();
        let mut line = String::new();
        for word in text.split(' ') {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && self.width(&candidate, face, size, 0.0) > room {
                lines.push(std::mem::replace(&mut line, word.to_string()));
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_faces_load_with_their_families() {
        let fonts = Fonts::new(false);
        assert!(fonts.family(Face::Edge).starts_with("Barlow"), "{}", fonts.family(Face::Edge));
        assert!(fonts.family(Face::Serif).starts_with("Newsreader"), "{}", fonts.family(Face::Serif));
        assert_eq!(fonts.database().len(), 3);
    }

    #[test]
    fn a_long_name_loses_its_middle_and_keeps_its_extension() {
        let fonts = Fonts::new(false);
        let name = "Signature Edits Free Raw Photos - By Tawny Horton - 5E0C9510.CR2";
        let fitted = fonts.fit(name, Face::Edge, 1.5, 0.03, 18.9);
        assert!(fitted.contains('\u{2026}') && fitted.ends_with(".CR2") && fitted.starts_with("Signature"), "{fitted}");
        assert!(fonts.width(&fitted, Face::Edge, 1.5, 0.03) <= 18.9);
        assert_eq!(fonts.fit("DSC_0118.NEF", Face::Edge, 1.5, 0.03, 18.9), "DSC_0118.NEF");
    }

    #[test]
    fn wide_characters_count_wide() {
        let fonts = Fonts::new(false);
        let latin = fonts.width("abcd", Face::Edge, 1.5, 0.0);
        let kyoto = fonts.width("京都夜路", Face::Edge, 1.5, 0.0);
        assert!(kyoto > latin * 1.5, "{kyoto} vs {latin}");
        let fitted = fonts.fit("京都・夜の路地_0042_とても長い名前のファイル.ARW", Face::Edge, 1.5, 0.03, 18.9);
        assert!(fitted.ends_with(".ARW") && fonts.width(&fitted, Face::Edge, 1.5, 0.03) <= 18.9, "{fitted}");
    }

    #[test]
    fn wrapping_breaks_at_spaces() {
        let fonts = Fonts::new(false);
        let lines = fonts.wrap("18 photographs, 3 picked, 3 rejected", Face::Italic, 3.2, 40.0);
        assert!(lines.len() >= 2 && lines.iter().all(|l| fonts.width(l, Face::Italic, 3.2, 0.0) <= 40.0 || !l.contains(' ')), "{lines:?}");
    }
}
