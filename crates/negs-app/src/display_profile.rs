//! Which colour profile the canvas converts to: Settings › Look › Viewer ›
//! Display profile, the same on the Mac, Windows and Linux. Automatic asks
//! the platform (ColorSync, `GetICMProfileW`, the X server and colord);
//! sRGB converts nothing; a chosen `.icc`/`.icm` file overrides both. Each
//! answer comes with a line saying what the canvas uses and where it came
//! from. Only the screen: exports never use it. Calibration curves (`vcgt`)
//! stay with whatever loads them.

use std::path::{Path, PathBuf};

use crate::icc;

/// The setting, as stored in `Prefs::display_profile`: `""` Automatic,
/// `"srgb"`, or the chosen file's absolute path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Automatic,
    Srgb,
    File(PathBuf),
}

pub const SRGB_KEY: &str = "srgb";

impl Choice {
    pub fn from_pref(value: &str) -> Self {
        match value {
            "" => Choice::Automatic,
            SRGB_KEY => Choice::Srgb,
            path => Choice::File(PathBuf::from(path)),
        }
    }

    pub fn pref(&self) -> String {
        match self {
            Choice::Automatic => String::new(),
            Choice::Srgb => SRGB_KEY.to_string(),
            Choice::File(path) => path.to_string_lossy().into_owned(),
        }
    }
}

/// Where Automatic found a profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    MacOs,
    Windows,
    /// The XRandR output property `_ICC_PROFILE`.
    XrandrOutput,
    /// The root window's `_ICC_PROFILE` / `_ICC_PROFILE_n`.
    XRoot,
    Colord,
}

impl Source {
    fn phrase(self) -> &'static str {
        match self {
            Source::MacOs => "from macOS",
            Source::Windows => "from Windows",
            Source::XrandrOutput => "from XRandR",
            Source::XRoot => "from the X root window",
            Source::Colord => "from colord",
        }
    }
}

/// A profile Automatic found: its bytes, its file (or a name standing in
/// for one), and where from.
#[derive(Clone, Debug)]
pub struct Found {
    pub bytes: Vec<u8>,
    pub path: PathBuf,
    pub source: Source,
}

/// Why Automatic leaves the canvas in sRGB although the monitor may have a
/// profile: the desktop converts the window itself, so converting here too
/// would correct the photograph twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Desktop {
    Wayland,
    XWayland,
}

/// What the platform answered for Automatic.
#[derive(Clone, Debug)]
pub enum Automatic {
    Found(Found),
    Nothing,
    Desktop(Desktop),
}

/// The answer: the canvas' transform (`None` = sRGB), the line under the
/// setting, and a warning under that when there is one.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub transform: Option<icc::Transform>,
    pub line: String,
    pub note: Option<&'static str>,
}

/// Under a chosen file where the desktop may also convert.
pub const DOUBLE_CORRECTION_NOTE: &str = "The desktop may apply its own profile too; turn that off, or the photograph is corrected twice.";

/// `desktop_converts`: the window is on Wayland or XWayland, where the
/// compositor may apply the monitor's profile itself (a chosen file then
/// gets the note). `automatic` is asked only when the choice needs it.
pub fn resolve(choice: &Choice, desktop_converts: bool, automatic: impl FnOnce() -> Automatic) -> Resolved {
    match choice {
        Choice::Srgb => Resolved { transform: None, line: "sRGB: the canvas isn’t converted".into(), note: None },
        Choice::File(path) => match std::fs::read(path) {
            Ok(bytes) => {
                let (transform, line) = describe(&bytes, path, &format!("from {}", file_name(path)));
                Resolved { transform, line, note: desktop_converts.then_some(DOUBLE_CORRECTION_NOTE) }
            }
            Err(_) => {
                let fallback = resolve_automatic(automatic());
                Resolved { line: format!("{} is gone, so Automatic: {}", file_name(path), fallback.line), ..fallback }
            }
        },
        Choice::Automatic => resolve_automatic(automatic()),
    }
}

