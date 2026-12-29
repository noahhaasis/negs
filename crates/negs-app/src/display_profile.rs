//! Which colour profile the canvas converts to: Settings › Look › Viewer ›
//! Display profile, the same on the Mac, Windows and Linux. Automatic asks
//! the platform (ColorSync, `GetICMProfileW`, the X server and colord, a
//! Wayland compositor's `wp_color_management_v1`); sRGB converts nothing; a chosen `.icc`/`.icm` file overrides both. Each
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
    /// A Wayland compositor, through `wp_color_management_v1`.
    Compositor,
}

impl Source {
    fn phrase(self) -> &'static str {
        crate::i18n::tr_static(match self {
            Source::MacOs => "from macOS",
            Source::Windows => "from Windows",
            Source::XrandrOutput => "from XRandR",
            Source::XRoot => "from the X root window",
            Source::Colord => "from colord",
            Source::Compositor => "from the compositor",
        })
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
    /// The Wayland compositor's preferred image description for the window.
    Compositor(Preferred),
    /// macOS: GPUI's `CAMetalLayer` is tagged Display P3, so the canvas always
    /// converts to Display P3 and macOS converts once to the physical display
    /// (named here for the status line, if known).
    MacOs(Option<String>),
}

/// What happens to the canvas after Negs has converted it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Downstream {
    /// Nothing: Windows, X11, and a Wayland compositor that says
    /// the display is sRGB.
    Nothing,
    /// The compositor may convert again: XWayland, or Wayland without
    /// `wp_color_management_v1`.
    MayConvert,
    /// The OS/compositor converts the window to the display (macOS Core
    /// Animation, or a Wayland compositor whose display isn't sRGB).
    Converts,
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

/// Under a chosen file where the compositor says it converts.
pub const COMPOSITOR_CONVERTS_NOTE: &str = "The compositor converts the window for this display too, so the photograph is corrected twice; Automatic leaves it to the compositor.";

/// `downstream`: what the compositor does with the canvas afterwards (a
/// chosen file gets the note where it may convert again). `automatic` is
/// asked only when the choice needs it.
pub fn resolve(choice: &Choice, downstream: Downstream, automatic: impl FnOnce() -> Automatic) -> Resolved {
    match choice {
        Choice::Srgb => Resolved { transform: None, line: crate::i18n::tr("sRGB: the canvas isn’t converted").into_owned(), note: None },
        Choice::File(path) => match std::fs::read(path) {
            Ok(bytes) => {
                let name = file_name(path);
                let (transform, line) = describe(&bytes, path, &crate::i18n::trf("from {name}", &[("name", &name)]));
                let note = match downstream {
                    Downstream::Nothing => None,
                    Downstream::MayConvert => Some(crate::i18n::tr_static(DOUBLE_CORRECTION_NOTE)),
                    Downstream::Converts => Some(crate::i18n::tr_static(COMPOSITOR_CONVERTS_NOTE)),
                };
                Resolved { transform, line, note }
            }
            Err(_) => {
                let fallback = resolve_automatic(automatic());
                let name = file_name(path);
                Resolved {
                    line: crate::i18n::trf("{name} is gone, so Automatic: {fallback}", &[("name", &name), ("fallback", &fallback.line)]),
                    ..fallback
                }
            }
        },
        Choice::Automatic => resolve_automatic(automatic()),
    }
}

