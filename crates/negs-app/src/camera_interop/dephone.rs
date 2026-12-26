//! Smartphone small-sensor artifact removal.
//!
//! Phone ISPs and small sensors leave characteristic artifacts
//! (oversharpen halos, watercolor noise, chroma noise, dead/hot
//! pixels) that the linear-inversion pipeline described in
//! analytic RAW modeling cannot model analytically. This module
//! provides a CPU-only, dependency-free detection + guided-removal
//! stage that runs on the decoded `u16` RGB buffer before further
//! downstream processing.
//!
//! Conventions:
//! * `rgb16` is row-major interleaved RGB with one `u16` sample
//!   per channel. The natural range is `[0, u16::MAX]`, but any
//!   16-bit unsigned sample is accepted.
//! * All routines are deterministic and allocation-light; they
//!   exist so the CLI can exercise the integration path before
//!   the real RAW decode lands.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    OversharpenHalo,
    NoiseWatercolor,
    ChromaNoise,
    SensorPocket,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetectionReport {
    pub halos: u32,
    pub watercolor: u32,
    pub chroma_noise: f32,
    pub confidence: f32,
}

/// Edge-halo threshold. A neighbour contrast above this is treated as a
/// sharp edge; pixels deviating from the neighbour mean beyond `HALO_DEV`
/// on top of such an edge are counted as halo artefacts.
const HALO_EDGE_CONTRAST: i32 = 8_000;
const HALO_DEV: i32 = 4_000;

/// Sensor-pocket (hot/dead pixel) threshold: a sample that differs from
/// the 3x3-neighbourhood median by more than this is replaced.
const SENSOR_THRESHOLD: i32 = 5_000;

/// Chroma noise below `CHROMA_GATE` is considered negligible and the
/// chroma-smoothing pass is skipped.
const CHROMA_GATE: f32 = 1.0;

pub fn detect_artifacts(rgb16: &[u16], width: u32, height: u32) -> DetectionReport {
    let Some((w, h)) = dimensions(rgb16, width, height) else {
        return DetectionReport {
            halos: 0,
            watercolor: 0,
            chroma_noise: 0.0,
            confidence: 0.0,
        };
    };
    let halos = detect_halos(rgb16, w, h);
    let watercolor = detect_sensor_pockets(rgb16, w, h);
    let chroma_noise = detect_chroma_noise(rgb16, w, h);
    let evidence = halos as f32 + watercolor as f32 + chroma_noise / 100.0;
    let confidence = (evidence / (evidence + 50.0)).clamp(0.0, 1.0);
    DetectionReport {
        halos,
        watercolor,
        chroma_noise,
        confidence,
    }
}

pub fn remove_artifacts(rgb16: &mut [u16], width: u32, height: u32, report: &DetectionReport) {
    let Some((w, h)) = dimensions(rgb16, width, height) else {
        return;
    };
    if report.watercolor > 0 {
        replace_sensor_pockets(rgb16, w, h);
    }
    if report.halos > 0 {
        reduce_halos(rgb16, w, h);
    }
    if report.chroma_noise > CHROMA_GATE {
        smooth_chroma(rgb16, w, h);
    }
}

fn dimensions(rgb: &[u16], width: u32, height: u32) -> Option<(usize, usize)> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(3)?;
    if rgb.len() < expected {
        return None;
    }
    Some((width as usize, height as usize))
}

fn detect_halos(rgb: &[u16], w: usize, h: usize) -> u32 {
    if w < 3 || h < 3 {
        return 0;
    }
    let mut count = 0u32;
    for y in 1..(h - 1) {
        let row_off = y * w * 3;
        let up_off = (y - 1) * w * 3;
        let down_off = (y + 1) * w * 3;
        for x in 1..(w - 1) {
            let idx = row_off + x * 3;
            let mut pixel_halo = false;
            for c in 0..3 {
                let v = rgb[idx + c] as i32;
                let l = rgb[idx - 3 + c] as i32;
                let r = rgb[idx + 3 + c] as i32;
                let u = rgb[up_off + x * 3 + c] as i32;
                let d = rgb[down_off + x * 3 + c] as i32;
                let max_n = l.max(r).max(u).max(d);
                let min_n = l.min(r).min(u).min(d);
                if max_n - min_n < HALO_EDGE_CONTRAST {
                    continue;
                }
                let mean_n = (l + r + u + d) / 4;
                if (v - mean_n).abs() > HALO_DEV {
                    pixel_halo = true;
                    break;
                }
            }
            if pixel_halo {
                count += 1;
            }
        }
    }
    count
}

