use rayon::prelude::*;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::colorspace::mat3_mul_lanes;
use spektrafilm_math::precision::{Scalar, from_f32, from_f64, to_f32, to_f64};
use spektrafilm_math::simd::Madd;
use spektrafilm_math::simd_kernel;
use spektrafilm_math::spectral;
use spektrafilm_math::vmath::{exp2_near, log10_lanes};

use crate::{ComputeBackend, Lut3D};

// Pull in BLAS-src so `cblas_dgemm` is available at link time. The
// provider crate (Accelerate on macOS, OpenBLAS elsewhere) is selected
// in this crate's Cargo.toml.
#[cfg(not(any(target_os = "windows", target_os = "android", target_arch = "wasm32")))]
#[allow(unused_imports)]
use blas_src as _;

use spektrafilm_math::vforce::exp10_inplace;

#[derive(Clone, Copy)]
enum Transpose {
    None,
    Ordinary,
}

/// Single-call dgemm `C[M×N] = A[M×K] · op(B)` in row-major layout.
///
/// We deliberately issue ONE `cblas_dgemm` over the full M rather than
/// splitting M across rayon and dispatching one dgemm per chunk: macOS
/// Accelerate's BLAS is not safe to enter concurrently from multiple
/// threads — concurrent calls corrupt memory and segfault
/// intermittently (reproduced on the scan_film path; latent for every
/// concurrent caller). A single call lets Accelerate parallelise
/// internally and keeps numpy bit-parity, since each output row's
/// K-element dot product was always computed inside one dgemm anyway.
///
/// `trans_b` controls whether B is transposed on the fly; `b` is
/// passed verbatim to BLAS in row-major layout with leading dimension
/// `ldb`.
#[allow(clippy::too_many_arguments)]
fn dgemm_blas(
    a: &[f64],
    b: &[f64],
    c: &mut [f64],
    m: usize,
    n: usize,
    k: usize,
    trans_b: Transpose,
    ldb: i32,
) {
    assert_eq!(a.len(), m * k, "dgemm_blas: a.len() != m*k");
    assert_eq!(c.len(), m * n, "dgemm_blas: c.len() != m*n");
    #[cfg(not(any(target_os = "windows", target_os = "android", target_arch = "wasm32")))]
    unsafe {
        cblas::dgemm(
            cblas::Layout::RowMajor,
            cblas::Transpose::None,
            match trans_b {
                Transpose::None => cblas::Transpose::None,
                Transpose::Ordinary => cblas::Transpose::Ordinary,
            },
            m as i32,
            n as i32,
            k as i32,
            1.0,
            a,
            k as i32,
            b,
            ldb,
            0.0,
            c,
            n as i32,
        );
    }
    #[cfg(any(target_os = "windows", target_os = "android", target_arch = "wasm32"))]
    {
        let _ = ldb;
        c.par_chunks_exact_mut(n).enumerate().for_each(|(row, crow)| {
            for col in 0..n {
                let mut sum = 0.0f64;
                for kk in 0..k {
                    let bv = match trans_b {
                        Transpose::None => b[kk * n + col],
                        Transpose::Ordinary => b[col * k + kk],
                    };
                    sum += a[row * k + kk] * bv;
                }
                crow[col] = sum;
            }
        });
    }
}

/// Pixels the CPU's print and scan kernels take side by side.
pub const LANES: usize = 16;

/// Values (whole blocks of pixels) one parallel task takes.
pub const SPAN: usize = 3 * LANES * 256;

/// [`LANES`] pixels' three values, channel by channel.
pub type Block = [[f64; LANES]; 3];

/// Up to [`LANES`] interleaved pixels; the lanes past the last one are 0.
#[inline(always)]
pub fn load_block(px: &[Scalar]) -> Block {
    let mut d = [[0.0; LANES]; 3];
    for (i, p) in px.chunks_exact(3).take(LANES).enumerate() {
        for c in 0..3 {
            d[c][i] = to_f64(p[c]);
        }
    }
    d
}

/// The pixels of `d` back into `px`, as many as it holds.
#[inline(always)]
pub fn store_block(px: &mut [Scalar], d: &Block) {
    for (i, p) in px.chunks_exact_mut(3).take(LANES).enumerate() {
        for c in 0..3 {
            p[c] = from_f64(d[c][i]);
        }
    }
}