fn resolve_automatic(automatic: Automatic) -> Resolved {
    let (transform, line) = match automatic {
        Automatic::Found(found) => describe(&found.bytes, &found.path, found.source.phrase()),
        Automatic::Nothing => (None, "sRGB: no display profile found".into()),
        Automatic::Desktop(Desktop::Wayland) => (None, "sRGB: on Wayland the monitor’s profile is the desktop’s to apply".into()),
        Automatic::Desktop(Desktop::XWayland) => (None, "sRGB: under XWayland the monitor’s profile is the desktop’s to apply".into()),
    };
    Resolved { transform, line, note: None }
}

/// The transform for a profile and the line naming it: "Dell P3424WEB, from
/// colord", or why the canvas shows sRGB instead.
fn describe(bytes: &[u8], path: &Path, from: &str) -> (Option<icc::Transform>, String) {
    let name = icc::profile_name(bytes).unwrap_or_else(|| {
        path.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("ICC").to_string()
    });
    match icc::parse(bytes) {
        // A profile that is sRGB already gives no transform, rightly.
        Some(profile) => (profile.transform(path), format!("{name}, {from}")),
        None if is_rgb_display_profile(bytes) => (None, format!("{name}: a LUT-only profile, so the canvas shows sRGB")),
        None => (None, format!("{name}: not an RGB display profile, so the canvas shows sRGB")),
    }
}

/// An ICC profile (`acsp`) of RGB colour space, so `parse` failing means it
/// has no matrix and curves: a LUT-only profile.
fn is_rgb_display_profile(bytes: &[u8]) -> bool {
    bytes.get(36..40) == Some(b"acsp") && bytes.get(16..20) == Some(b"RGB ")
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

// MARK: X11

/// The X11 lookup order ("ICC Profiles in X" 0.4, then colord): the
/// output's property, then the root window's, then colord's profile for
/// the output. The first that has a profile wins.
pub fn x11_automatic(
    output_property: impl FnOnce() -> Option<Vec<u8>>,
    root_property: impl FnOnce() -> Option<Vec<u8>>,
    colord: impl FnOnce() -> Option<PathBuf>,
    output_name: &str,
) -> Automatic {
    let stand_in = |kind: &str| PathBuf::from(format!("{output_name} ({kind})"));
    if let Some(bytes) = output_property().filter(|b| !b.is_empty()) {
        return Automatic::Found(Found { bytes, path: stand_in("XRandR"), source: Source::XrandrOutput });
    }
    if let Some(bytes) = root_property().filter(|b| !b.is_empty()) {
        return Automatic::Found(Found { bytes, path: stand_in("X root"), source: Source::XRoot });
    }
    if let Some(path) = colord() {
        if let Ok(bytes) = std::fs::read(&path) {
            if !bytes.is_empty() {
                return Automatic::Found(Found { bytes, path, source: Source::Colord });
            }
        }
    }
    Automatic::Nothing
}

/// The root window atom for Xinerama screen `n`: `_ICC_PROFILE` for the
/// first, `_ICC_PROFILE_n` for the others.
pub fn x11_root_atom_name(xinerama_index: usize) -> String {
    if xinerama_index == 0 { "_ICC_PROFILE".into() } else { format!("_ICC_PROFILE_{xinerama_index}") }
}

/// A rectangle on the X screen, in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl ScreenRect {
    fn contains(&self, (x, y): (i32, i32)) -> bool {
        x >= self.x && y >= self.y && i64::from(x) < i64::from(self.x) + i64::from(self.width) && i64::from(y) < i64::from(self.y) + i64::from(self.height)
    }

    fn distance_squared(&self, (x, y): (i32, i32)) -> i64 {
        let gap = |v: i32, start: i32, len: u32| {
            let (v, start, end) = (i64::from(v), i64::from(start), i64::from(start) + i64::from(len));
            if v < start { start - v } else if v >= end { v - end + 1 } else { 0 }
        };
        let (dx, dy) = (gap(x, self.x, self.width), gap(y, self.y, self.height));
        dx * dx + dy * dy
    }
}