fn resolve_automatic(automatic: Automatic) -> Resolved {
    let (transform, line) = match automatic {
        Automatic::Found(found) => describe(&found.bytes, &found.path, found.source.phrase()),
        Automatic::Nothing => (None, crate::i18n::tr("sRGB: no display profile found").into_owned()),
        Automatic::Desktop(Desktop::Wayland) => (None, crate::i18n::tr("sRGB: on Wayland the monitor’s profile is the desktop’s to apply").into_owned()),
        Automatic::Desktop(Desktop::XWayland) => (None, crate::i18n::tr("sRGB: under XWayland the monitor’s profile is the desktop’s to apply").into_owned()),
        Automatic::Compositor(preferred) => (None, describe_preferred(&preferred)),
        Automatic::MacOs(display) => {
            let line = match display.filter(|n| !n.is_empty()) {
                Some(name) => format!("Display P3, which macOS converts to {name}"),
                None => "Display P3, which macOS converts for this display".into(),
            };
            (Some(icc::display_p3_transform()), line)
        }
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

// MARK: Wayland

/// A tone curve as `wp_color_management_v1` names it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WaylandTf {
    /// The sRGB piecewise curve (`compound_power_2_4`, the older `srgb`
    /// and `ext_srgb`).
    Srgb,
    /// A pure power: `gamma22`, `gamma28`, `bt1886` (2.4) or `tf_power`.
    Power(f64),
    /// PQ or HLG: the output is in HDR mode.
    Hdr,
    /// One Negs doesn't convert to (linear, log, ST 240, ST 428, xvYCC).
    Other,
}

/// The compositor's preferred image description for the window: what it
/// says the display is.
#[derive(Clone, Debug, PartialEq)]
pub enum Preferred {
    Icc(Vec<u8>),
    /// Red, green, blue and white as CIE 1931 xy, and the tone curve.
    Parametric { primaries: [[f64; 2]; 4], tf: WaylandTf },
}

/// The protocol's named primaries (red, green, blue, white; CIE 1931 xy),
/// by the names the line uses.
pub const NAMED_PRIMARIES: [(&str, [[f64; 2]; 4]); 9] = [
    ("sRGB", [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06], [0.3127, 0.3290]]),
    ("Display P3", [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], [0.3127, 0.3290]]),
    ("DCI-P3", [[0.680, 0.320], [0.265, 0.690], [0.150, 0.060], [0.314, 0.351]]),
    ("Adobe RGB", [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06], [0.3127, 0.3290]]),
    ("BT.2020", [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046], [0.3127, 0.3290]]),
    ("PAL", [[0.64, 0.33], [0.29, 0.60], [0.15, 0.06], [0.3127, 0.3290]]),
    ("NTSC", [[0.67, 0.33], [0.21, 0.71], [0.14, 0.08], [0.310, 0.316]]),
    ("Generic film", [[0.681, 0.319], [0.243, 0.692], [0.145, 0.049], [0.310, 0.316]]),
    ("CIE XYZ", [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0], [1.0 / 3.0, 1.0 / 3.0]]),
];

fn primaries_name(primaries: &[[f64; 2]; 4]) -> Option<&'static str> {
    NAMED_PRIMARIES.iter().find(|(_, named)| {
        named.iter().zip(primaries).all(|(a, b)| (a[0] - b[0]).abs() < 1.5e-3 && (a[1] - b[1]).abs() < 1.5e-3)
    }).map(|(name, _)| *name)
}

/// sRGB primaries with the sRGB curve or gamma 2.2 (the sRGB standard's own
/// reference display): compositors report either for the same monitor.
/// Compared after adaptation: Hyprland reports a monitor ICC's primaries
/// with its D50 white.
fn is_srgb(preferred: &Preferred) -> bool {
    match preferred {
        Preferred::Icc(bytes) => icc::parse(bytes).is_some_and(|p| p.transform(Path::new("compositor")).is_none()),
        Preferred::Parametric { primaries, tf } => {
            let srgb_curve = match tf {
                WaylandTf::Srgb => true,
                WaylandTf::Power(gamma) => (gamma - 2.2).abs() < 0.01,
                _ => false,
            };
            srgb_curve && icc::MatrixProfile::from_primaries(*primaries, icc::Curve::Gamma(1.0)).is_some_and(|p| p.has_srgb_primaries())
        }
    }
}

/// What the compositor does with the sRGB canvas: nothing on an sRGB
/// display, otherwise it converts (so a chosen file is applied twice).
pub fn downstream_of(preferred: &Preferred) -> Downstream {
    if is_srgb(preferred) { Downstream::Nothing } else { Downstream::Converts }
}