/// `Σ_wl 10^-(density · channel_density + base) · illuminant · proj`: the
/// integral of printing (`proj` is the paper's sensitivity) and of scanning
/// (the CMFs). A NaN light counts as 0.
///
/// Nothing is kept per pixel and wavelength but `2^x`: base density and
/// illuminant fold into one weight per wavelength and channel, the power is a
/// polynomial, and [`LANES`] pixels run through both in SIMD lanes.
pub struct SpectralIntegral {
    /// Per wavelength: `-log2(10) · channel_density`, then the weights.
    coef: Vec<[f64; 6]>,
    /// The largest `|density|` the polynomial takes; negative: none.
    limit: f64,
    /// The inputs, for the pixels past `limit`.
    channel_density: Vec<[f64; 3]>,
    base_density: Vec<f64>,
    illuminant: Vec<f64>,
    proj: Vec<[f64; 3]>,
}

impl SpectralIntegral {
    /// Over the wavelengths all three of `channel_density`, `illuminant` and
    /// `proj` cover. A `base_density` shorter than that is ignored.
    pub fn new(channel_density: &[[f64; 3]], base_density: &[f64], illuminant: &[f64], proj: &[[f64; 3]]) -> Self {
        let n_wl = channel_density.len().min(illuminant.len()).min(proj.len());
        let has_base = !base_density.is_empty() && base_density.len() >= n_wl;
        let mut widest = 0.0f64;
        let mut finite = true;
        let coef = (0..n_wl)
            .map(|w| {
                let cd = channel_density[w];
                let base = if has_base { base_density[w] } else { 0.0 };
                // Such a wavelength's light is NaN for every pixel.
                if cd.iter().chain([&base, &illuminant[w]]).any(|v| v.is_nan()) {
                    return [0.0; 6];
                }
                let weight = 10f64.powf(-base) * illuminant[w];
                let k = cd.map(|v| -(v * std::f64::consts::LOG2_10));
                let weights = proj[w].map(|v| weight * v);
                let span: f64 = k.iter().map(|v| v.abs()).sum();
                finite &= span.is_finite() && weights.iter().all(|v| v.is_finite());
                widest = widest.max(span);
                [k[0], k[1], k[2], weights[0], weights[1], weights[2]]
            })
            .collect();
        // Up to `limit` the power of two stays within 2^±1000.
        let limit = if !finite {
            -1.0
        } else if widest > 1e-290 {
            1000.0 / widest
        } else {
            1e290
        };
        Self {
            coef,
            limit,
            channel_density: channel_density[..n_wl].to_vec(),
            base_density: if has_base { base_density[..n_wl].to_vec() } else { Vec::new() },
            illuminant: illuminant[..n_wl].to_vec(),
            proj: proj[..n_wl].to_vec(),
        }
    }

    /// Room for [`Self::integrate`]'s intermediate, one per task.
    pub fn scratch(&self) -> Vec<[f64; LANES]> {
        vec![[0.0; LANES]; self.coef.len()]
    }

    /// The three integrals of each pixel's densities `d`; `t` is from
    /// [`Self::scratch`].
    #[inline(always)]
    pub fn integrate<M: Madd>(&self, d: &Block, t: &mut [[f64; LANES]]) -> Block {
        const HALF: usize = LANES / 2;
        // All the powers, then all the sums: one loop doing both runs out of
        // vector registers, and so do sixteen pixels' sums at once.
        for (t, k) in t.iter_mut().zip(&self.coef) {
            for i in 0..LANES {
                t[i] = exp2_near::<M>(M::f64(d[2][i], k[2], M::f64(d[1][i], k[1], d[0][i] * k[0])));
            }
        }
        let mut out = [[0.0; LANES]; 3];
        for half in [0, HALF] {
            let mut sums = [[0.0; HALF]; 3];
            for (t, k) in t.iter().zip(&self.coef) {
                let v: &[f64; HALF] = t[half..half + HALF].try_into().unwrap();
                for (sum, &weight) in sums.iter_mut().zip(&k[3..]) {
                    for i in 0..HALF {
                        sum[i] = M::f64(v[i], weight, sum[i]);
                    }
                }
            }
            for (out, sum) in out.iter_mut().zip(&sums) {
                out[half..half + HALF].copy_from_slice(sum);
            }
        }
        let mut within = true;
        for v in d.as_flattened() {
            within &= v.abs() <= self.limit;
        }
        if !within {
            self.integrate_exact(d, &mut out);
        }
        out
    }

