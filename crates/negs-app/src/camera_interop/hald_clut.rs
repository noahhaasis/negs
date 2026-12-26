//! HaldCLUT PNG & `.cube` 3D LUT interchange helpers.
//!
//! Lets colour-only looks move cleanly into external editors that prefer
//! HaldCLUT PNGs alongside standard `.cube` files. Spatial effects (grain,
//! halation, bloom, lens blur) cannot be represented in a 3D LUT.

use std::fmt::Write as _;

/// Generate an identity HaldCLUT image of level `level` (image size `level³ × level³`).
/// Typical levels: `8` (512×512, 64³ lattice) or `4` (64×64, 16³ lattice).
pub fn identity_hald_png_rgb8(level: u32) -> (u32, Vec<u8>) {
    let n = level.clamp(2, 16);
    let side = n * n;
    let dim = n * n * n;
    let mut buf = vec![0u8; (dim * dim * 3) as usize];
    let denom = (side - 1) as f64;
    for y in 0..dim {
        for x in 0..dim {
            let idx = (y * dim + x) as usize;
            let r = idx % side as usize;
            let g = (idx / side as usize) % side as usize;
            let b = idx / (side * side) as usize;
            buf[idx * 3] = ((r as f64 / denom) * 255.0).round() as u8;
            buf[idx * 3 + 1] = ((g as f64 / denom) * 255.0).round() as u8;
            buf[idx * 3 + 2] = ((b as f64 / denom) * 255.0).round() as u8;
        }
    }
    (dim, buf)
}

/// Apply an RGB mapping function over an identity HaldCLUT PNG buffer.
pub fn render_hald_rgb8(level: u32, mut map: impl FnMut([f32; 3]) -> [f32; 3]) -> (u32, Vec<u8>) {
    let (dim, mut buf) = identity_hald_png_rgb8(level);
    for px in buf.chunks_exact_mut(3) {
        let out = map([px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0]);
        px[0] = (out[0].clamp(0.0, 1.0) * 255.0).round() as u8;
        px[1] = (out[1].clamp(0.0, 1.0) * 255.0).round() as u8;
        px[2] = (out[2].clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    (dim, buf)
}

/// Encode a HaldCLUT RGB8 buffer directly as PNG bytes.
pub fn encode_hald_png(dim: u32, rgb8: &[u8]) -> Result<Vec<u8>, String> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::write_buffer_with_format(
        &mut cursor,
        rgb8,
        dim,
        dim,
        image::ExtendedColorType::Rgb8,
        image::ImageFormat::Png,
    )
    .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(cursor.into_inner())
}

/// Resample a HaldCLUT RGB8 buffer into an Adobe/Resolve `.cube` 3D LUT string.
pub fn hald_to_cube(title: &str, level: u32, rgb8: &[u8], cube_size: u32) -> Result<String, String> {
    let n = level.clamp(2, 16);
    let side = (n * n) as usize;
    let dim = (n * n * n) as usize;
    if rgb8.len() != dim * dim * 3 {
        return Err(format!("expected {} bytes for Hald level {n}, got {}", dim * dim * 3, rgb8.len()));
    }
    let sz = cube_size.clamp(2, 65) as usize;
    let mut out = String::new();
    let _ = writeln!(out, "TITLE \"{}\"", title.replace('"', "'"));
    let _ = writeln!(out, "LUT_3D_SIZE {sz}");
    let _ = writeln!(out, "DOMAIN_MIN 0.0 0.0 0.0");
    let _ = writeln!(out, "DOMAIN_MAX 1.0 1.0 1.0");
    let max_idx = (side - 1) as f64;
    for bz in 0..sz {
        let bi = ((bz as f64 / (sz - 1) as f64) * max_idx).round() as usize;
        for gy in 0..sz {
            let gi = ((gy as f64 / (sz - 1) as f64) * max_idx).round() as usize;
            for rx in 0..sz {
                let ri = ((rx as f64 / (sz - 1) as f64) * max_idx).round() as usize;
                let idx = (bi * side * side + gi * side + ri) * 3;
                let _ = writeln!(
                    out,
                    "{:.6} {:.6} {:.6}",
                    rgb8[idx] as f32 / 255.0,
                    rgb8[idx + 1] as f32 / 255.0,
                    rgb8[idx + 2] as f32 / 255.0
                );
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_hald_round_trips_to_png_and_cube() {
        let (dim, rgb) = identity_hald_png_rgb8(4);
        assert_eq!(dim, 64);
        assert_eq!(rgb.len(), 64 * 64 * 3);
        let png = encode_hald_png(dim, &rgb).unwrap();
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        let cube = hald_to_cube("Identity", 4, &rgb, 8).unwrap();
        assert!(cube.contains("LUT_3D_SIZE 8"));
        assert!(cube.lines().filter(|l| l.starts_with("0.") || l.starts_with("1.")).count() == 512);
    }
}
