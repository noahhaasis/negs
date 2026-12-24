//! The monitor's colour profile for the canvas (§20.2, decided: convert to
//! the monitor's ICC profile; plain sRGB when it can't be used). Matrix/TRC
//! profiles (what monitor calibration and macOS Display P3 write) become a
//! 3×3 matrix from linear sRGB to the monitor's linear RGB, and a LUT that
//! applies the inverse of its tone curves. LUT-based profiles, and profiles
//! that are sRGB anyway, give `None`.

use std::path::{Path, PathBuf};

/// Number of entries in each channel of the monitor tone-curve LUT.
pub const LUT_SIZE: usize = 4096;

/// Linear Rec. 2020 to linear sRGB (both D65), row-major, unclipped, so the
/// monitor transform still reaches colours outside sRGB.
pub const REC2020_TO_SRGB: [[f32; 3]; 3] = [
    [1.6603176, -0.5875727, -0.0729166],
    [-0.1244067, 1.1328007, -0.0083489],
    [-0.0181114, -0.1005965, 1.1187665],
];

/// Linear sRGB to linear Display P3 (both D65), row-major.
/// Row sums equal 1.0 so neutral greys stay exact.
pub const SRGB_TO_DISPLAY_P3: [[f32; 3]; 3] = [
    [0.822462, 0.177538, 0.0],
    [0.033194, 0.966806, 0.0],
    [0.017083, 0.072397, 0.910520],
];

/// Linear sRGB to PCS XYZ (D50), Bradford-adapted, as ICC profiles use it.
const SRGB_TO_D50: [[f64; 3]; 3] = [
    [0.4360747, 0.3850649, 0.1430804],
    [0.2225045, 0.7168786, 0.0606169],
    [0.0139322, 0.0971045, 0.7141733],
];

#[derive(Clone, Debug, PartialEq)]
pub enum Curve {
    Gamma(f64),
    Table(Vec<f64>),
    /// ICC parametric curve: function type and its parameters.
    Parametric(u16, Vec<f64>),
}

impl Curve {
    /// Encoded value to linear light.
    pub fn eval(&self, x: f64) -> f64 {
        let x = x.clamp(0.0, 1.0);
        match self {
            Curve::Gamma(g) => x.powf(*g),
            Curve::Table(t) => {
                if t.len() < 2 {
                    return x;
                }
                let p = x * (t.len() - 1) as f64;
                let i = (p.floor() as usize).min(t.len() - 2);
                let f = p - i as f64;
                t[i] * (1.0 - f) + t[i + 1] * f
            }
            Curve::Parametric(kind, p) => {
                let g = p[0];
                let at = |i: usize| p.get(i).copied().unwrap_or(0.0);
                let (a, b, c, d, e, f) = (at(1), at(2), at(3), at(4), at(5), at(6));
                match kind {
                    0 => x.powf(g),
                    1 => if x >= -b / a { (a * x + b).max(0.0).powf(g) } else { 0.0 },
                    2 => if x >= -b / a { (a * x + b).max(0.0).powf(g) + c } else { c },
                    3 => if x >= d { (a * x + b).max(0.0).powf(g) } else { c * x },
                    _ => if x >= d { (a * x + b).max(0.0).powf(g) + e } else { c * x + f },
                }
            }
        }
        .clamp(0.0, 1.0)
    }

    /// Linear light back to the encoded value, by bisection (the curves
    /// are monotonic).
    pub fn invert(&self, y: f64) -> f64 {
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..40 {
            let mid = (low + high) / 2.0;
            if self.eval(mid) < y { low = mid } else { high = mid }
        }
        (low + high) / 2.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MatrixProfile {
    /// Columns: the red, green and blue colorants in PCS XYZ (D50).
    pub colorants: [[f64; 3]; 3],
    pub curves: [Curve; 3],
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(d.get(at..at + 2)?.try_into().ok()?))
}
fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?))
}
fn s15(d: &[u8], at: usize) -> Option<f64> {
    Some(be32(d, at)? as i32 as f64 / 65536.0)
}