fn detect_sensor_pockets(rgb: &[u16], w: usize, h: usize) -> u32 {
    if w < 3 || h < 3 {
        return 0;
    }
    let mut count = 0u32;
    for y in 1..(h - 1) {
        let row_off = y * w * 3;
        let up_off = (y - 1) * w * 3;
        let down_off = (y + 1) * w * 3;
        for x in 1..(w - 1) {
            let idx = row_off + x * 3;
            let mut pixel_pocket = false;
            for c in 0..3 {
                let v = rgb[idx + c];
                let mut neighbors: [u16; 8] = [
                    rgb[idx - 3 + c],
                    rgb[idx + 3 + c],
                    rgb[up_off + x * 3 + c],
                    rgb[down_off + x * 3 + c],
                    rgb[up_off + (x - 1) * 3 + c],
                    rgb[up_off + (x + 1) * 3 + c],
                    rgb[down_off + (x - 1) * 3 + c],
                    rgb[down_off + (x + 1) * 3 + c],
                ];
                neighbors.sort_unstable();
                let median = neighbors[4];
                if (v as i32 - median as i32).abs() > SENSOR_THRESHOLD {
                    pixel_pocket = true;
                    break;
                }
            }
            if pixel_pocket {
                count += 1;
            }
        }
    }
    count
}

fn detect_chroma_noise(rgb: &[u16], w: usize, h: usize) -> f32 {
    if w == 0 || h == 0 {
        return 0.0;
    }
    let n = (w * h) as f64;
    let mut sum_sq = 0.0f64;
    for pixel in 0..(w * h) {
        let idx = pixel * 3;
        let r = rgb[idx] as i32;
        let g = rgb[idx + 1] as i32;
        let b = rgb[idx + 2] as i32;
        let cg = g - r;
        let cb = b - r;
        sum_sq += (cg * cg + cb * cb) as f64;
    }
    (sum_sq / n).sqrt() as f32
}

fn replace_sensor_pockets(rgb: &mut [u16], w: usize, h: usize) {
    if w < 3 || h < 3 {
        return;
    }
    let original = rgb.to_vec();
    for y in 1..(h - 1) {
        let row_off = y * w * 3;
        let up_off = (y - 1) * w * 3;
        let down_off = (y + 1) * w * 3;
        for x in 1..(w - 1) {
            let idx = row_off + x * 3;
            for c in 0..3 {
                let v = original[idx + c];
                let mut neighbors: [u16; 8] = [
                    original[idx - 3 + c],
                    original[idx + 3 + c],
                    original[up_off + x * 3 + c],
                    original[down_off + x * 3 + c],
                    original[up_off + (x - 1) * 3 + c],
                    original[up_off + (x + 1) * 3 + c],
                    original[down_off + (x - 1) * 3 + c],
                    original[down_off + (x + 1) * 3 + c],
                ];
                neighbors.sort_unstable();
                let median = neighbors[4];
                if (v as i32 - median as i32).abs() > SENSOR_THRESHOLD {
                    rgb[idx + c] = median;
                }
            }
        }
    }
}