    /// The pixels the polynomial doesn't take (NaN, infinite, far out of
    /// range), wavelength by wavelength with libm.
    #[cold]
    fn integrate_exact(&self, d: &Block, out: &mut Block) {
        for i in 0..LANES {
            if (0..3).all(|c| d[c][i].abs() <= self.limit) {
                continue;
            }
            let mut sum = [0.0f64; 3];
            for (w, cd) in self.channel_density.iter().enumerate() {
                let mut density = d[0][i] * cd[0] + d[1][i] * cd[1] + d[2][i] * cd[2];
                if let Some(base) = self.base_density.get(w) {
                    density += base;
                }
                let light = 10f64.powf(-density) * self.illuminant[w];
                let light = if light.is_nan() { 0.0 } else { light };
                for (sum, weight) in sum.iter_mut().zip(self.proj[w]) {
                    *sum += light * weight;
                }
            }
            for c in 0..3 {
                out[c][i] = sum[c];
            }
        }
    }
}

/// The printing integral to `log_raw`: normalised, preflash added, as
/// `log10(max(·, 0) + 1e-10)`.
#[inline(always)]
pub fn print_log_block<M: Madd>(raw: &mut Block, factor: f64, preflash: [f64; 3]) {
    for (v, preflash) in raw.iter_mut().zip(preflash) {
        for x in v.iter_mut() {
            *x = (*x * factor + preflash).max(0.0) + 1e-10;
        }
        log10_lanes::<M, LANES>(v);
    }
}

/// The scanning integral to the XYZ Python passes on,
/// `10^log10(max(xyz / normalization, 0) + 1e-10)` without the roundtrip,
/// which gives the same number to the last bit or two.
#[inline(always)]
pub fn scan_xyz_block(xyz: &mut Block, inv_normalization: f64) {
    for x in xyz.as_flattened_mut() {
        *x = (*x * inv_normalization).max(0.0) + 1e-10;
    }
}

/// The CMFs as rows of `[x̄, ȳ, z̄]`, from the f64 constants: the f32 ones
/// drop about 7 digits a sample.
pub fn cmf_rows() -> [[f64; 3]; spectral::N_WAVELENGTHS] {
    std::array::from_fn(|w| [spectral::CMF_X_F64[w], spectral::CMF_Y_F64[w], spectral::CMF_Z_F64[w]])
}

#[inline(always)]
fn print_body<M: Madd>(integral: &SpectralIntegral, factor: f64, preflash: [f64; 3], src: &[Scalar], dst: &mut [Scalar]) {
    let mut scratch = integral.scratch();
    for (src, dst) in src.chunks(3 * LANES).zip(dst.chunks_mut(3 * LANES)) {
        let mut d = integral.integrate::<M>(&load_block(src), &mut scratch);
        print_log_block::<M>(&mut d, factor, preflash);
        store_block(dst, &d);
    }
}
simd_kernel!(fn print_span(integral: &SpectralIntegral, factor: f64, preflash: [f64; 3], src: &[Scalar], dst: &mut [Scalar]) = print_body);

#[inline(always)]
fn scan_body<M: Madd>(integral: &SpectralIntegral, inv_normalization: f64, cat: &[[f64; 3]; 3], xyz_to_rgb: &[[f64; 3]; 3], src: &[Scalar], dst: &mut [Scalar]) {
    let mut scratch = integral.scratch();
    for (src, dst) in src.chunks(3 * LANES).zip(dst.chunks_mut(3 * LANES)) {
        let mut d = integral.integrate::<M>(&load_block(src), &mut scratch);
        scan_xyz_block(&mut d, inv_normalization);
        // Two matrices in sequence, as `colour.XYZ_to_RGB` applies them.
        mat3_mul_lanes(cat, &mut d);
        mat3_mul_lanes(xyz_to_rgb, &mut d);
        store_block(dst, &d);
    }
}
simd_kernel!(fn scan_span(integral: &SpectralIntegral, inv_normalization: f64, cat: &[[f64; 3]; 3], xyz_to_rgb: &[[f64; 3]; 3], src: &[Scalar], dst: &mut [Scalar]) = scan_body);

pub struct CpuBackend;

impl ComputeBackend for CpuBackend {
    fn colorspace_convert(&self, img: &ImageBuf, matrix: &[[f32; 3]; 3]) -> ImageBuf {
        let m: [[Scalar; 3]; 3] = [
            [
                from_f32(matrix[0][0]),
                from_f32(matrix[0][1]),
                from_f32(matrix[0][2]),
            ],
            [
                from_f32(matrix[1][0]),
                from_f32(matrix[1][1]),
                from_f32(matrix[1][2]),
            ],
            [
                from_f32(matrix[2][0]),
                from_f32(matrix[2][1]),
                from_f32(matrix[2][2]),
            ],
        ];
        let mut out = img.clone();
        out.par_pixels_mut().for_each(|px| {
            let r = px[0];
            let g = px[1];
            let b = px[2];
            px[0] = m[0][0] * r + m[0][1] * g + m[0][2] * b;
            px[1] = m[1][0] * r + m[1][1] * g + m[1][2] * b;
            px[2] = m[2][0] * r + m[2][1] * g + m[2][2] * b;
        });
        out
    }

