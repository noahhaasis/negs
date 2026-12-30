//! DNG lens corrections (DNG 1.6 specification, chapter 7):
//! `WarpRectilinear` (opcode 1: radial and tangential distortion, per plane,
//! so also lateral chromatic aberration) and `FixVignetteRadial` (opcode 3).
//! `OpcodeList3`, for the demosaiced picture, may have both. `OpcodeList2`,
//! for the sensor data before that, may have the vignetting, as Fujifilm GFX
//! DNGs do; a gain this smooth comes out the same after the demosaic, so it
//! is applied with the rest. Both are defined on the linear reference image
//! (the active area) with radii normalised to the distance from the optical
//! centre to the farthest corner. `GainMap` (`OpcodeList2` / `OpcodeList3`) is applied unconditionally
//! as part of sensor linearization in [`crate::gain_map`].

use rawler::decoders::WellKnownIFD;
use rawler::formats::tiff::Value;
use rawler::rawsource::RawSource;

use super::Area;

const OPCODE_LIST2: u16 = 51009;
const OPCODE_LIST3: u16 = 51022;
const WARP_RECTILINEAR: u32 = 1;
const FIX_VIGNETTE_RADIAL: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Opcodes {
    pub warp: Option<Warp>,
    /// One of each list; their gains multiply.
    pub vignettes: Vec<Vignette>,
}

/// Per plane `[kr0, kr1, kr2, kr3, kt0, kt1]`; one plane applies to all.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Warp {
    pub planes: Vec<[f64; 6]>,
    /// Optical centre, normalised to the area.
    pub centre: (f64, f64),
}

/// Gain `1 + k0 r² + k1 r⁴ + k2 r⁶ + k3 r⁸ + k4 r¹⁰`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Vignette {
    pub k: [f64; 5],
    pub centre: (f64, f64),
}

/// `OpcodeList3`'s corrections.
pub(super) fn read(src: &RawSource) -> Option<Opcodes> {
    read_list(src, OPCODE_LIST3)
}

/// `OpcodeList2`'s vignetting. A warp has no place there.
pub(super) fn read_early_vignette(src: &RawSource) -> Option<Vignette> {
    early_vignette(read_list(src, OPCODE_LIST2)?)
}

pub(super) fn early_vignette(list2: Opcodes) -> Option<Vignette> {
    list2.vignettes.into_iter().next()
}

fn read_list(src: &RawSource, tag: u16) -> Option<Opcodes> {
    let decoder = rawler::get_decoder(src).ok()?;
    let tags = decoder.ifd(WellKnownIFD::VirtualDngRawTags).ok()??;
    match &tags.get_entry(tag)?.value {
        Value::Undefined(b) | Value::Byte(b) => parse(b),
        _ => None,
    }
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn be_f64(b: &[u8], at: usize) -> Option<f64> {
    let v = f64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?);
    v.is_finite().then_some(v)
}

fn centre(b: &[u8], at: usize) -> Option<(f64, f64)> {
    let c = (be_f64(b, at)?, be_f64(b, at + 8)?);
    ((0.0..=1.0).contains(&c.0) && (0.0..=1.0).contains(&c.1)).then_some(c)
}

/// Parse a big-endian opcode list, keeping the first warp and vignette. An
/// opcode that does not parse is skipped, as are unknown ones.
pub(super) fn parse(b: &[u8]) -> Option<Opcodes> {
    let count = be_u32(b, 0)?;
    let mut at = 4;
    let mut out = Opcodes { warp: None, vignettes: Vec::new() };
    for _ in 0..count.min(256) {
        let id = be_u32(b, at)?;
        let size = be_u32(b, at + 12)? as usize;
        let body = b.get(at + 16..at + 16 + size)?;
        at += 16 + size;
        match id {
            WARP_RECTILINEAR if out.warp.is_none() => out.warp = warp(body),
            FIX_VIGNETTE_RADIAL if out.vignettes.is_empty() => out.vignettes.extend(vignette(body)),
            _ => {}
        }
    }
    (out.warp.is_some() || !out.vignettes.is_empty()).then_some(out)
}