/// Parses a matrix/TRC RGB display profile.
pub fn parse(data: &[u8]) -> Option<MatrixProfile> {
    if data.get(16..20)? != b"RGB " || data.get(20..24)? != b"XYZ " {
        return None;
    }
    let count = be32(data, 128)? as usize;
    let mut tags = std::collections::HashMap::new();
    for i in 0..count.min(256) {
        let at = 132 + i * 12;
        let signature = data.get(at..at + 4)?;
        tags.insert(signature.to_vec(), (be32(data, at + 4)? as usize, be32(data, at + 8)? as usize));
    }
    let tag = |name: &[u8]| -> Option<&[u8]> {
        let (offset, size) = *tags.get(name)?;
        data.get(offset..offset + size)
    };
    let xyz = |name: &[u8]| -> Option<[f64; 3]> {
        let t = tag(name)?;
        if t.get(0..4)? != b"XYZ " {
            return None;
        }
        Some([s15(t, 8)?, s15(t, 12)?, s15(t, 16)?])
    };
    let curve = |name: &[u8]| -> Option<Curve> {
        let t = tag(name)?;
        match t.get(0..4)? {
            b"curv" => {
                let n = be32(t, 8)? as usize;
                match n {
                    0 => Some(Curve::Gamma(1.0)),
                    1 => Some(Curve::Gamma(be16(t, 12)? as f64 / 256.0)),
                    _ => Some(Curve::Table((0..n).map(|i| be16(t, 12 + 2 * i).map(|v| v as f64 / 65535.0)).collect::<Option<_>>()?)),
                }
            }
            b"para" => {
                let kind = be16(t, 8)?;
                let params = [1usize, 3, 4, 5, 7].get(kind as usize)?;
                Some(Curve::Parametric(kind, (0..*params).map(|i| s15(t, 12 + 4 * i)).collect::<Option<_>>()?))
            }
            _ => None,
        }
    };
    let (r, g, b) = (xyz(b"rXYZ")?, xyz(b"gXYZ")?, xyz(b"bXYZ")?);
    Some(MatrixProfile {
        colorants: [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]],
        curves: [curve(b"rTRC")?, curve(b"gTRC")?, curve(b"bTRC")?],
    })
}

fn invert3(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let c = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d] - m[a][d] * m[c][b];
    Some([
        [c(1, 1, 2, 2) / det, -c(0, 1, 2, 2) / det, c(0, 1, 1, 2) / det],
        [-c(1, 0, 2, 2) / det, c(0, 0, 2, 2) / det, -c(0, 0, 1, 2) / det],
        [c(1, 0, 2, 1) / det, -c(0, 0, 2, 1) / det, c(0, 0, 1, 1) / det],
    ])
}

fn multiply(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    out
}

/// ICC's D50 white, the PCS white the colorants are adapted to.
const D50: [f64; 3] = [0.9642, 1.0, 0.8249];

/// Bradford cone response, for white-point adaptation.
const BRADFORD: [[f64; 3]; 3] = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];