/// The rectangle under `point` (the window's centre), else the nearest:
/// a window centred off every screen still belongs to one.
pub fn rect_at(rects: &[ScreenRect], point: (i32, i32)) -> Option<usize> {
    rects.iter().position(|r| r.contains(point)).or_else(|| {
        rects.iter().enumerate().filter(|(_, r)| r.width > 0 && r.height > 0).min_by_key(|(_, r)| r.distance_squared(point)).map(|(i, _)| i)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn testdata(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/icc").join(name)
    }

    fn found(name: &str, source: Source) -> Automatic {
        let path = testdata(name);
        Automatic::Found(Found { bytes: std::fs::read(&path).unwrap(), path, source })
    }

    #[test]
    fn choices_round_trip_through_prefs() {
        for choice in [Choice::Automatic, Choice::Srgb, Choice::File("/home/a/Dell.icc".into())] {
            assert_eq!(Choice::from_pref(&choice.pref()), choice);
        }
        assert_eq!(Choice::from_pref(""), Choice::Automatic);
    }

    #[test]
    fn test_profiles_parse_as_intended() {
        let wide = std::fs::read(testdata("wide-gamma22.icc")).unwrap();
        assert_eq!(icc::profile_name(&wide).as_deref(), Some("Negs Test Wide"));
        let transform = icc::parse(&wide).unwrap().transform(Path::new("wide")).unwrap();
        // sRGB red is far from Rec. 2020 red: green and blue appear.
        let red = [transform.matrix[0][0], transform.matrix[1][0], transform.matrix[2][0]];
        assert!((red[0] - 0.627).abs() < 0.01 && (red[1] - 0.069).abs() < 0.01 && (red[2] - 0.016).abs() < 0.01, "{red:?}");
        let lut = std::fs::read(testdata("lut-only.icc")).unwrap();
        assert!(icc::parse(&lut).is_none() && is_rgb_display_profile(&lut));
        assert_eq!(icc::profile_name(&lut).as_deref(), Some("Negs Test LUT"));
    }

    #[test]
    fn automatic_names_the_profile_and_its_source() {
        let r = resolve(&Choice::Automatic, false, || found("wide-gamma22.icc", Source::Colord));
        assert!(r.transform.is_some());
        assert_eq!(r.line, "Negs Test Wide, from colord");
        assert_eq!(r.note, None);
        let r = resolve(&Choice::Automatic, false, || found("wide-gamma22.icc", Source::MacOs));
        assert_eq!(r.line, "Negs Test Wide, from macOS");
        let r = resolve(&Choice::Automatic, false, || Automatic::Nothing);
        assert!(r.transform.is_none());
        assert_eq!(r.line, "sRGB: no display profile found");
    }

    #[test]
    fn lut_only_profiles_show_srgb_and_say_so() {
        let r = resolve(&Choice::Automatic, false, || found("lut-only.icc", Source::XrandrOutput));
        assert!(r.transform.is_none());
        assert_eq!(r.line, "Negs Test LUT: a LUT-only profile, so the canvas shows sRGB");
        let r = resolve(&Choice::File(testdata("lut-only.icc")), false, || unreachable!());
        assert!(r.transform.is_none());
        assert_eq!(r.line, "Negs Test LUT: a LUT-only profile, so the canvas shows sRGB");
        let r = resolve(&Choice::File(testdata("make_profiles.py")), false, || unreachable!());
        assert!(r.transform.is_none());
        assert_eq!(r.line, "make_profiles: not an RGB display profile, so the canvas shows sRGB");
    }

    #[test]
    fn wayland_gives_srgb_unless_a_file_is_chosen() {
        let r = resolve(&Choice::Automatic, true, || Automatic::Desktop(Desktop::Wayland));
        assert!(r.transform.is_none());
        assert_eq!(r.line, "sRGB: on Wayland the monitor’s profile is the desktop’s to apply");
        assert_eq!(r.note, None);
        let r = resolve(&Choice::File(testdata("wide-gamma22.icc")), true, || unreachable!());
        assert!(r.transform.is_some());
        assert_eq!(r.line, "Negs Test Wide, from wide-gamma22.icc");
        assert_eq!(r.note, Some(DOUBLE_CORRECTION_NOTE));
        // Elsewhere a chosen file has no note.
        assert_eq!(resolve(&Choice::File(testdata("wide-gamma22.icc")), false, || unreachable!()).note, None);
    }

    #[test]
    fn srgb_never_asks_the_platform() {
        let r = resolve(&Choice::Srgb, true, || unreachable!());
        assert!(r.transform.is_none());
        assert_eq!(r.line, "sRGB: the canvas isn’t converted");
    }

    #[test]
    fn a_missing_file_falls_back_to_automatic() {
        let r = resolve(&Choice::File("/nowhere/Gone.icc".into()), false, || found("wide-gamma22.icc", Source::Windows));
        assert!(r.transform.is_some());
        assert_eq!(r.line, "Gone.icc is gone, so Automatic: Negs Test Wide, from Windows");
        let r = resolve(&Choice::File("/nowhere/Gone.icc".into()), true, || Automatic::Desktop(Desktop::Wayland));
        assert!(r.transform.is_none());
        assert_eq!(r.note, None);
    }

    #[test]
    fn x11_output_property_beats_root_atom_beats_colord() {
        let wide = std::fs::read(testdata("wide-gamma22.icc")).unwrap();
        let lut = std::fs::read(testdata("lut-only.icc")).unwrap();
        let source = |a: Automatic| match a {
            Automatic::Found(f) => Some((f.source, f.bytes.len(), f.path)),
            _ => None,
        };
        let all = x11_automatic(|| Some(wide.clone()), || Some(lut.clone()), || Some(testdata("lut-only.icc")), "DP-1");
        assert_eq!(source(all), Some((Source::XrandrOutput, wide.len(), "DP-1 (XRandR)".into())));
        let root = x11_automatic(|| None, || Some(lut.clone()), || panic!("colord asked"), "DP-1");
        assert_eq!(source(root), Some((Source::XRoot, lut.len(), "DP-1 (X root)".into())));
        // An empty property counts as none.
        let colord = x11_automatic(|| Some(vec![]), || None, || Some(testdata("wide-gamma22.icc")), "DP-1");
        assert_eq!(source(colord), Some((Source::Colord, wide.len(), testdata("wide-gamma22.icc"))));
        assert!(matches!(x11_automatic(|| None, || None, || Some("/nowhere.icc".into()), "DP-1"), Automatic::Nothing));
        assert!(matches!(x11_automatic(|| None, || None, || None, "DP-1"), Automatic::Nothing));
        // The root property's line names the profile and where it was.
        let r = resolve(&Choice::Automatic, false, || x11_automatic(|| None, || Some(wide.clone()), || None, "DP-1"));
        assert_eq!(r.line, "Negs Test Wide, from the X root window");
    }

    #[test]
    fn root_atoms_follow_the_xinerama_index() {
        assert_eq!(x11_root_atom_name(0), "_ICC_PROFILE");
        assert_eq!(x11_root_atom_name(2), "_ICC_PROFILE_2");
    }

    #[test]
    fn the_window_centre_picks_the_output() {
        let rects = [
            ScreenRect { x: 0, y: 0, width: 2560, height: 1440 },
            ScreenRect { x: 2560, y: 200, width: 1920, height: 1080 },
        ];
        assert_eq!(rect_at(&rects, (100, 100)), Some(0));
        assert_eq!(rect_at(&rects, (2560, 300)), Some(1));
        // Above the second screen, beside the first: the nearer one.
        assert_eq!(rect_at(&rects, (3000, 100)), Some(1));
        assert_eq!(rect_at(&rects, (-50, 2000)), Some(0));
        assert_eq!(rect_at(&[], (0, 0)), None);
    }
}