    fn cctf_encode_srgb(&self, img: &ImageBuf) -> ImageBuf {
        let mut out = img.clone();
        out.data
            .par_iter_mut()
            .for_each(|v| *v = spektrafilm_math::precision::srgb_encode(*v));
        out
    }

    fn cctf_decode_srgb(&self, img: &ImageBuf) -> ImageBuf {
        let mut out = img.clone();
        out.data
            .par_iter_mut()
            .for_each(|v| *v = spektrafilm_math::precision::srgb_decode(*v));
        out
    }

    fn gaussian_blur(&self, img: &ImageBuf, sigma: f32) -> ImageBuf {
        if sigma <= 0.0 {
            return img.clone();
        }
        spektrafilm_math::gaussian::gaussian_blur(img, sigma)
    }

    fn gaussian_blur_owned(&self, img: ImageBuf, sigma: f32) -> ImageBuf {
        spektrafilm_math::gaussian::gaussian_blur_owned(img, sigma)
    }

    fn table_lookup(&self, img: &ImageBuf, table_x: &[f32], table_y: &[[f32; 3]]) -> ImageBuf {
        let mut out = img.clone();
        out.par_pixels_mut().for_each(|px| {
            for c in 0..3 {
                let y_col: Vec<f32> = table_y.iter().map(|row| row[c]).collect();
                px[c] = from_f32(spektrafilm_math::interp::interp_1d(
                    table_x,
                    &y_col,
                    to_f32(px[c]),
                ));
            }
        });
        out
    }

    fn lut3d_interp(&self, img: &ImageBuf, lut: &Lut3D) -> ImageBuf {
        let mut out = img.clone();
        let size = lut.size as usize;
        out.par_pixels_mut().for_each(|px| {
            let rgb = spektrafilm_math::lut::trilinear_3d(
                &lut.data,
                size,
                to_f32(px[0]),
                to_f32(px[1]),
                to_f32(px[2]),
            );
            px[0] = from_f32(rgb[0]);
            px[1] = from_f32(rgb[1]);
            px[2] = from_f32(rgb[2]);
        });
        out
    }

    fn print_spectral(
        &self,
        density_cmy: &ImageBuf,
        channel_density: &[[f64; 3]],
        base_density: &[f64],
        illuminant: &[f64],
        sensitivity: &[[f64; 3]],
        normalization_factor: f64,
        preflash: [f64; 3],
    ) -> ImageBuf {
        let integral = SpectralIntegral::new(channel_density, base_density, illuminant, sensitivity);
        let mut out = ImageBuf::new(density_cmy.width, density_cmy.height);
        out.data.par_chunks_mut(SPAN).zip(density_cmy.data.par_chunks(SPAN)).for_each(|(dst, src)| {
            print_span(&integral, normalization_factor, preflash, src, dst);
        });
        out
    }

    fn scan_spectral(
        &self,
        density_cmy: &ImageBuf,
        channel_density: &[[f64; 3]],
        base_density: &[f64],
        illuminant: &[f64],
        normalization: f64,
        cat: &[[f64; 3]; 3],
        xyz_to_rgb: &[[f64; 3]; 3],
    ) -> ImageBuf {
        let integral = SpectralIntegral::new(channel_density, base_density, illuminant, &cmf_rows());
        let inv_normalization = 1.0 / normalization;
        let mut out = ImageBuf::new(density_cmy.width, density_cmy.height);
        out.data.par_chunks_mut(SPAN).zip(density_cmy.data.par_chunks(SPAN)).for_each(|(dst, src)| {
            scan_span(&integral, inv_normalization, cat, xyz_to_rgb, src, dst);
        });
        out
    }

    fn name(&self) -> &str {
        "CPU (rayon)"
    }
}