/// The line for what the compositor says the display is. The canvas stays
/// sRGB there: GPUI's Vulkan driver tags the window sRGB itself (the
/// surface takes one tag), and the compositor converts it to the display.
fn describe_preferred(preferred: &Preferred) -> String {
    if is_srgb(preferred) {
        return "sRGB: the compositor reports an sRGB display".into();
    }
    let display = match preferred {
        Preferred::Icc(bytes) => icc::profile_name(bytes).unwrap_or_else(|| "the display’s profile".into()),
        Preferred::Parametric { tf: WaylandTf::Hdr, .. } => return "sRGB: the display is in HDR mode, and the compositor maps the canvas to it".into(),
        Preferred::Parametric { tf: WaylandTf::Other, .. } => "the display".into(),
        Preferred::Parametric { primaries, tf } => {
            let curve = match tf {
                WaylandTf::Power(g) => format!("gamma {}", format!("{g:.2}").trim_end_matches('0').trim_end_matches('.')),
                _ => "the sRGB curve".into(),
            };
            format!("{} with {curve}", primaries_name(primaries).unwrap_or("custom primaries"))
        }
    };
    format!("sRGB, which the compositor converts to {display}")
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
        let r = resolve(&Choice::Automatic, Downstream::Nothing, || found("wide-gamma22.icc", Source::Colord));
        assert!(r.transform.is_some());
        assert_eq!(r.line, "Negs Test Wide, from colord");
        assert_eq!(r.note, None);
        let r = resolve(&Choice::Automatic, Downstream::Nothing, || found("wide-gamma22.icc", Source::MacOs));
        assert_eq!(r.line, "Negs Test Wide, from macOS");
        let r = resolve(&Choice::Automatic, Downstream::Nothing, || Automatic::Nothing);
        assert!(r.transform.is_none());
        assert_eq!(r.line, "sRGB: no display profile found");
    }

    #[test]
    fn lut_only_profiles_show_srgb_and_say_so() {
        let r = resolve(&Choice::Automatic, Downstream::Nothing, || found("lut-only.icc", Source::XrandrOutput));
        assert!(r.transform.is_none());
        assert_eq!(r.line, "Negs Test LUT: a LUT-only profile, so the canvas shows sRGB");
        let r = resolve(&Choice::File(testdata("lut-only.icc")), Downstream::Nothing, || unreachable!());
        assert!(r.transform.is_none());
        assert_eq!(r.line, "Negs Test LUT: a LUT-only profile, so the canvas shows sRGB");
        let r = resolve(&Choice::File(testdata("make_profiles.py")), Downstream::Nothing, || unreachable!());
        assert!(r.transform.is_none());
        assert_eq!(r.line, "make_profiles: not an RGB display profile, so the canvas shows sRGB");
    }

    #[test]
    fn wayland_gives_srgb_unless_a_file_is_chosen() {
        let r = resolve(&Choice::Automatic, Downstream::MayConvert, || Automatic::Desktop(Desktop::Wayland));
        assert!(r.transform.is_none());
        assert_eq!(r.line, "sRGB: on Wayland the monitor’s profile is the desktop’s to apply");
        assert_eq!(r.note, None);
        let r = resolve(&Choice::File(testdata("wide-gamma22.icc")), Downstream::MayConvert, || unreachable!());
        assert!(r.transform.is_some());
        assert_eq!(r.line, "Negs Test Wide, from wide-gamma22.icc");
        assert_eq!(r.note, Some(DOUBLE_CORRECTION_NOTE));
        // Elsewhere a chosen file has no note.
        assert_eq!(resolve(&Choice::File(testdata("wide-gamma22.icc")), Downstream::Nothing, || unreachable!()).note, None);
    }

    /// What Hyprland 0.57.2 reported for an output given `icc =
    /// wide-gamma22.icc` (2026-12-16): the profile's D50 colorants as xy.
    const HYPRLAND_WIDE: [[f64; 2]; 4] =
        [[0.708493, 0.293545], [0.190203, 0.775372], [0.129246, 0.047141], [0.345703, 0.358538]];

    fn compositor(primaries: [[f64; 2]; 4], tf: WaylandTf) -> Preferred {
        Preferred::Parametric { primaries, tf }
    }

    #[test]
    fn the_compositor_converts_the_srgb_canvas_and_says_to_what() {
        let wide = compositor(HYPRLAND_WIDE, WaylandTf::Power(2.2));
        assert_eq!(downstream_of(&wide), Downstream::Converts);
        let r = resolve(&Choice::Automatic, Downstream::Converts, || Automatic::Compositor(wide));
        assert!(r.transform.is_none());
        assert_eq!(r.line, "sRGB, which the compositor converts to custom primaries with gamma 2.2");
        assert_eq!(r.note, None);
        let p3 = compositor(NAMED_PRIMARIES[1].1, WaylandTf::Srgb);
        let r = resolve(&Choice::Automatic, Downstream::Converts, || Automatic::Compositor(p3));
        assert_eq!(r.line, "sRGB, which the compositor converts to Display P3 with the sRGB curve");
        let hdr = compositor(NAMED_PRIMARIES[4].1, WaylandTf::Hdr);
        let r = resolve(&Choice::Automatic, Downstream::Converts, || Automatic::Compositor(hdr));
        assert_eq!(r.line, "sRGB: the display is in HDR mode, and the compositor maps the canvas to it");
    }

    #[test]
    fn primaries_rebuild_the_profile_the_compositor_read() {
        let from_file = icc::parse(&std::fs::read(testdata("wide-gamma22.icc")).unwrap()).unwrap();
        let rebuilt = icc::MatrixProfile::from_primaries(HYPRLAND_WIDE, icc::Curve::Gamma(2.2)).unwrap();
        for i in 0..3 {
            for j in 0..3 {
                assert!((rebuilt.colorants[i][j] - from_file.colorants[i][j]).abs() < 1e-4, "{:?} vs {:?}", rebuilt.colorants, from_file.colorants);
            }
        }
    }

    #[test]
    fn an_srgb_display_from_the_compositor_converts_nothing() {
        let srgb = NAMED_PRIMARIES[0].1;
        for tf in [WaylandTf::Srgb, WaylandTf::Power(2.2)] {
            assert_eq!(downstream_of(&compositor(srgb, tf)), Downstream::Nothing);
            let r = resolve(&Choice::Automatic, Downstream::Nothing, || Automatic::Compositor(compositor(srgb, tf)));
            assert!(r.transform.is_none());
            assert_eq!(r.line, "sRGB: the compositor reports an sRGB display");
        }
        // A monitor ICC that is sRGB, as Hyprland reports it: D50-adapted.
        let srgb_d50 = [[0.648431, 0.330856], [0.321152, 0.597871], [0.155886, 0.066044], [0.345703, 0.358538]];
        assert_eq!(downstream_of(&compositor(srgb_d50, WaylandTf::Power(2.2))), Downstream::Nothing);
        // sRGB primaries with another curve are another display.
        assert_eq!(downstream_of(&compositor(srgb, WaylandTf::Power(2.4))), Downstream::Converts);
        let wide_icc = Preferred::Icc(std::fs::read(testdata("wide-gamma22.icc")).unwrap());
        assert_eq!(downstream_of(&wide_icc), Downstream::Converts);
    }

    #[test]
    fn a_chosen_file_is_noted_only_where_the_compositor_converts() {
        let file = Choice::File(testdata("wide-gamma22.icc"));
        assert_eq!(resolve(&file, Downstream::Nothing, || unreachable!()).note, None);
        assert_eq!(resolve(&file, Downstream::MayConvert, || unreachable!()).note, Some(DOUBLE_CORRECTION_NOTE));
        let r = resolve(&file, Downstream::Converts, || unreachable!());
        assert!(r.transform.is_some());
        assert_eq!(r.note, Some(COMPOSITOR_CONVERTS_NOTE));
    }

    #[test]
    fn srgb_never_asks_the_platform() {
        let r = resolve(&Choice::Srgb, Downstream::MayConvert, || unreachable!());
        assert!(r.transform.is_none());
        assert_eq!(r.line, "sRGB: the canvas isn’t converted");
    }

    #[test]
    fn a_missing_file_falls_back_to_automatic() {
        let r = resolve(&Choice::File("/nowhere/Gone.icc".into()), Downstream::Nothing, || found("wide-gamma22.icc", Source::Windows));
        assert!(r.transform.is_some());
        assert_eq!(r.line, "Gone.icc is gone, so Automatic: Negs Test Wide, from Windows");
        let r = resolve(&Choice::File("/nowhere/Gone.icc".into()), Downstream::MayConvert, || Automatic::Desktop(Desktop::Wayland));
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
        let r = resolve(&Choice::Automatic, Downstream::Nothing, || x11_automatic(|| None, || Some(wide.clone()), || None, "DP-1"));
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

    #[test]
    fn macos_uses_display_p3_and_names_the_monitor() {
        let r = resolve(&Choice::Automatic, Downstream::Converts, || Automatic::MacOs(Some("Color LCD".into())));
        assert!(r.transform.as_ref().is_some_and(|t| t.same_mapping(&icc::display_p3_transform())));
        assert_eq!(r.line, "Display P3, which macOS converts to Color LCD");
        assert_eq!(r.note, None);

        let r = resolve(&Choice::Automatic, Downstream::Converts, || Automatic::MacOs(None));
        assert!(r.transform.is_some());
        assert_eq!(r.line, "Display P3, which macOS converts for this display");
    }
}
