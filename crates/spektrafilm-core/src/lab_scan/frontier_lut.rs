//! Bundled 33³ linear Rec.709 colour LUT for the Fujifilm Frontier 350/370 look.
//!
//! Derived from NegPy (`negpy/features/exposure/print_luts/frontier.npz`,
//! commit `95003af8`, GPL-3.0), which bakes Fujifilm Frontier 350/370 A1 v7.6
//! file-output colour tables onto a neutral, luminance-preserving grey axis
//! (`Y(LUT(d, d, d)) = 10^-d` for `d in [0, 3.0]`).
//!
//! The raw binary `data/scanners/frontier_350_rec709.bin` stores the 33³ table
//! converted once from linear Adobe RGB (D65) to linear Rec.709 (sRGB D65),
//! quantized as little-endian `u16` with `sqrt` perceptual encoding
//! (`round(sqrt(v) * 65535)`, max CIEDE2000 error 0.0034 vs float32 source).

use std::sync::OnceLock;

use spektrafilm_math::tetra3d::tetrahedral_interp;

/// Grid size per axis (`33³ = 35,937` nodes).
pub const FRONTIER_LUT_STEPS: usize = 33;

/// Upper optical-density domain per axis (`[0.0, 3.0]` log10 density above white).
pub const FRONTIER_LUT_EMAX: f64 = 3.0;

const FRONTIER_LUT_BYTES: &[u8] = include_bytes!("../../../../data/scanners/frontier_350_rec709.bin");

/// Decoded 33³ Frontier 350/370 linear Rec.709 colour lookup table.
pub struct FrontierColorLut {
    table: Vec<f64>,
    gpu_rgba: Vec<f32>,
}

impl FrontierColorLut {
    /// Lazily decoded singleton LUT shared across CPU and GPU renders.
    pub fn global() -> &'static Self {
        static LUT: OnceLock<FrontierColorLut> = OnceLock::new();
        LUT.get_or_init(Self::decode)
    }

    fn decode() -> Self {
        let total_nodes = FRONTIER_LUT_STEPS * FRONTIER_LUT_STEPS * FRONTIER_LUT_STEPS;
        let expected_bytes = total_nodes * 3 * 2;
        assert_eq!(
            FRONTIER_LUT_BYTES.len(),
            expected_bytes,
            "bundled frontier_350_rec709.bin size mismatch"
        );

        let inv_u16 = 1.0 / 65535.0;
        let mut table = Vec::with_capacity(total_nodes * 3);
        let mut gpu_rgba = Vec::with_capacity(total_nodes * 4);

        for chunk in FRONTIER_LUT_BYTES.chunks_exact(6) {
            let r_s = u16::from_le_bytes([chunk[0], chunk[1]]) as f64 * inv_u16;
            let g_s = u16::from_le_bytes([chunk[2], chunk[3]]) as f64 * inv_u16;
            let b_s = u16::from_le_bytes([chunk[4], chunk[5]]) as f64 * inv_u16;
            let r = r_s * r_s;
            let g = g_s * g_s;
            let b = b_s * b_s;
            table.push(r);
            table.push(g);
            table.push(b);
            gpu_rgba.push(r as f32);
            gpu_rgba.push(g as f32);
            gpu_rgba.push(b as f32);
            gpu_rgba.push(0.0);
        }

        Self { table, gpu_rgba }
    }

    /// Evaluate linear Rec.709 RGB relative to white (`[1, 1, 1]` at `d = [0, 0, 0]`)
    /// for grey-equivalent print optical densities `d` above white.
    ///
    /// Past `FRONTIER_LUT_EMAX` (`3.0` D), clamps the lookup to the table edge and
    /// attenuates luminance smoothly by `10^(-mean(max(d - 3.0, 0)))` so shadows
    /// stay strictly monotone even when the user lowers `black` below `0.001`.
    #[inline]
    pub fn lookup(&self, density: [f64; 3]) -> [f64; 3] {
        let scale_coord = (FRONTIER_LUT_STEPS - 1) as f64 / FRONTIER_LUT_EMAX;
        let qr = (density[0] * scale_coord).clamp(0.0, (FRONTIER_LUT_STEPS - 1) as f64);
        let qg = (density[1] * scale_coord).clamp(0.0, (FRONTIER_LUT_STEPS - 1) as f64);
        let qb = (density[2] * scale_coord).clamp(0.0, (FRONTIER_LUT_STEPS - 1) as f64);
        let mut rgb = tetrahedral_interp(&self.table, FRONTIER_LUT_STEPS, qr, qg, qb);

        let beyond = ((density[0] - FRONTIER_LUT_EMAX).max(0.0)
            + (density[1] - FRONTIER_LUT_EMAX).max(0.0)
            + (density[2] - FRONTIER_LUT_EMAX).max(0.0))
            / 3.0;
        if beyond > 0.0 {
            let atten = 10f64.powf(-beyond);
            rgb[0] *= atten;
            rgb[1] *= atten;
            rgb[2] *= atten;
        }
        rgb
    }

    /// Flat `[r, g, b, 0.0]` f32 buffer for GPU storage upload.
    pub fn gpu_rgba_f32(&self) -> &'static [f32] {
        &Self::global().gpu_rgba
    }
}