/// Tiled spectral integration shared by the print and scan CPU paths.
///
/// For each pixel: `proj · (10^(-(density·channel_densityᵀ + base)) · illuminant)`,
/// i.e. GEMM(density, channel_densityᵀ) → `10^(-…)·illuminant` (NaN→0) →
/// GEMM(·, proj). Returns the projected `n_pix × 3` buffer (XYZ via the CMFs,
/// or raw via the print sensitivity).
///
/// Tiles over pixels so the `tile × n_wl` spectral intermediate stays bounded —
/// the full `n_pix × n_wl` buffer is ~15 GB at 24 MP and thrashes swap. BLAS is
/// internally threaded so tiles run sequentially with no throughput loss, and
/// the vForce passes still parallelise within each tile. Bit-identical to the
/// untiled version (each output pixel is computed independently).
#[allow(clippy::too_many_arguments)]
fn spectral_to_proj_tiled(
    density_f64: &[f64],
    cd_flat: &[f64],
    base_density: &[f64],
    has_base: bool,
    illuminant: &[f64],
    proj_flat: &[f64],
    n_pix: usize,
    n_wl: usize,
) -> Vec<f64> {
    // ~256K px/tile → 256K × 81 × 8 B ≈ 170 MB spectral scratch, reused.
    const TILE: usize = 1 << 18;
    const ROWS_PER_TASK: usize = 4096;
    let mut out = vec![0.0f64; n_pix * 3];
    let mut spectral = vec![0.0f64; TILE.min(n_pix.max(1)) * n_wl];
    let mut start = 0;
    while start < n_pix {
        let tpx = (n_pix - start).min(TILE);
        let spec = &mut spectral[..tpx * n_wl];
        // GEMM 1: spec [tpx × n_wl] = density [tpx × 3] · channel_densityᵀ [3 × n_wl]
        dgemm_blas(
            &density_f64[start * 3..(start + tpx) * 3],
            cd_flat,
            spec,
            tpx,
            n_wl,
            3,
            Transpose::Ordinary,
            3,
        );
        // Three-pass vForce: -(d + base) → 10^x → ×illuminant (NaN→0).
        spec.par_chunks_mut(ROWS_PER_TASK * n_wl).for_each(|chunk| {
            if has_base {
                for row in chunk.chunks_exact_mut(n_wl) {
                    for wl in 0..n_wl {
                        row[wl] = -(row[wl] + base_density[wl]);
                    }
                }
            } else {
                for v in chunk.iter_mut() {
                    *v = -*v;
                }
            }
            exp10_inplace(chunk);
            for row in chunk.chunks_exact_mut(n_wl) {
                for wl in 0..n_wl {
                    let t = row[wl] * illuminant[wl];
                    row[wl] = if t.is_nan() { 0.0 } else { t };
                }
            }
        });
        // GEMM 2: out [tpx × 3] = spec [tpx × n_wl] · proj [n_wl × 3]
        dgemm_blas(
            spec,
            proj_flat,
            &mut out[start * 3..(start + tpx) * 3],
            tpx,
            3,
            n_wl,
            Transpose::None,
            3,
        );
        start += tpx;
    }
    out
}

// The three functions below integrate through BLAS, bit for bit what numpy
// gives. CPU renders use `SpectralIntegral` instead; these remain for numbers
// GPU users get (the colour reference, the lab scanner's meter, the GPU
// backends' fallbacks), which must not move.

/// Same spectral-integration core as `scan_spectral_cpu`, but stops at
/// `log_xyz = log10(max(xyz / normalization, 0) + 1e-10)` — i.e. it
/// mirrors Python's `cmy_to_log_xyz` *exactly*. Used to build the
/// scanner LUT (tetrahedral) so the interpolated function is the same one
/// Python interpolates (not the post-`10^x`-CAT-matrix surface, which
/// would diverge sub-LSB from Python's output).
///
/// Returns a flat `n_pix × 3` f64 row-major buffer of log10 XYZ values.
pub fn scan_log_xyz_cpu(
    density_cmy: &ImageBuf,
    channel_density: &[[f64; 3]],
    base_density: &[f64],
    illuminant: &[f64],
    normalization: f64,
) -> Vec<f64> {
    let n_wl = channel_density
        .len()
        .min(illuminant.len())
        .min(spectral::N_WAVELENGTHS);
    let has_base = !base_density.is_empty() && base_density.len() >= n_wl;
    let n_pix = (density_cmy.width as usize) * (density_cmy.height as usize);

    let density_f64: Vec<f64> = density_cmy.data.par_iter().map(|&v| v as f64).collect();
    let cd_flat: Vec<f64> = channel_density[..n_wl]
        .iter()
        .flat_map(|r| [r[0], r[1], r[2]])
        .collect();
    let mut cmf_flat = Vec::with_capacity(n_wl * 3);
    for wl in 0..n_wl {
        cmf_flat.push(spectral::CMF_X_F64[wl]);
        cmf_flat.push(spectral::CMF_Y_F64[wl]);
        cmf_flat.push(spectral::CMF_Z_F64[wl]);
    }
    let mut xyz_flat = spectral_to_proj_tiled(
        &density_f64,
        &cd_flat,
        base_density,
        has_base,
        illuminant,
        &cmf_flat,
        n_pix,
        n_wl,
    );

    // Final step — exactly Python's `np.log10(np.fmax(xyz, 0.0) + 1e-10)`
    // where `xyz` is the post-normalisation value. No 10^x roundtrip
    // here: the LUT stores log_xyz, the consumer applies 10^x once
    // post-interpolation.
    let inv_norm = 1.0 / normalization;
    xyz_flat.par_iter_mut().for_each(|v| {
        let after_norm = *v * inv_norm;
        *v = (after_norm.max(0.0) + 1e-10).log10();
    });
    xyz_flat
}