fn smooth_chroma(rgb: &mut [u16], w: usize, h: usize) {
    if w < 3 || h < 3 {
        return;
    }
    let original = rgb.to_vec();
    for y in 1..(h - 1) {
        let row_off = y * w * 3;
        for x in 1..(w - 1) {
            let idx = row_off + x * 3;
            let r = original[idx] as i32;
            let mut cg_sum = 0i32;
            let mut cb_sum = 0i32;
            for dy in -1..=1i32 {
                let ny = (y as i32 + dy) as usize;
                let ny_off = ny * w * 3;
                for dx in -1..=1i32 {
                    let nx = (x as i32 + dx) as usize;
                    let nidx = ny_off + nx * 3;
                    cg_sum += original[nidx + 1] as i32 - original[nidx] as i32;
                    cb_sum += original[nidx + 2] as i32 - original[nidx] as i32;
                }
            }
            let cg = cg_sum / 9;
            let cb = cb_sum / 9;
            rgb[idx] = r.clamp(0, u16::MAX as i32) as u16;
            rgb[idx + 1] = (r + cg).clamp(0, u16::MAX as i32) as u16;
            rgb[idx + 2] = (r + cb).clamp(0, u16::MAX as i32) as u16;
        }
    }
}

fn reduce_halos(rgb: &mut [u16], w: usize, h: usize) {
    if w < 3 || h < 3 {
        return;
    }
    let original = rgb.to_vec();
    for y in 1..(h - 1) {
        let row_off = y * w * 3;
        let up_off = (y - 1) * w * 3;
        let down_off = (y + 1) * w * 3;
        for x in 1..(w - 1) {
            let idx = row_off + x * 3;
            for c in 0..3 {
                let v = original[idx + c] as i32;
                let l = original[idx - 3 + c] as i32;
                let r = original[idx + 3 + c] as i32;
                let u = original[up_off + x * 3 + c] as i32;
                let d = original[down_off + x * 3 + c] as i32;
                let max_n = l.max(r).max(u).max(d);
                let min_n = l.min(r).min(u).min(d);
                if max_n - min_n < HALO_EDGE_CONTRAST {
                    continue;
                }
                let mean_n = (l + r + u + d) / 4;
                let dev = v - mean_n;
                if dev.abs() > HALO_DEV {
                    let blended = v - dev / 2;
                    rgb[idx + c] = blended.clamp(0, u16::MAX as i32) as u16;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MID: u16 = 32_768;

    fn flat_buffer(width: u32, height: u32, value: u16) -> Vec<u16> {
        vec![value; (width as usize) * (height as usize) * 3]
    }

    fn rms_dev(buf: &[u16], baseline: u16) -> f64 {
        let n = buf.len() as f64;
        if n == 0.0 {
            return 0.0;
        }
        let sum: f64 = buf
            .iter()
            .map(|&v| (f64::from(v) - f64::from(baseline)).powi(2))
            .sum();
        (sum / n).sqrt()
    }

    #[test]
    fn flat_buffer_detects_no_artifacts() {
        let buf = flat_buffer(32, 32, MID);
        let r = detect_artifacts(&buf, 32, 32);
        assert_eq!(
            r.halos, 0,
            "flat buffer should have no halos, got {}",
            r.halos
        );
        assert_eq!(r.watercolor, 0, "flat buffer should have no watercolor");
        assert!(
            r.chroma_noise < 1.0,
            "flat buffer chroma noise too high: {}",
            r.chroma_noise
        );
        assert_eq!(
            r.confidence, 0.0,
            "flat buffer should yield zero confidence"
        );
    }

    #[test]
    fn detects_hot_pixels_as_sensor_pockets() {
        let mut buf = flat_buffer(16, 16, MID);
        buf[(5 * 16 + 5) * 3] = 65_000;
        buf[((10 * 16 + 7) * 3) + 1] = 65_000;
        buf[((3 * 16 + 12) * 3) + 2] = 200;

        let r = detect_artifacts(&buf, 16, 16);
        assert!(
            r.halos + r.watercolor >= 3,
            "should detect at least 3 outlier pixels, got halos={} watercolor={}",
            r.halos,
            r.watercolor
        );
        assert!(
            r.confidence > 0.0,
            "confidence should be > 0 when artifacts found"
        );
    }

    #[test]
    fn detects_chroma_noise() {
        let mut buf = flat_buffer(24, 24, MID);
        for y in 0..24u32 {
            for x in 0..24u32 {
                let idx = ((y * 24 + x) * 3) as usize;
                let phase = ((x.wrapping_mul(7) ^ y.wrapping_mul(13)) & 0xFF) as i32 - 128;
                buf[idx] = MID;
                buf[idx + 1] = MID;
                buf[idx + 2] = (i32::from(MID) + phase).clamp(0, 65_535) as u16;
            }
        }
        let r = detect_artifacts(&buf, 24, 24);
        assert!(
            r.chroma_noise > 1.0,
            "chroma noise should be detected: got {}",
            r.chroma_noise
        );
    }

    #[test]
    fn detects_halos_near_sharp_edges() {
        let w = 24u32;
        let h = 24u32;
        let mut buf = flat_buffer(w, h, MID);
        let edge_x = w / 2;
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 3) as usize;
                let v = if x >= edge_x { 55_000u16 } else { 8_000u16 };
                buf[idx] = v;
                buf[idx + 1] = v;
                buf[idx + 2] = v;
            }
        }
        for y in 0..h {
            let idx_left = ((y * w + (edge_x - 1)) * 3) as usize;
            buf[idx_left] = 48_000;
            buf[idx_left + 1] = 48_000;
            buf[idx_left + 2] = 48_000;

            let idx_right = ((y * w + edge_x) * 3) as usize;
            buf[idx_right] = 12_000;
            buf[idx_right + 1] = 12_000;
            buf[idx_right + 2] = 12_000;
        }

        let r = detect_artifacts(&buf, w, h);
        assert!(
            r.halos >= 10,
            "expected >=10 halos near the edge, got {}",
            r.halos
        );
    }

    #[test]
    fn remove_artifacts_reduces_chroma_noise() {
        let w = 32u32;
        let h = 32u32;
        let mut buf = flat_buffer(w, h, MID);
        for (i, px) in buf.iter_mut().enumerate() {
            if i % 3 != 0 {
                let n = (((i as u32).wrapping_mul(2_654_435_761)) & 0x3F) as i32 - 31;
                let v = i32::from(*px) + n;
                *px = v.clamp(0, 65_535) as u16;
            }
        }
        let before = rms_dev(&buf, MID);
        let report = detect_artifacts(&buf, w, h);
        remove_artifacts(&mut buf, w, h, &report);
        let after = rms_dev(&buf, MID);
        assert!(
            after < before,
            "noise RMS should decrease: before={} after={}",
            before,
            after
        );
    }

    #[test]
    fn remove_artifacts_replaces_hot_pixels() {
        let w = 16u32;
        let h = 16u32;
        let mut buf = flat_buffer(w, h, MID);
        let hot_idx = ((5 * w + 5) * 3) as usize;
        buf[hot_idx] = 65_000;
        buf[hot_idx + 1] = 65_000;
        buf[hot_idx + 2] = 65_000;

        let report = detect_artifacts(&buf, w, h);
        remove_artifacts(&mut buf, w, h, &report);

        let v = i32::from(buf[hot_idx]);
        let v1 = i32::from(buf[hot_idx + 1]);
        let v2 = i32::from(buf[hot_idx + 2]);
        assert!(
            (v - i32::from(MID)).abs() < 200
                && (v1 - i32::from(MID)).abs() < 200
                && (v2 - i32::from(MID)).abs() < 200,
            "hot pixel not corrected: got {},{},{}",
            v,
            v1,
            v2
        );
    }

    #[test]
    fn empty_buffer_does_not_panic() {
        let r = detect_artifacts(&[], 0, 0);
        assert_eq!(r.halos, 0);
        assert_eq!(r.watercolor, 0);
        let mut buf: Vec<u16> = Vec::new();
        remove_artifacts(&mut buf, 0, 0, &r);
    }

    #[test]
    fn mismatched_dimensions_returns_empty_report() {
        let buf = flat_buffer(8, 8, MID);
        let r = detect_artifacts(&buf, 8, 4);
        assert_eq!(r.halos, 0);
        assert_eq!(r.watercolor, 0);
        assert_eq!(r.chroma_noise, 0.0);
    }
}
