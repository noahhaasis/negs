//! 3D LUT with tetrahedral interpolation.
//!
//! Port of Python `spektrafilm.utils.fast_interp_lut.apply_lut_tetrahedral_3d`
//! (`_tetra_interp_lut_at_3d`), which upstream experimental 28bf883 made the
//! default of `apply_lut_3d`, so it backs `use_enlarger_lut` /
//! `use_scanner_lut` (upstream main used PCHIP, [`crate::pchip3d`]). Each
//! cube cell splits into six tetrahedra along its main diagonal; a query
//! blends the four corners of the one it falls in. No preparation, and
//! monotonic by construction.
//!
//! Layout as in [`crate::pchip3d`]: `lut[i, j, k, c]` is stored row-major as
//! `flat[((i*size + j)*size + k)*3 + c]`, f64 like Python's LUTs. The
//! comparisons (strict `>`, so ties take the later branch) and the order of
//! the additions follow the numba kernel exactly.

#[inline]
fn idx(size: usize, i: usize, j: usize, k: usize, c: usize) -> usize {
    ((i * size + j) * size + k) * 3 + c
}

/// Interpolate one point of a `size³ × 3` LUT. `r`, `g`, `b` are LUT-axis
/// coordinates in `[0, size-1]` (clamped, as Python clamps them).
#[inline(always)]
pub fn tetrahedral_interp(lut: &[f64], size: usize, r: f64, g: f64, b: f64) -> [f64; 3] {
    let (i, fr) = crate::pchip3d::cubic_base_fraction(r, size);
    let (j, fg) = crate::pchip3d::cubic_base_fraction(g, size);
    let (k, fb) = crate::pchip3d::cubic_base_fraction(b, size);
    let (dr, dg, db) = (size * size * 3, size * 3, 3);
    // The tetrahedron: the fractions from largest to smallest, and the two
    // corners between `c000` and `c111` that walking those axes passes.
    let (f, first, second) = if fr > fg {
        if fg > fb {
            ([fr, fg, fb], dr, dr + dg)
        } else if fr > fb {
            ([fr, fb, fg], dr, dr + db)
        } else {
            ([fb, fr, fg], db, dr + db)
        }
    } else if fb > fg {
        ([fb, fg, fr], db, dg + db)
    } else if fb > fr {
        ([fg, fb, fr], dg, dg + db)
    } else {
        ([fg, fr, fb], dg, dr + dg)
    };
    let base = idx(size, i, j, k, 0);
    let corner = |offset: usize| -> [f64; 3] { lut[base + offset..base + offset + 3].try_into().unwrap() };
    let (c000, c1, c2, c111) = (corner(0), corner(first), corner(second), corner(dr + dg + db));
    std::array::from_fn(|c| c000[c] + f[0] * (c1[c] - c000[c]) + f[1] * (c2[c] - c1[c]) + f[2] * (c111[c] - c2[c]))
}

/// A `size³ × 3` LUT over a box of input values: the enlarger's and the
/// scanner's, over film or print densities.
pub struct BoxLut {
    table: Vec<f64>,
    size: usize,
    min: [f64; 3],
    /// LUT cells per unit of input.
    inv: [f64; 3],
}

impl BoxLut {
    /// `table` holds the values at `size` evenly spaced inputs from `min` to
    /// `max` per axis.
    pub fn new(table: Vec<f64>, size: usize, min: [f64; 3], max: [f64; 3]) -> Self {
        let scale = (size - 1) as f64;
        let inv = std::array::from_fn(|c| scale / (max[c] - min[c]));
        Self { table, size, min, inv }
    }

    /// The table at the input `v`.
    #[inline(always)]
    pub fn at(&self, v: [f64; 3]) -> [f64; 3] {
        let [r, g, b] = std::array::from_fn(|c| (v[c] - self.min[c]) * self.inv[c]);
        tetrahedral_interp(&self.table, self.size, r, g, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lut_from(size: usize, f: impl Fn(f64, f64, f64) -> [f64; 3]) -> Vec<f64> {
        let mut data = vec![0.0; size * size * size * 3];
        for i in 0..size {
            for j in 0..size {
                for k in 0..size {
                    let v = f(i as f64, j as f64, k as f64);
                    data[idx(size, i, j, k, 0)..idx(size, i, j, k, 0) + 3].copy_from_slice(&v);
                }
            }
        }
        data
    }

    #[test]
    fn reproduces_affine_functions_and_clamps() {
        // Tetrahedral interpolation is exact for affine functions in every
        // tetrahedron, whichever branch the ordering picks.
        let f = |r: f64, g: f64, b: f64| [0.5 * r - g + 0.25 * b + 1.0, 2.0 * g, -b + 0.1 * r];
        let size = 5;
        let lut = lut_from(size, f);
        for &(r, g, b) in &[
            (0.3, 0.2, 0.1),
            (0.3, 0.1, 0.2),
            (0.1, 0.3, 0.2),
            (0.2, 0.3, 0.1),
            (0.2, 0.1, 0.3),
            (0.1, 0.2, 0.3),
            (2.5, 2.5, 2.5),
            (3.9, 0.0, 1.7),
        ] {
            let got = tetrahedral_interp(&lut, size, r, g, b);
            let want = f(r, g, b);
            for c in 0..3 {
                assert!((got[c] - want[c]).abs() < 1e-12, "({r}, {g}, {b}): {got:?} vs {want:?}");
            }
        }
        // Outside [0, size-1] the coordinates clamp to the faces.
        assert_eq!(tetrahedral_interp(&lut, size, -1.0, 9.0, 4.0), f(0.0, 4.0, 4.0));
    }
}