/// CPU spectral scanning: print/film density → final RGB via spectral
/// integration. BLAS-backed GEMMs for numpy parity (same Accelerate
/// BLAS that numpy uses on macOS).
///
/// Algorithm:
///   1. density_spectral = density_cmy @ channel_density.T + base_density
///   2. light             = 10^(-density_spectral) * illuminant   (NaN → 0)
///   3. xyz               = light @ CMF                            (CMF = [n_wl × 3] of X,Y,Z)
///   4. rgb               = (xyz / normalization) @ xyz_to_rgb.T
pub fn scan_spectral_cpu(
    density_cmy: &ImageBuf,
    channel_density: &[[f64; 3]],
    base_density: &[f64],
    illuminant: &[f64],
    normalization: f64,
    cat: &[[f64; 3]; 3],
    xyz_to_rgb: &[[f64; 3]; 3],
) -> ImageBuf {
    let n_wl = channel_density
        .len()
        .min(illuminant.len())
        .min(spectral::N_WAVELENGTHS);
    let has_base = !base_density.is_empty() && base_density.len() >= n_wl;
    let n_pix = (density_cmy.width as usize) * (density_cmy.height as usize);

    // ── density_spectral = density_cmy @ channel_density.T + base_density
    // Promote density_cmy to f64 directly — never round-trip through
    // f32, even with Scalar=f64 (`to_f32(v) as f64` quietly narrows).
    // The `as f64` conversion is per-element and embarrassingly parallel;
    // the prior serial collect ran ~60M conversions on one core.
    // ── xyz = (10^(-(density·channel_densityᵀ + base)) · illuminant) @ CMF.
    // Use f64 CMF constants — the f32 ones drop ~7 digits per sample and
    // accumulate ~5e-6 of drift after the 81-wavelength reduction. The
    // spectral integration is tiled (see `spectral_to_proj_tiled`) so the
    // intermediate stays bounded at high resolution.
    let density_f64: Vec<f64> = density_cmy.data.par_iter().map(|&v| v as f64).collect();
    let cd_flat: Vec<f64> = channel_density[..n_wl]
        .iter()
        .flat_map(|r| [r[0], r[1], r[2]])
        .collect();
    let mut cmf_flat = Vec::with_capacity(n_wl * 3);
    for wl in 0..n_wl {
        cmf_flat.push(spectral::CMF_X_F64[wl]);
        cmf_flat.push(spectral::CMF_Y_F64[wl]);
        cmf_flat.push(spectral::CMF_Z_F64[wl]);
    }
    let mut xyz_flat = spectral_to_proj_tiled(
        &density_f64,
        &cd_flat,
        base_density,
        has_base,
        illuminant,
        &cmf_flat,
        n_pix,
        n_wl,
    );

    // Python's `_density_to_rgb` does:
    //   log_xyz = log10(max(xyz/norm, 0) + 1e-10)
    //   xyz_again = 10**log_xyz
    //   rgb = colour.XYZ_to_RGB(xyz_again, ...)
    // The log/exp roundtrip introduces a small but reproducible
    // precision noise — `10**log10(x + 1e-10)` ≠ `x` after f64
    // arithmetic. We replicate it bit-for-bit so the residual error
    // at the final stage matches numpy.
    // Fuse the normalization log/exp roundtrip with the per-pixel CAT
    // multiply. xyz_flat is interleaved [X,Y,Z]; one parallel chunk
    // per pixel handles all three components, replacing two serial
    // passes (3·n_pix scalar log10+powf, then 9·n_pix muls).
    let inv_norm = 1.0 / normalization;
    xyz_flat.par_chunks_exact_mut(3).for_each(|px| {
        let mut tmp = [0.0f64; 3];
        for k in 0..3 {
            let after_norm = px[k] * inv_norm;
            let log_xyz = (after_norm.max(0.0) + 1e-10).log10();
            tmp[k] = 10.0f64.powf(log_xyz);
        }
        // Apply CAT (xyz_adapted = cat @ xyz). Python's `colour.XYZ_to_RGB`
        // calls `vecmul(M_CAT, XYZ)` and `vecmul(matrix_XYZ_to_RGB, ...)`
        // as two sequential matmuls; collapsing loses ~1 ULP per output.
        px[0] = cat[0][0] * tmp[0] + cat[0][1] * tmp[1] + cat[0][2] * tmp[2];
        px[1] = cat[1][0] * tmp[0] + cat[1][1] * tmp[1] + cat[1][2] * tmp[2];
        px[2] = cat[2][0] * tmp[0] + cat[2][1] * tmp[1] + cat[2][2] * tmp[2];
    });

    // ── rgb = xyz_adapted @ xyz_to_rgb.T
    let xyz_to_rgb_flat: Vec<f64> = xyz_to_rgb.iter().flat_map(|r| [r[0], r[1], r[2]]).collect();
    let mut rgb_flat = vec![0.0f64; n_pix * 3];
    dgemm_blas(
        &xyz_flat,
        &xyz_to_rgb_flat,
        &mut rgb_flat,
        n_pix,
        3,
        3,
        Transpose::Ordinary,
        3,
    );

    let mut rgb = ImageBuf::new(density_cmy.width, density_cmy.height);
    rgb.data
        .par_iter_mut()
        .zip(rgb_flat.par_iter())
        .for_each(|(dst, &src)| *dst = from_f64(src));
    rgb
}