fn warp(b: &[u8]) -> Option<Warp> {
    let n = be_u32(b, 0)? as usize;
    if n != 1 && n != 3 {
        return None;
    }
    let mut planes = Vec::with_capacity(n);
    for p in 0..n {
        let mut k = [0.0; 6];
        for (i, v) in k.iter_mut().enumerate() {
            *v = be_f64(b, 4 + 8 * (6 * p + i))?;
        }
        planes.push(k);
    }
    let centre = centre(b, 4 + 8 * 6 * n)?;
    let identity = planes.iter().all(|k| *k == [1.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    (!identity).then_some(Warp { planes, centre })
}

fn vignette(b: &[u8]) -> Option<Vignette> {
    let mut k = [0.0; 5];
    for (i, v) in k.iter_mut().enumerate() {
        *v = be_f64(b, 8 * i)?;
    }
    let centre = centre(b, 40)?;
    (k != [0.0; 5]).then_some(Vignette { k, centre })
}

/// Optical centre in image pixels and the normalising distance to the
/// farthest corner of `area`.
fn frame(c: (f64, f64), area: Area) -> (f64, f64, f64) {
    let [left, top, w, h] = area;
    let (cx, cy) = (left + c.0 * w, top + c.1 * h);
    let mx = (cx - left).abs().max((left + w - cx).abs());
    let my = (cy - top).abs().max((top + h - cy).abs());
    (cx, cy, mx.hypot(my).max(1e-9))
}

pub(super) struct Placed<'a> {
    warp: Option<(&'a Warp, f64, f64, f64)>,
    vignettes: Vec<(&'a Vignette, f64, f64, f64)>,
}

impl Opcodes {
    pub(super) fn place(&self, area: Area) -> Placed<'_> {
        Placed {
            warp: self.warp.as_ref().map(|w| {
                let (cx, cy, m) = frame(w.centre, area);
                (w, cx, cy, m)
            }),
            vignettes: self.vignettes.iter().map(|v| {
                let (cx, cy, m) = frame(v.centre, area);
                (v, cx, cy, m)
            }).collect(),
        }
    }
}

impl Placed<'_> {
    pub(super) fn gain(&self, x: f64, y: f64) -> f64 {
        self.vignettes.iter().fold(1.0, |gain, &(v, cx, cy, m)| {
            let r2 = ((x - cx) / m).powi(2) + ((y - cy) / m).powi(2);
            let k = &v.k;
            gain * (1.0 + r2 * (k[0] + r2 * (k[1] + r2 * (k[2] + r2 * (k[3] + r2 * k[4])))))
        })
    }

    /// The one centre everything is round about, if it is.
    pub(super) fn round_about(&self) -> Option<(f64, f64)> {
        let round = self.warp.is_none_or(|(w, ..)| w.planes.iter().all(|k| k[4] == 0.0 && k[5] == 0.0));
        let warp = self.warp.map(|(_, cx, cy, _)| (cx, cy));
        let mut vignettes = self.vignettes.iter().map(|&(_, cx, cy, _)| (cx, cy));
        let centre = warp.or_else(|| vignettes.clone().next())?;
        (round && vignettes.all(|v| v == centre)).then_some(centre)
    }

    pub(super) fn splits_planes(&self) -> bool {
        self.warp.is_some_and(|(w, ..)| w.planes.windows(2).any(|p| p[0] != p[1]))
    }

    pub(super) fn source(&self, plane: usize, x: f64, y: f64) -> (f64, f64) {
        self.sources(x, y)[plane]
    }

    #[inline(always)]
    pub(super) fn sources(&self, x: f64, y: f64) -> [(f64, f64); 3] {
        let Some((w, cx, cy, m)) = self.warp else { return [(x, y); 3] };
        let (dx, dy) = ((x - cx) / m, (y - cy) / m);
        let r2 = dx * dx + dy * dy;
        std::array::from_fn(|plane| {
            let k = &w.planes[plane.min(w.planes.len() - 1)];
            let f = k[0] + r2 * (k[1] + r2 * (k[2] + r2 * k[3]));
            let tx = k[4] * 2.0 * dx * dy + k[5] * (r2 + 2.0 * dx * dx);
            let ty = k[5] * 2.0 * dx * dy + k[4] * (r2 + 2.0 * dy * dy);
            (cx + m * (f * dx + tx), cy + m * (f * dy + ty))
        })
    }
}