fn apply(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// Bradford adaptation from one white (XYZ) to another.
fn adapt(from: [f64; 3], to: [f64; 3]) -> Option<[[f64; 3]; 3]> {
    let (cone_from, cone_to) = (apply(&BRADFORD, from), apply(&BRADFORD, to));
    if cone_from.iter().any(|c| c.abs() < 1e-9) {
        return None;
    }
    let scale = std::array::from_fn(|i| std::array::from_fn(|j| if i == j { cone_to[i] / cone_from[i] } else { 0.0 }));
    Some(multiply(&invert3(&BRADFORD)?, &multiply(&scale, &BRADFORD)))
}

impl MatrixProfile {
    /// A display described by its primaries and white (CIE 1931 xy: red,
    /// green, blue, white) and one tone curve for all three channels, as a
    /// Wayland compositor describes an output. The colorants are adapted to
    /// D50 as an ICC profile's are, so white stays white.
    pub fn from_primaries(xy: [[f64; 2]; 4], curve: Curve) -> Option<MatrixProfile> {
        let xyz = |[x, y]: [f64; 2]| (y > 1e-9).then(|| [x / y, 1.0, (1.0 - x - y) / y]);
        let (r, g, b, white) = (xyz(xy[0])?, xyz(xy[1])?, xyz(xy[2])?, xyz(xy[3])?);
        let primaries = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
        let weights = apply(&invert3(&primaries)?, white);
        let to_xyz = primaries.map(|row| std::array::from_fn(|j| row[j] * weights[j]));
        Some(MatrixProfile { colorants: multiply(&adapt(white, D50)?, &to_xyz), curves: [curve.clone(), curve.clone(), curve] })
    }
}

fn srgb_decode(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// What the canvas needs: linear sRGB to monitor linear, and the LUT from
/// sRGB-encoded index to the monitor's encoding.
#[derive(Clone, Debug)]
pub struct Transform {
    pub matrix: [[f32; 3]; 3],
    pub lut: Vec<[f32; 3]>,
    pub profile: PathBuf,
}

impl Transform {
    /// True when two transforms perform the exact same colour mapping
    /// (independent of file path or profile name, so recalibrating under the
    /// same filename is detected).
    pub fn same_mapping(&self, other: &Self) -> bool {
        self.matrix == other.matrix && self.lut == other.lut
    }
}

/// True when two optional transforms perform the exact same colour mapping.
pub fn same_optional(a: Option<&Transform>, b: Option<&Transform>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.same_mapping(b),
        (None, None) => true,
        _ => false,
    }
}

/// Fixed sRGB → Display P3 transform (exact D65 matrix + sRGB transfer curve),
/// used on macOS where GPUI's `CAMetalLayer` is tagged `kCGColorSpaceDisplayP3`
/// and Core Animation performs the final conversion to the physical display.
pub fn display_p3_transform() -> Transform {
    let last = (LUT_SIZE - 1) as f32;
    let lut = (0..LUT_SIZE)
        .map(|i| {
            let v = i as f32 / last;
            [v, v, v]
        })
        .collect();
    Transform {
        matrix: SRGB_TO_DISPLAY_P3,
        lut,
        profile: PathBuf::from("Display P3"),
    }
}

impl MatrixProfile {
    /// Whether the colorants are sRGB's (after adaptation to D50).
    pub fn has_srgb_primaries(&self) -> bool {
        invert3(&self.colorants).is_some_and(|inverse| {
            let to_monitor = multiply(&inverse, &SRGB_TO_D50);
            (0..3).all(|i| (0..3).all(|j| (to_monitor[i][j] - if i == j { 1.0 } else { 0.0 }).abs() < 2e-3))
        })
    }

    pub fn transform(&self, profile: &Path) -> Option<Transform> {
        let to_monitor = multiply(&invert3(&self.colorants)?, &SRGB_TO_D50);
        // A profile that is sRGB changes nothing: skip the round trip and its rounding.
        let identity = self.has_srgb_primaries();
        let srgb_curves = self.curves.iter().all(|c| (0..=16).all(|i| {
            let x = i as f64 / 16.0;
            (c.eval(x) - srgb_decode(x)).abs() < 2e-3
        }));
        if identity && srgb_curves {
            return None;
        }
        let lut = (0..LUT_SIZE)
            .map(|i| {
                let linear = srgb_decode(i as f64 / (LUT_SIZE - 1) as f64);
                [0, 1, 2].map(|c| self.curves[c].invert(linear) as f32)
            })
            .collect();
        Some(Transform { matrix: to_monitor.map(|row| row.map(|v| v as f32)), lut, profile: profile.to_path_buf() })
    }
}

/// Extracts the human-readable profile description from an ICC `desc` tag
/// (supports ICC v2 `desc` ASCII and ICC v4 `mluc` UTF-16BE).
pub fn profile_name(data: &[u8]) -> Option<String> {
    let count = be32(data, 128)? as usize;
    for i in 0..count.min(256) {
        let at = 132 + i * 12;
        if data.get(at..at + 4)? != b"desc" {
            continue;
        }
        let offset = be32(data, at + 4)? as usize;
        let size = be32(data, at + 8)? as usize;
        let t = data.get(offset..offset + size)?;
        match t.get(0..4)? {
            b"desc" => {
                let len = be32(t, 8)? as usize;
                let raw = t.get(12..12 + len)?;
                let trimmed = raw.split(|&b| b == 0).next().unwrap_or(raw);
                let text = String::from_utf8_lossy(trimmed).trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
            b"mluc" => {
                let records = be32(t, 8)? as usize;
                if records == 0 {
                    return None;
                }
                // First record starts at offset 16: lang(2) + country(2) + length(4) + offset(4).
                let rec_len = be32(t, 20)? as usize;
                let rec_off = be32(t, 24)? as usize;
                let raw = t.get(rec_off..rec_off + rec_len)?;
                let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                let text = String::from_utf16_lossy(&units).trim_matches('\0').trim().to_string();
                if !text.is_empty() {
                    return Some(text);
                }
            }
            _ => {}
        }
    }
    None
}

/// Transform for the active monitor via `crate::platform::monitor_icc_profile_bytes()`,
/// or `None` for plain sRGB.
pub fn for_current_monitor() -> Option<Transform> {
    let (bytes, label) = crate::platform::monitor_icc_profile_bytes()?;
    parse(&bytes)?.transform(&label)
}

/// Transform for a specific platform display ID (macOS `CGDirectDisplayID`;
/// delegates to the active monitor on Windows), or `None` for plain sRGB.
pub fn for_display_id(display_id: u32) -> Option<Transform> {
    let (bytes, label) = crate::platform::monitor_icc_profile_bytes_for_display(display_id)?;
    parse(&bytes)?.transform(&label)
}

/// Returns both the display `Transform` (or `None` when sRGB) and a human-readable
/// profile label (e.g. `"Display P3"`, `"Color LCD"`, or `"sRGB"`).
pub fn describe_display(display_id: Option<u32>) -> (Option<Transform>, String) {
    let loaded = match display_id {
        Some(id) => crate::platform::monitor_icc_profile_bytes_for_display(id),
        None => crate::platform::monitor_icc_profile_bytes(),
    };
    let Some((bytes, path)) = loaded else {
        return (None, "sRGB".to_string());
    };
    let name = profile_name(&bytes).unwrap_or_else(|| {
        path.file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("ICC")
            .to_string()
    });
    let transform = parse(&bytes).and_then(|p| p.transform(&path));
    if transform.is_some() {
        (transform, name)
    } else {
        (None, format!("{name} (sRGB)"))
    }
}

/// Windows convenience: profile path for `hwnd`'s monitor.
#[cfg(windows)]
pub fn monitor_profile(hwnd: windows::Win32::Foundation::HWND) -> Option<PathBuf> {
    crate::platform::monitor_profile_path(hwnd)
}

/// Windows convenience: transform for `hwnd`'s monitor, or None for plain sRGB.
#[cfg(windows)]
pub fn for_window(hwnd: windows::Win32::Foundation::HWND) -> Option<Transform> {
    let path = monitor_profile(hwnd)?;
    let data = std::fs::read(&path).ok()?;
    parse(&data)?.transform(&path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(signature: &[u8], body: Vec<u8>) -> (Vec<u8>, Vec<u8>) {
        (signature.to_vec(), body)
    }

    fn s15b(v: f64) -> [u8; 4] {
        ((v * 65536.0).round() as i32).to_be_bytes()
    }

    fn profile(colorants: [[f64; 3]; 3], gamma: f64) -> Vec<u8> {
        let xyz = |c: [f64; 3]| {
            let mut b = b"XYZ \0\0\0\0".to_vec();
            for v in c {
                b.extend(s15b(v));
            }
            b
        };
        let curv = || {
            let mut b = b"curv\0\0\0\0".to_vec();
            b.extend(1u32.to_be_bytes());
            b.extend(((gamma * 256.0).round() as u16).to_be_bytes());
            b
        };
        let tags = vec![
            tag(b"rXYZ", xyz([colorants[0][0], colorants[1][0], colorants[2][0]])),
            tag(b"gXYZ", xyz([colorants[0][1], colorants[1][1], colorants[2][1]])),
            tag(b"bXYZ", xyz([colorants[0][2], colorants[1][2], colorants[2][2]])),
            tag(b"rTRC", curv()),
            tag(b"gTRC", curv()),
            tag(b"bTRC", curv()),
        ];
        let mut data = vec![0u8; 128];
        data[16..20].copy_from_slice(b"RGB ");
        data[20..24].copy_from_slice(b"XYZ ");
        data.extend((tags.len() as u32).to_be_bytes());
        let mut offset = 128 + 4 + tags.len() * 12;
        let mut bodies: Vec<u8> = vec![];
        for (signature, body) in &tags {
            data.extend(signature);
            data.extend((offset as u32).to_be_bytes());
            data.extend((body.len() as u32).to_be_bytes());
            offset += body.len();
            bodies.extend(body);
        }
        data.extend(bodies);
        data
    }

    /// Display P3 colorants (D50-adapted), as in Apple's and Windows' P3 profiles.
    const P3: [[f64; 3]; 3] = [[0.5151, 0.2920, 0.1571], [0.2412, 0.6922, 0.0666], [-0.0011, 0.0419, 0.7841]];

    #[test]
    fn srgb_profiles_change_nothing() {
        let data = profile(SRGB_TO_D50, 2.2);
        let parsed = parse(&data).unwrap();
        assert_eq!(parsed.curves[0], Curve::Gamma(2.19921875));
        // Gamma 2.2 is not the sRGB curve, so it still converts…
        assert!(parsed.transform(Path::new("x.icc")).is_some());
        // …but colorants and a curve of sRGB's own shape don't.
        let srgb = MatrixProfile {
            colorants: SRGB_TO_D50,
            curves: [0, 1, 2].map(|_| Curve::Parametric(3, vec![2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045])),
        };
        assert!(srgb.transform(Path::new("srgb.icc")).is_none());
    }

    #[test]
    fn wide_gamut_monitors_get_a_matrix_and_curves() {
        let parsed = parse(&profile(P3, 2.2)).unwrap();
        let transform = parsed.transform(Path::new("p3.icc")).unwrap();
        // sRGB red is less saturated on a P3 monitor: some green and blue appear.
        let red = [transform.matrix[0][0], transform.matrix[1][0], transform.matrix[2][0]];
        assert!(red[0] > 0.8 && red[0] < 0.85 && red[1] > 0.03 && red[2] > 0.0, "{red:?}");
        // White stays white.
        for row in transform.matrix {
            assert!((row.iter().sum::<f32>() - 1.0).abs() < 2e-3);
        }
        // The LUT inverts gamma 2.2: sRGB 50 % grey (linear 0.214) encodes at 0.4964.
        let mid = transform.lut[(LUT_SIZE - 1) / 2];
        assert!((mid[0] as f64 - 0.214f64.powf(1.0 / 2.19921875)).abs() < 2e-3, "{mid:?}");
        assert_eq!(transform.lut.len(), LUT_SIZE);
    }

    #[test]
    fn curves_invert() {
        for curve in [Curve::Gamma(2.2), Curve::Table(vec![0.0, 0.1, 0.5, 1.0]), Curve::Parametric(3, vec![2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045])] {
            for i in 0..=10 {
                let x = i as f64 / 10.0;
                assert!((curve.invert(curve.eval(x)) - x).abs() < 1e-6, "{curve:?} {x}");
            }
        }
        assert!(parse(b"not a profile").is_none());
    }

    #[test]
    fn profile_name_reads_v2_desc_and_v4_mluc() {
        // Minimal ICC with v2 'desc' tag.
        let mut v2 = vec![0u8; 128];
        v2.extend(1u32.to_be_bytes());
        v2.extend(b"desc");
        let offset = 128u32 + 4 + 12;
        let text = b"Display P3\0";
        let mut body = b"desc\0\0\0\0".to_vec();
        body.extend((text.len() as u32).to_be_bytes());
        body.extend(text);
        v2.extend(offset.to_be_bytes());
        v2.extend((body.len() as u32).to_be_bytes());
        v2.extend(body);
        assert_eq!(profile_name(&v2).as_deref(), Some("Display P3"));

        // Minimal ICC with v4 'mluc' tag.
        let mut v4 = vec![0u8; 128];
        v4.extend(1u32.to_be_bytes());
        v4.extend(b"desc");
        let utf16: Vec<u8> = "Color LCD".encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut body = b"mluc\0\0\0\0".to_vec();
        body.extend(1u32.to_be_bytes()); // records
        body.extend(12u32.to_be_bytes()); // record size
        body.extend(b"enUS");
        body.extend((utf16.len() as u32).to_be_bytes());
        body.extend(28u32.to_be_bytes()); // offset within tag
        body.extend(utf16);
        v4.extend(offset.to_be_bytes());
        v4.extend((body.len() as u32).to_be_bytes());
        v4.extend(body);
        assert_eq!(profile_name(&v4).as_deref(), Some("Color LCD"));
    }

    #[test]
    fn display_p3_transform_maps_red_and_preserves_all_greys() {
        let t = display_p3_transform();
        let srgb_encode = |x: f32| {
            let x = x.clamp(0.0, 1.0);
            if x <= 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
        };
        let apply = |rgb: [f32; 3]| -> [u8; 3] {
            let last = (t.lut.len() - 1) as f32;
            std::array::from_fn(|c| {
                let m = t.matrix[c][0] * rgb[0] + t.matrix[c][1] * rgb[1] + t.matrix[c][2] * rgb[2];
                let p = srgb_encode(m) * last;
                let i = (p.floor() as usize).min(t.lut.len() - 1);
                let j = (i + 1).min(t.lut.len() - 1);
                let v = t.lut[i][c] + (t.lut[j][c] - t.lut[i][c]) * (p - i as f32);
                (v.clamp(0.0, 1.0) * 255.0).round() as u8
            })
        };
        assert_eq!(apply([1.0, 0.0, 0.0]), [234, 51, 35]);
        assert_eq!(apply([0.0, 1.0, 0.0]), [117, 251, 76]);
        assert_eq!(apply([0.0, 0.0, 1.0]), [0, 0, 245]);
        for g in 0..=255u8 {
            let lin = srgb_decode(g as f64 / 255.0) as f32;
            assert_eq!(apply([lin, lin, lin]), [g, g, g], "grey {g} shifted");
        }
    }

    #[test]
    fn same_mapping_detects_recalibration_under_same_profile_path() {
        let path = Path::new("Monitor.icc");
        let a = parse(&profile(P3, 2.2)).unwrap().transform(path).unwrap();
        let b = parse(&profile(P3, 2.2)).unwrap().transform(path).unwrap();
        let recalibrated = parse(&profile(P3, 2.4)).unwrap().transform(path).unwrap();
        assert!(a.same_mapping(&b));
        assert!(!a.same_mapping(&recalibrated));
        assert!(same_optional(Some(&a), Some(&b)));
        assert!(!same_optional(Some(&a), Some(&recalibrated)));
        assert!(!same_optional(Some(&a), None));
        assert!(same_optional(None, None));
    }
}