/// CPU spectral printing: film density → print log-exposure via spectral integration.
/// All inputs are f64 for Python parity. Uses BLAS GEMM for the two
/// reductions, matching numpy's einsum bit-for-bit on macOS Accelerate.
///
/// Algorithm (mirrors `spektrafilm/model/emulsion.py:compute_density_spectral`
/// + `spektrafilm/utils/conversions.py:density_to_light` + the
/// `einsum("ijk,kl->ijl", light, sensitivity)` in `printing.py`):
///   1. density_spectral = density_cmy @ channel_density.T + base_density
///   2. light             = 10^(-density_spectral) * illuminant   (NaN → 0)
///   3. raw               = light @ sensitivity
///   4. output            = log10(max(raw * normalization, 0) + 1e-10)
pub fn print_spectral_cpu(
    density_cmy: &ImageBuf,
    channel_density: &[[f64; 3]],
    base_density: &[f64],
    illuminant: &[f64],
    sensitivity: &[[f64; 3]],
    normalization_factor: f64,
    preflash: [f64; 3],
) -> ImageBuf {
    let n_wl = channel_density
        .len()
        .min(illuminant.len())
        .min(sensitivity.len());
    let has_base = !base_density.is_empty() && base_density.len() >= n_wl;
    let n_pix = (density_cmy.width as usize) * (density_cmy.height as usize);

    // density_cmy stored as Scalar (interleaved RGB). Promote to f64
    // directly — `to_f32(v) as f64` quietly round-trips through f32
    // even with Scalar=f64 and was the seed of ~1e-9 print drift.
    let density_f64: Vec<f64> = density_cmy.data.par_iter().map(|&v| v as f64).collect();

    // channel_density: Vec<[f64; 3]> is already row-major [n_wl × 3].
    // For the GEMM density_cmy @ channel_density.T we pass TransB so BLAS
    // transposes channel_density on the fly.
    let cd_flat: Vec<f64> = channel_density[..n_wl]
        .iter()
        .flat_map(|r| [r[0], r[1], r[2]])
        .collect();

    // raw [n_pix × 3] = (10^(-(density·channel_densityᵀ + base)) · illuminant) @ sensitivity.
    // Tiled over pixels so the [tile × n_wl] spectral intermediate stays bounded
    // at high resolution (see `spectral_to_proj_tiled`).
    let sens_flat: Vec<f64> = sensitivity[..n_wl]
        .iter()
        .flat_map(|r| [r[0], r[1], r[2]])
        .collect();
    let raw_flat = spectral_to_proj_tiled(
        &density_f64,
        &cd_flat,
        base_density,
        has_base,
        illuminant,
        &sens_flat,
        n_pix,
        n_wl,
    );

    // Apply normalization, add the constant preflash exposure, then
    // log10(max(., 0) + 1e-10), in parallel. Preflash is a per-channel
    // constant broadcast over every pixel (Python `raw += preflash`); adding
    // it here — before the inner log10 — bakes it into LUT nodes when this
    // path generates a print LUT, matching upstream `_film_cmy_to_print_log_raw`.
    let mut output = ImageBuf::new(density_cmy.width, density_cmy.height);
    output
        .data
        .par_chunks_exact_mut(3)
        .zip(raw_flat.par_chunks_exact(3))
        .for_each(|(dst, src)| {
            for c in 0..3 {
                let v = src[c] * normalization_factor + preflash[c];
                dst[c] = from_f64((v.max(0.0) + 1e-10).log10());
            }
        });
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use spektrafilm_math::precision::{srgb_decode, srgb_encode};

    #[test]
    fn test_srgb_roundtrip() {
        for &v in &[0.0_f64, 0.001, 0.01, 0.1, 0.5, 0.9, 1.0] {
            let s = from_f64(v);
            let encoded = srgb_encode(s);
            let decoded = srgb_decode(encoded);
            assert!(
                (s - decoded).abs() < from_f64(1e-5),
                "roundtrip failed for {v}: got {decoded}"
            );
        }
    }

    /// Densities for `n` pixels, with values past the polynomial's range,
    /// infinities and NaN among them.
    fn densities(n: usize) -> ImageBuf {
        let odd = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e6, -1e6, 0.0, -0.0, 40.0];
        let data = (0..3 * n)
            .map(|i| from_f64(if i % 23 == 7 { odd[i / 23 % odd.len()] } else { (i * 37 % 101) as f64 / 33.0 - 0.1 }))
            .collect();
        ImageBuf::from_data(n as u32, 1, data)
    }

    /// The same to rounding: the references sum in BLAS's order.
    fn assert_close(got: &[Scalar], want: &[Scalar], what: &str) {
        let tolerance = if size_of::<Scalar>() == 8 { 1e-12 } else { 3e-7 };
        for (i, (&a, &b)) in got.iter().zip(want).enumerate() {
            let (a, b) = (to_f64(a), to_f64(b));
            let same = a == b || (a.is_nan() && b.is_nan()) || (a - b).abs() <= tolerance * b.abs().max(1.0);
            assert!(same, "{what}, value {i}: {a:e} != {b:e}");
        }
    }

    #[test]
    fn the_spectral_kernels_match_the_reference_integration() {
        use spektrafilm_math::simd::Unfused;
        let n_wl = spectral::N_WAVELENGTHS;
        let cd: Vec<[f64; 3]> = (0..n_wl)
            .map(|w| std::array::from_fn(|c| 0.5 + 0.5 * ((w + 20 * c) as f64 / 13.0).sin()))
            .collect();
        let base: Vec<f64> = (0..n_wl).map(|w| 0.05 + w as f64 / 400.0).collect();
        let light: Vec<f64> = (0..n_wl).map(|w| 1.0 + (w as f64 / 9.0).cos()).collect();
        let sensitivity: Vec<[f64; 3]> = cd.iter().map(|c| c.map(|v| v * 0.02)).collect();
        let normalization = light.iter().zip(cmf_rows()).map(|(l, c)| l * c[1]).sum::<f64>();
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let matrix = [[3.24, -1.54, -0.5], [-0.97, 1.88, 0.04], [0.06, -0.2, 1.06]];
        let preflash = [0.0, 0.01, 0.02];
        for n in [1, 5, 16, 17, 400] {
            let img = densities(n);
            let want = print_spectral_cpu(&img, &cd, &base, &light, &sensitivity, 0.7, preflash);
            let got = CpuBackend.print_spectral(&img, &cd, &base, &light, &sensitivity, 0.7, preflash);
            assert_close(&got.data, &want.data, "print");
            let integral = SpectralIntegral::new(&cd, &base, &light, &sensitivity);
            let mut unfused = vec![from_f64(0.0); 3 * n];
            print_body::<Unfused>(&integral, 0.7, preflash, &img.data, &mut unfused);
            assert_close(&unfused, &want.data, "print, unfused");

            let want = scan_spectral_cpu(&img, &cd, &base, &light, normalization, &identity, &matrix);
            let got = CpuBackend.scan_spectral(&img, &cd, &base, &light, normalization, &identity, &matrix);
            assert_close(&got.data, &want.data, "scan");
            let integral = SpectralIntegral::new(&cd, &base, &light, &cmf_rows());
            scan_body::<Unfused>(&integral, 1.0 / normalization, &identity, &matrix, &img.data, &mut unfused);
            assert_close(&unfused, &want.data, "scan, unfused");
        }
    }

    #[test]
    fn test_colorspace_convert_identity() {
        let identity = [[1.0_f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let img = ImageBuf::from_data(
            2,
            1,
            vec![
                from_f64(0.2),
                from_f64(0.4),
                from_f64(0.6),
                from_f64(0.8),
                from_f64(0.1),
                from_f64(0.3),
            ],
        );
        let backend = CpuBackend;
        let out = backend.colorspace_convert(&img, &identity);
        assert_eq!(img.data, out.data);
    }
}
