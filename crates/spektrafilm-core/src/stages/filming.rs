/// Filming stage: expose the digital image onto virtual film.
///
/// Full Hanatos2025 path: RGB → XYZ → xy chromaticity → tc coordinates →
/// 2D LUT lookup (spectra × sensitivity) → per-channel film raw exposure.
use rayon::prelude::*;
use spektrafilm_gpu::ComputeBackend;
use spektrafilm_math::colorspace::{self, RgbColourspace};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{Scalar, from_f32, from_f64, to_f32, to_f64};
use spektrafilm_math::spectral::TcLut;
use web_time::Instant;

use crate::params::RuntimeParams;
use crate::profile::Profile;

fn stage_timings_enabled() -> bool {
    std::env::var_os("SPEKTRAFILM_STAGE_TIMINGS").is_some()
}

fn print_stage_timing(enabled: bool, stage: &str, start: Instant) {
    if enabled {
        eprintln!("stage {stage}: {} ms", start.elapsed().as_millis());
    }
}

/// `2^x` in f32, computed in f64 and rounded once. The f32 libm functions
/// differ by an ulp between platforms (MSVC vs Apple), and an exposure scale
/// one ulp off shifts every pixel of the image. The f64 result is far more
/// accurate than an f32 ulp, so it rounds to the same f32 everywhere. Apple's
/// `powf(2, x)` is not always correctly rounded either: on macOS the scale
/// moves by one ulp for about 0.6% of exposures. The auto-exposure scale is
/// rounded from f64 the same way.
fn exp2_f32(x: f32) -> f32 {
    (x as f64).exp2() as f32
}

/// Compute pixel size in micrometers from film format and image dimensions.
pub fn pixel_size_um(film_format_mm: f32, width: u32, height: u32) -> f32 {
    film_format_mm * 1000.0 / width.max(height) as f32
}

/// The pixel size the grain model sees, in f64 as upstream computes it: the
/// particle counts scale with its square.
pub fn grain_pixel_size_um(params: &RuntimeParams, width: u32, height: u32) -> f64 {
    params.camera.film_format_mm as f64 * 1000.0 / width.max(height) as f64
}


/// The auto-exposure metering frame: upstream's `_compute_small_preview`
/// (`runtime/services/resize.py`), which `ResizingService.crop_and_rescale`
/// takes from the full frame before any crop or resize, so the metered
/// exposure doesn't move with the crop or the working size. Frames with a
/// long side above 256 px go through `skimage.transform.rescale(order=0)`:
/// the output size rounds half to even, a Gaussian anti-aliasing filter of
/// `σ = (factor − 1)/2` per axis (`scipy.ndimage`, mirror edges, 4σ radius)
/// runs before the nearest-neighbour sampling, and the result is clipped to
/// the input's range. The filter is only evaluated at the sampled pixels.
pub fn metering_preview(image: &ImageBuf) -> ImageBuf {
    metering_preview_with_matrix(image, None)
}

/// [`metering_preview`], optionally applying a 3×3 linear white-balance matrix
/// per pixel (`f64 -> f32`) as source pixels are read, bit-identical to
/// applying [`spektrafilm_io::apply_wb_image`] first without allocating a full
/// copy.
pub fn metering_preview_with_matrix(image: &ImageBuf, matrix: Option<[[f64; 3]; 3]>) -> ImageBuf {
    const MAX_SIZE: f64 = 256.0;
    let (w, h) = (image.width as usize, image.height as usize);
    let max_dim = w.max(h);
    if max_dim as f64 <= MAX_SIZE {
        return match matrix {
            Some(m) => spektrafilm_io::applied_wb_image(image, &m),
            None => image.clone(),
        };
    }
    let scale = MAX_SIZE / max_dim as f64;
    let out_dim = |dim: usize| ((scale * dim as f64).round_ties_even() as usize).max(1);
    let (out_w, out_h) = (out_dim(w), out_dim(h));
    // scipy `zoom(grid_mode=True, order=0)`: the source of output `o` is
    // `floor((o + 0.5)·in/out − 0.5 + 0.5)`.
    let axis = |out: usize, dim: usize| -> (Vec<usize>, Vec<f64>) {
        let zoom = dim as f64 / out as f64;
        let index = (0..out)
            .map(|o| {
                let cc = (o as f64 + 0.5) * zoom - 0.5;
                mirror_index((cc + 0.5).floor() as isize, dim)
            })
            .collect();
        (index, gaussian_kernel(((zoom - 1.0) / 2.0).max(0.0)))
    };
    let (rows, row_kernel) = axis(out_h, h);
    let (cols, col_kernel) = axis(out_w, w);
    // Axis 0 (rows) at the sampled rows, every column, accumulated row-major
    // for sequential memory access while preserving the exact per-channel
    // floating-point addition order (`center * k[r]`, then `j = r..=1` pairs).
    let r = row_kernel.len() / 2;
    let kr = row_kernel[r];
    let (filtered_rows, lo, hi): (Vec<f64>, f64, f64) = if let Some(m) = matrix {
        // Compute which source rows each output row touches so we transform
        // every source row 0..h through `apply_wb_pixel` exactly once (and
        // collect `(lo, hi)` in the same pass) while keeping only a small
        // sliding window of transformed rows in memory.
        let row_spans: Vec<(usize, usize)> = rows
            .iter()
            .map(|&y| {
                let (mut mn, mut mx) = (y, y);
                for j in 1..=r {
                    let a = mirror_index(y as isize - j as isize, h);
                    let b = mirror_index(y as isize + j as isize, h);
                    mn = mn.min(a).min(b);
                    mx = mx.max(a).max(b);
                }
                (mn, mx)
            })
            .collect();
        let mut suffix_min = vec![h; out_h + 1];
        for i in (0..out_h).rev() {
            suffix_min[i] = suffix_min[i + 1].min(row_spans[i].0);
        }
        const BATCH: usize = 8;
        let mut cache: Vec<Option<Vec<f32>>> = vec![None; h];
        // Reuse row buffers across batches so 60 MP images don't churn thousands
        // of large heap allocations per white-balance drag step.
        let mut free_rows: Vec<Vec<f32>> = Vec::new();
        let mut next_row = 0usize;
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        let mut filtered_rows = vec![0.0f64; out_h * w * 3];
        for o0 in (0..out_h).step_by(BATCH) {
            let o1 = (o0 + BATCH).min(out_h);
            let need_hi = if o1 == out_h {
                h - 1
            } else {
                row_spans[o0..o1].iter().map(|&(_, mx)| mx).max().unwrap_or(0)
            };
            if next_row <= need_hi {
                let count = need_hi - next_row + 1;
                let mut jobs: Vec<(usize, Vec<f32>)> = Vec::with_capacity(count);
                for ry in next_row..=need_hi {
                    let buf = free_rows.pop().unwrap_or_else(|| vec![0.0f32; w * 3]);
                    jobs.push((ry, buf));
                }
                let batch_rows: Vec<(usize, Vec<f32>, f64, f64)> = jobs
                    .into_par_iter()
                    .map(|(ry, mut dst)| {
                        let src = &image.data[ry * w * 3..(ry + 1) * w * 3];
                        let (mut rlo, mut rhi) = (f64::INFINITY, f64::NEG_INFINITY);
                        for (out_px, in_px) in dst.chunks_exact_mut(3).zip(src.chunks_exact(3)) {
                            let rgb = spektrafilm_io::apply_wb_pixel(
                                &m,
                                [to_f32(in_px[0]), to_f32(in_px[1]), to_f32(in_px[2])],
                            );
                            out_px.copy_from_slice(&rgb);
                            for v in rgb {
                                let vf = f64::from(v);
                                rlo = rlo.min(vf);
                                rhi = rhi.max(vf);
                            }
                        }
                        (ry, dst, rlo, rhi)
                    })
                    .collect();
                for (ry, dst, rlo, rhi) in batch_rows {
                    lo = lo.min(rlo);
                    hi = hi.max(rhi);
                    cache[ry] = Some(dst);
                }
                next_row = need_hi + 1;
            }
            filtered_rows[o0 * w * 3..o1 * w * 3]
                .par_chunks_exact_mut(w * 3)
                .zip(rows[o0..o1].par_iter())
                .for_each(|(acc, &y)| {
                    let center = cache[y].as_deref().unwrap();
                    for (a, &v) in acc.iter_mut().zip(center) {
                        *a = f64::from(v) * kr;
                    }
                    for j in (1..=r).rev() {
                        let lo_row = cache[mirror_index(y as isize - j as isize, h)].as_deref().unwrap();
                        let hi_row = cache[mirror_index(y as isize + j as isize, h)].as_deref().unwrap();
                        let kw = row_kernel[r - j];
                        for ((a, &lv), &hv) in acc.iter_mut().zip(lo_row).zip(hi_row) {
                            *a += (f64::from(lv) + f64::from(hv)) * kw;
                        }
                    }
                });
            let drop_before = suffix_min[o1];
            for slot in &mut cache[..drop_before] {
                if let Some(buf) = slot.take() {
                    free_rows.push(buf);
                }
            }
        }
        (filtered_rows, lo, hi)
    } else {
        let mut filtered_rows = vec![0.0f64; out_h * w * 3];
        filtered_rows
            .par_chunks_exact_mut(w * 3)
            .zip(rows.par_iter())
            .for_each(|(acc, &y)| {
                filter_rows(acc, y, h, &row_kernel, |yy| &image.data[yy * w * 3..(yy + 1) * w * 3]);
            });
        let (lo, hi) = image
            .data
            .par_chunks(16_384)
            .map(|chunk| {
                chunk
                    .iter()
                    .map(|&v| to_f64(v))
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)))
            })
            .reduce(
                || (f64::INFINITY, f64::NEG_INFINITY),
                |(lo0, hi0), (lo1, hi1)| (lo0.min(lo1), hi0.max(hi1)),
            );
        (filtered_rows, lo, hi)
    };
    // Axis 1 at the sampled columns.
    let taps = column_taps(&cols, col_kernel.len() / 2, w);
    let mut data = vec![from_f64(0.0); out_w * out_h * 3];
    data.par_chunks_exact_mut(out_w * 3)
        .zip(filtered_rows.par_chunks_exact(w * 3))
        .for_each(|(out, row)| {
            for (out, v) in out.iter_mut().zip(filter_columns(row, &taps, &col_kernel)) {
                *out = from_f64(v.clamp(lo, hi));
            }
        });
    ImageBuf::from_data(out_w as u32, out_h as u32, data)
}

/// One output row of the metering filter along axis 0: `scipy.ndimage`
/// `correlate1d` with a symmetric kernel, the centre tap, then the pairs from
/// the outermost in. `row(y)` is row `y` of the source, `h` rows high.
fn filter_rows<'a>(acc: &mut [f64], y: usize, h: usize, kernel: &[f64], row: impl Fn(usize) -> &'a [Scalar]) {
    let r = kernel.len() / 2;
    for (a, &v) in acc.iter_mut().zip(row(y)) {
        *a = to_f64(v) * kernel[r];
    }
    for j in (1..=r).rev() {
        let lo = row(mirror_index(y as isize - j as isize, h));
        let hi = row(mirror_index(y as isize + j as isize, h));
        let k = kernel[r - j];
        for ((a, &lo), &hi) in acc.iter_mut().zip(lo).zip(hi) {
            *a += (to_f64(lo) + to_f64(hi)) * k;
        }
    }
}

/// Where each sampled column of a `w`-wide row is read from: `2·radius + 1`
/// offsets per column, the centre, then the pairs from the outermost in.
fn column_taps(cols: &[usize], radius: usize, w: usize) -> Vec<usize> {
    let mut taps = Vec::with_capacity(cols.len() * (2 * radius + 1));
    for &x in cols {
        taps.push(x * 3);
        for j in (1..=radius).rev() {
            taps.push(mirror_index(x as isize - j as isize, w) * 3);
            taps.push(mirror_index(x as isize + j as isize, w) * 3);
        }
    }
    taps
}

/// The metering filter along axis 1 on one row, at the sampled columns.
fn filter_columns<'a>(row: &'a [f64], taps: &'a [usize], kernel: &'a [f64]) -> impl Iterator<Item = f64> + 'a {
    let r = kernel.len() / 2;
    taps.chunks_exact(kernel.len()).flat_map(move |taps| {
        std::array::from_fn::<f64, 3, _>(|c| {
            let mut acc = row[taps[0] + c] * kernel[r];
            for (pair, &k) in taps[1..].chunks_exact(2).zip(kernel) {
                acc += (row[pair[0] + c] + row[pair[1] + c]) * k;
            }
            acc
        })
    })
}

/// Streaming, memory-bounded version of [`metering_preview`] that produces
/// **bit-identical** results without holding a full-resolution `ImageBuf` in
/// memory. `extract_rows(y0, rows)` must return upright linear RGB for rows
/// `y0 .. y0 + rows` across the full width `w`.
pub fn metering_preview_streaming<E>(
    w: u32,
    h: u32,
    mut extract_rows: impl FnMut(u32, u32) -> Result<ImageBuf, E>,
) -> Result<ImageBuf, E> {
    const MAX_SIZE: f64 = 256.0;
    const STRIP_ROWS: usize = 128;
    let (w_us, h_us) = (w as usize, h as usize);
    let max_dim = w_us.max(h_us);
    if max_dim as f64 <= MAX_SIZE {
        return extract_rows(0, h);
    }
    let scale = MAX_SIZE / max_dim as f64;
    let out_dim = |dim: usize| ((scale * dim as f64).round_ties_even() as usize).max(1);
    let (out_w, out_h) = (out_dim(w_us), out_dim(h_us));
    let axis = |out: usize, dim: usize| -> (Vec<usize>, Vec<f64>) {
        let zoom = dim as f64 / out as f64;
        let index = (0..out)
            .map(|o| {
                let cc = (o as f64 + 0.5) * zoom - 0.5;
                mirror_index((cc + 0.5).floor() as isize, dim)
            })
            .collect();
        (index, gaussian_kernel(((zoom - 1.0) / 2.0).max(0.0)))
    };
    let (rows, row_kernel) = axis(out_h, h_us);
    let (cols, col_kernel) = axis(out_w, w_us);
    let row_r = row_kernel.len() / 2;
    if 2 * row_r + 1 >= h_us {
        let full = extract_rows(0, h)?;
        return Ok(metering_preview(&full));
    }

    // For each sampled output row, compute the exact [min_row, max_row] source
    // row span touched by `mirror_index(y ± j, h)`.
    let row_spans: Vec<(usize, usize)> = rows
        .iter()
        .map(|&y| {
            let mut mn = y;
            let mut mx = y;
            for j in 1..=row_r {
                let a = mirror_index(y as isize - j as isize, h_us);
                let b = mirror_index(y as isize + j as isize, h_us);
                mn = mn.min(a).min(b);
                mx = mx.max(a).max(b);
            }
            (mn, mx)
        })
        .collect();

    // Suffix minimum of `min_row` so we know when older source strips can be dropped.
    let mut suffix_min = vec![usize::MAX; out_h + 1];
    for i in (0..out_h).rev() {
        suffix_min[i] = suffix_min[i + 1].min(row_spans[i].0);
    }

    let taps = column_taps(&cols, col_kernel.len() / 2, w_us);
    let mut window: std::collections::VecDeque<(usize, ImageBuf)> = std::collections::VecDeque::new();
    let mut unclamped = vec![0.0f64; out_h * out_w * 3];
    let mut next_out = 0usize;
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    let mut loaded_y = 0usize;

    while loaded_y < h_us {
        let chunk = STRIP_ROWS.min(h_us - loaded_y);
        let strip = extract_rows(loaded_y as u32, chunk as u32)?;
        for &v in &strip.data {
            let f = to_f64(v);
            if f < lo { lo = f; }
            if f > hi { hi = f; }
        }
        window.push_back((loaded_y, strip));
        loaded_y += chunk;

        // Evaluate every output row whose source support is now loaded.
        let ready_start = next_out;
        while next_out < out_h && row_spans[next_out].1 < loaded_y {
            next_out += 1;
        }
        if next_out > ready_start {
            // Snapshot references into the rolling window for parallel row work.
            let strips: Vec<(usize, &ImageBuf)> = window.iter().map(|(y0, b)| (*y0, b)).collect();
            let source = |yy: usize| -> &[Scalar] {
                let (y0, buf) = strips
                    .iter()
                    .find(|(y0, buf)| yy >= *y0 && yy < y0 + buf.height as usize)
                    .unwrap_or_else(|| panic!("row {yy} missing from metering window"));
                &buf.data[(yy - y0) * w_us * 3..][..w_us * 3]
            };
            unclamped[ready_start * out_w * 3..next_out * out_w * 3]
                .par_chunks_exact_mut(out_w * 3)
                .enumerate()
                .for_each(|(di, out_row)| {
                    let mut filtered_row = vec![0.0f64; w_us * 3];
                    filter_rows(&mut filtered_row, rows[ready_start + di], h_us, &row_kernel, source);
                    for (out, v) in out_row.iter_mut().zip(filter_columns(&filtered_row, &taps, &col_kernel)) {
                        *out = v;
                    }
                });
        }

        let keep_from = suffix_min[next_out];
        while let Some((y0, buf)) = window.front() {
            if y0 + buf.height as usize <= keep_from {
                window.pop_front();
            } else {
                break;
            }
        }
    }

    let data: Vec<Scalar> =
        unclamped.into_iter().map(|v| from_f64(v.clamp(lo, hi))).collect();
    Ok(ImageBuf::from_data(out_w as u32, out_h as u32, data))
}

/// `scipy.ndimage` "mirror" extension (`d c b | a b c d | c b a`).
fn mirror_index(i: isize, dim: usize) -> usize {
    if dim == 1 {
        return 0;
    }
    let period = 2 * (dim as isize - 1);
    let i = i.rem_euclid(period);
    (if i >= dim as isize { period - i } else { i }) as usize
}

/// `scipy.ndimage._gaussian_kernel1d` at radius `int(4σ + 0.5)`; the identity
/// for σ ≤ 1e-15, which `gaussian_filter` skips.
fn gaussian_kernel(sigma: f64) -> Vec<f64> {
    if sigma <= 1e-15 {
        return vec![1.0];
    }
    let radius = (4.0 * sigma + 0.5) as i64;
    let factor = -0.5 / (sigma * sigma);
    let phi: Vec<f64> = (-radius..=radius).map(|x| (factor * (x * x) as f64).exp()).collect();
    let sum: f64 = phi.iter().sum();
    phi.iter().map(|v| v / sum).collect()
}

/// The metering patterns [`measure_raw_autoexposure_ev`] knows.
pub const METERING_METHODS: [&str; 7] =
    ["average", "median", "center_weighted", "partial", "matrix", "multi_zone", "highlight_weighted"];

/// Auto-exposure compensation on film raw, upstream experimental's
/// `measure_raw_autoexposure_ev` (`utils/autoexposure.py`): the field is the
/// mean of the raw channels, metered with `method`, and the EV brings it to
/// `target` (1, where a mid-grey subject lands). `method` is one of
/// `average`, `median`, `center_weighted`, `partial`, `matrix`,
/// `multi_zone`, `highlight_weighted`; anything else, or a meter reading
/// that isn't positive and finite, gives 0 EV.
pub fn measure_raw_autoexposure_ev(raw: &ImageBuf, method: &str, target: f64) -> f64 {
    let field: Vec<f64> = raw
        .data
        .par_chunks_exact(3)
        .map(|p| raw_field_value([to_f64(p[0]), to_f64(p[1]), to_f64(p[2])]))
        .collect();
    measure_field_autoexposure_ev(&field, raw.width as usize, raw.height as usize, method, target)
}

/// The metering field value of one raw pixel: the channel mean, summed in
/// numpy's order.
pub fn raw_field_value(raw: [f64; 3]) -> f64 {
    (raw[0] + raw[1] + raw[2]) / 3.0
}

/// [`measure_raw_autoexposure_ev`] on a ready `width` × `height` field
/// (upstream `_exposure_compensation_ev(_metered_value(field, method))`).
pub fn measure_field_autoexposure_ev(
    field: &[f64],
    width: usize,
    height: usize,
    method: &str,
    target: f64,
) -> f64 {
    let Some(metered) = meter_field(field, width, height, method) else {
        return 0.0;
    };
    let ev = -(metered / target).log2();
    if ev.is_finite() { ev } else { 0.0 }
}

/// Normalized pixel coordinate along an axis: `(i/dim - 0.5) * (dim/maxdim)`,
/// so the long edge spans [-0.5, 0.5] (Python `_normalized_coords`).
fn norm_coord(i: usize, dim: usize, max_dim: usize) -> f64 {
    (i as f64 / dim as f64 - 0.5) * (dim as f64 / max_dim as f64)
}

/// Meter a field with the named pattern (upstream `_metered_value`), `None`
/// for an unknown method.
fn meter_field(lum: &[f64], sw: usize, sh: usize, method: &str) -> Option<f64> {
    let max_dim = sw.max(sh);
    let value = match method {
        "average" => lum.iter().sum::<f64>() / lum.len() as f64,

        "median" => {
            let mut sorted = lum.to_vec();
            sorted.sort_by(|a, b| a.total_cmp(b));
            let n = sorted.len();
            if n % 2 == 1 {
                sorted[n / 2]
            } else {
                0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
            }
        }

        "center_weighted" => {
            let sigma = 0.2f64;
            let inv_2sigma2 = 1.0 / (2.0 * sigma * sigma);
            let mut weighted = 0.0;
            let mut total = 0.0;
            for y in 0..sh {
                let ny = norm_coord(y, sh, max_dim);
                let ny2 = ny * ny;
                for x in 0..sw {
                    let nx = norm_coord(x, sw, max_dim);
                    let w = (-(nx * nx + ny2) * inv_2sigma2).exp();
                    weighted += lum[y * sw + x] * w;
                    total += w;
                }
            }
            weighted / total
        }

        "partial" => {
            // Hard circular region, ~15% radius (Canon Partial).
            let mut sum = 0.0;
            let mut count = 0usize;
            for y in 0..sh {
                let ny = norm_coord(y, sh, max_dim);
                for x in 0..sw {
                    let nx = norm_coord(x, sw, max_dim);
                    if (nx * nx + ny * ny).sqrt() < 0.15 {
                        sum += lum[y * sw + x];
                        count += 1;
                    }
                }
            }
            if count == 0 {
                lum.iter().sum::<f64>() / lum.len() as f64
            } else {
                sum / count as f64
            }
        }

        "matrix" => {
            // 5×5 grid; each cell weighted by a raised-cosine of its distance
            // from centre so corner zones contribute less.
            let (n_rows, n_cols) = (5usize, 5usize);
            let cell_h = sh / n_rows;
            let cell_w = sw / n_cols;
            let mut means = Vec::with_capacity(n_rows * n_cols);
            let mut weights = Vec::with_capacity(n_rows * n_cols);
            for r in 0..n_rows {
                for c in 0..n_cols {
                    if cell_h == 0 || cell_w == 0 {
                        continue;
                    }
                    let mut sum = 0.0;
                    for yy in r * cell_h..(r + 1) * cell_h {
                        for xx in c * cell_w..(c + 1) * cell_w {
                            sum += lum[yy * sw + xx];
                        }
                    }
                    means.push(sum / (cell_h * cell_w) as f64);
                    let dy = (r as f64 - (n_rows - 1) as f64 / 2.0) / ((n_rows - 1) as f64 / 2.0);
                    let dx = (c as f64 - (n_cols - 1) as f64 / 2.0) / ((n_cols - 1) as f64 / 2.0);
                    let dist = (dx * dx + dy * dy).sqrt() / 2.0f64.sqrt();
                    weights.push(0.5 * (1.0 + (std::f64::consts::PI * dist).cos()));
                }
            }
            let wsum: f64 = weights.iter().sum();
            means.iter().zip(&weights).map(|(m, w)| m * w / wsum).sum()
        }

        "multi_zone" => {
            // Three concentric rings weighted 50/30/20.
            let rings = [(0.00, 0.05, 0.50), (0.05, 0.25, 0.30), (0.25, 0.50, 0.20)];
            let mut weighted_sum = 0.0;
            let mut weight_total = 0.0;
            for &(r_min, r_max, weight) in &rings {
                let mut sum = 0.0;
                let mut count = 0usize;
                for y in 0..sh {
                    let ny = norm_coord(y, sh, max_dim);
                    for x in 0..sw {
                        let nx = norm_coord(x, sw, max_dim);
                        let radius = (nx * nx + ny * ny).sqrt();
                        if radius >= r_min && radius < r_max {
                            sum += lum[y * sw + x];
                            count += 1;
                        }
                    }
                }
                if count == 0 {
                    continue;
                }
                weighted_sum += weight * (sum / count as f64);
                weight_total += weight;
            }
            if weight_total > 0.0 {
                weighted_sum / weight_total
            } else {
                lum.iter().sum::<f64>() / lum.len() as f64
            }
        }

        "highlight_weighted" => {
            // Bias toward bright pixels (weight = Y²) to protect highlights.
            let mut weighted = 0.0;
            let mut total = 0.0;
            for &y in lum {
                let w = y * y;
                weighted += y * w;
                total += w;
            }
            if total < 1e-12 {
                lum.iter().sum::<f64>() / lum.len() as f64
            } else {
                weighted / total
            }
        }

        // Python's fallthrough returns None: no compensation.
        _ => return None,
    };
    Some(value)
}

/// The film raw exposure of `rgb`, before any exposure scale: the method's
/// TC LUT sampled under the front illuminant (CAT-adapted) when one is
/// provided, else `None` (the simplified pipeline).
pub fn rgb_to_film_raw(
    rgb: &ImageBuf,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    tc_lut: Option<&TcLut>,
    front_illuminant: &[f32],
) -> Option<ImageBuf> {
    tc_lut.map(|lut| {
        backend.hanatos2025_rgb_to_raw(
            rgb,
            lut,
            &params.io.input_color_space,
            front_illuminant,
            params.settings.use_cat16,
            params.settings.spectral_boundary == crate::params::SpectralBoundary::Guard,
        )
    })
}

/// Decode the input CCTF in place when `io.input_cctf_decoding` asks for it,
/// as `colour.RGB_to_XYZ(..., apply_cctf_decoding=True)` does in upstream's
/// `_rgb_to_tc_b`: after the resize, before any exposure scale.
pub fn decode_input_cctf(rgb: &mut ImageBuf, params: &RuntimeParams) {
    if !params.io.input_cctf_decoding {
        return;
    }
    let cctf = RgbColourspace::input(&params.io.input_color_space).cctf;
    if cctf != colorspace::Cctf::Linear {
        rgb.data
            .par_iter_mut()
            .for_each(|v| *v = from_f64(cctf.decode(to_f64(*v))));
    }
}

/// [`rgb_to_film_raw`] for an image that still carries the input CCTF
/// (the auto-exposure metering frame).
pub fn encoded_rgb_to_film_raw(
    rgb: &ImageBuf,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    tc_lut: Option<&TcLut>,
    front_illuminant: &[f32],
) -> Option<ImageBuf> {
    if !params.io.input_cctf_decoding {
        return rgb_to_film_raw(rgb, params, backend, tc_lut, front_illuminant);
    }
    let mut decoded = rgb.clone();
    decode_input_cctf(&mut decoded, params);
    rgb_to_film_raw(&decoded, params, backend, tc_lut, front_illuminant)
}

/// Shared CPU/GPU scene preparation. Exposure keeps the existing CPU rounding
/// and ordering; the GPU must not fold this exposure into its matrix a second time.
pub(crate) fn prepare_input(
    mut rgb: ImageBuf,
    params: &RuntimeParams,
    autoexposure_ev: f64,
) -> Result<ImageBuf, String> {
    decode_input_cctf(&mut rgb, params);
    if autoexposure_ev != 0.0 {
        let scale = from_f64(autoexposure_ev.exp2());
        rgb.data.par_iter_mut().for_each(|v| *v *= scale);
    }
    let exp_comp = from_f32(exp2_f32(params.camera.exposure_compensation_ev));
    rgb.data.par_iter_mut().for_each(|v| *v *= exp_comp);
    crate::prep::apply_linear(&mut rgb, &params.prep, &params.io.input_color_space)?;
    Ok(rgb)
}

/// What [`prepare_input`] does to each value before Prep: the input decoding,
/// the auto-exposure scale and the exposure compensation, each rounded in that
/// order.
fn input_value(params: &RuntimeParams, autoexposure_ev: f64) -> impl Fn(Scalar) -> Scalar + Sync + use<> {
    let cctf = RgbColourspace::input(&params.io.input_color_space).cctf;
    let decode = params.io.input_cctf_decoding && cctf != colorspace::Cctf::Linear;
    let scale = (autoexposure_ev != 0.0).then(|| from_f64(autoexposure_ev.exp2()));
    let exp_comp = from_f32(exp2_f32(params.camera.exposure_compensation_ev));
    move |v| {
        let mut v = if decode { from_f64(cctf.decode(to_f64(v))) } else { v };
        if let Some(scale) = scale {
            v *= scale;
        }
        v * exp_comp
    }
}

/// [`prepare_input`] of a borrowed frame: the input decoding and both
/// exposures in one pass into a new buffer, then Prep.
pub(crate) fn prepare_input_from(
    image: &ImageBuf,
    params: &RuntimeParams,
    autoexposure_ev: f64,
    input_matrix: Option<[[f64; 3]; 3]>,
) -> Result<ImageBuf, String> {
    let value = input_value(params, autoexposure_ev);
    let data = if let Some(m) = input_matrix {
        let mut out = vec![from_f32(0.0); image.data.len()];
        out.par_chunks_exact_mut(3)
            .zip(image.data.par_chunks_exact(3))
            .for_each(|(dst, px)| {
                let rgb = spektrafilm_io::apply_wb_pixel(&m, [to_f32(px[0]), to_f32(px[1]), to_f32(px[2])]);
                for c in 0..3 {
                    dst[c] = value(from_f32(rgb[c]));
                }
            });
        out
    } else {
        image.data.par_iter().map(|&v| value(v)).collect()
    };
    let mut rgb = ImageBuf::from_data(image.width, image.height, data);
    crate::prep::apply_linear(&mut rgb, &params.prep, &params.io.input_color_space)?;
    Ok(rgb)
}

/// Expose: convert RGB to film raw exposure.
///
/// `autoexposure_ev` is the metered compensation (0 with auto exposure off;
/// see [`measure_raw_autoexposure_ev`]). Upstream scales the film raw; the
/// upsampler is homogeneous in the input RGB, so scaling the RGB first is
/// the same.
#[allow(clippy::too_many_arguments)]
pub fn expose(
    image: ImageBuf,
    film: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    tc_lut: Option<&TcLut>,
    front_illuminant: &[f32],
    bw_filming_correction: f64,
    autoexposure_ev: f64,
) -> ImageBuf {
    expose_tiled(
        image,
        film,
        params,
        backend,
        tc_lut,
        front_illuminant,
        bw_filming_correction,
        autoexposure_ev,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn expose_tiled(
    image: ImageBuf,
    _film: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    tc_lut: Option<&TcLut>,
    front_illuminant: &[f32],
    bw_filming_correction: f64,
    autoexposure_ev: f64,
    phys_size: Option<(u32, u32)>,
    prep_applied: bool,
) -> ImageBuf {
    let (phys_w, phys_h) = phys_size.unwrap_or((image.width, image.height));
    let pix_um = pixel_size_um(params.camera.film_format_mm, phys_w, phys_h);

    // On the CPU with a neutral Prep, the input preparation and the upsampling
    // are one pass over the image, in its own buffer.
    let prep_neutral = params.prep.validate().is_ok() && params.prep.is_identity();
    let mut raw = match tc_lut {
        Some(lut) if !prep_applied && prep_neutral && !backend.is_gpu() => {
            spektrafilm_math::spectral::hanatos2025_prepared_rgb_to_raw(
                image,
                lut,
                &params.io.input_color_space,
                front_illuminant,
                params.settings.use_cat16,
                params.settings.spectral_boundary == crate::params::SpectralBoundary::Guard,
                input_value(params, autoexposure_ev),
            )
        }
        _ => {
            // Consume the input so optical scratch does not overlap an RGB copy.
            let rgb = if prep_applied {
                image
            } else {
                prepare_input(image, params, autoexposure_ev).expect("Invalid Prep settings or pixels")
            };

            // RGB → film raw exposure; the simplified fallback treats RGB
            // values as proportional to raw exposure.
            rgb_to_film_raw(&rgb, params, backend, tc_lut, front_illuminant).unwrap_or(rgb)
        }
    };
    crate::pipeline::dump_if_env("SPEKTRAFILM_DUMP_FILM_RAW", &raw);

    // Order mirrors Python filming: boost → diffusion → lens_blur → halation.

    // Highlight boost: reconstruct pre-clip highlight irradiance before the
    // optical-scatter effects. No-op when boost_ev == 0.
    let hal_boost = &params.film_render.halation;
    if hal_boost.boost_ev != 0.0 {
        raw = spektrafilm_model::diffusion::boost_highlights(
            &raw,
            hal_boost.boost_ev as f64,
            hal_boost.boost_range as f64,
            hal_boost.protect_ev as f64,
        );
    }

    // Diffusion filter (camera): lens diffusion-filter PSF on linear raw.
    // GPU uses a downsampled sum-of-Gaussians (fast preview); CPU keeps the
    // exact FFT convolution (export parity).
    let df = &params.camera.diffusion_filter;
    if df.active {
        let dm = df.to_model();
        raw = if backend.is_gpu() {
            spektrafilm_model::diffusion::apply_diffusion_filter_blur(
                &raw,
                &dm,
                pix_um as f64,
                backend,
            )
        } else {
            spektrafilm_model::diffusion::apply_diffusion_filter_um(&raw, &dm, pix_um as f64)
        };
    }

    // Lens blur
    if params.camera.lens_blur_um > 0.0 {
        raw = spektrafilm_model::diffusion::apply_gaussian_blur_um(
            &raw,
            params.camera.lens_blur_um,
            pix_um,
            backend,
        );
    }

    // Halation (on linear raw)
    let halation = &params.film_render.halation;
    if halation.active {
        raw = spektrafilm_model::diffusion::apply_halation_um(
            &raw,
            pix_um,
            halation.scatter_amount,
            halation.scatter_spatial_scale,
            halation.scatter_core_um,
            halation.scatter_tail_um,
            halation.scatter_tail_weight,
            halation.halation_amount,
            halation.halation_spatial_scale,
            halation.strength(),
            halation.first_sigma_um(),
            halation.halation_n_bounces,
            halation.halation_bounce_decay,
            halation.halation_renormalize,
            backend,
        );
    }

    // B&W / slide scanner exposure correction (Python applies this last,
    // before the log10). No-op at factor 1.0.
    if bw_filming_correction != 1.0 {
        let f = from_f64(bw_filming_correction);
        raw.data.par_iter_mut().for_each(|v| *v *= f);
    }

    // Convert to log10 exposure. Mirror Python's
    // `np.log10(np.fmax(raw, 0.0) + 1e-10)` exactly — adding 1e-10
    // after the floor-at-zero shifts every value by a constant in
    // log-space and is *not* the same as `log10(max(raw, 1e-10))`.
    crate::pipeline::dump_if_env("SPEKTRAFILM_DUMP_FILM_PRE_LOG", &raw);
    let zero = from_f64(0.0);
    let eps = from_f64(1e-10);
    raw.data.par_iter_mut().for_each(|v| {
        *v = ((*v).max(zero) + eps).log10();
    });

    raw
}

/// The DIR couplers' matrix, Langmuir terms and inverted curves for `dir`.
/// `norm_curves` are the normalized film curves. Shared with the GPU set-up
/// in `pipeline.rs`.
pub fn dir_couplers_model(
    dir: &crate::params::DirCouplersParams,
    norm_curves: &[[f64; 3]],
    log_exposure: &[f64],
    positive: bool,
) -> spektrafilm_model::couplers::DirCouplersModel {
    let matrix = spektrafilm_model::couplers::compute_dir_couplers_matrix(
        dir.gamma_samelayer(),
        dir.gamma_r_to_gb(),
        dir.gamma_g_to_rb(),
        dir.gamma_b_to_rg(),
        dir.inhibition_samelayer,
        dir.inhibition_interlayer,
    );
    spektrafilm_model::couplers::DirCouplersModel::new(
        norm_curves,
        log_exposure,
        &matrix,
        dir.amount,
        dir.langmuir_donor_k_rgb,
        dir.langmuir_receiver_k_rgb,
        positive,
    )
}

/// Develop: log_raw → density_cmy via density curves + DIR couplers + grain.
pub fn develop(
    log_raw: ImageBuf,
    film: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
) -> ImageBuf {
    develop_tiled(log_raw, film, params, backend, None, None, 1.0)
}

pub(crate) fn develop_pre_grain_tiled(
    log_raw: ImageBuf,
    film: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    phys_size: Option<(u32, u32)>,
) -> ImageBuf {
    let stage_timings = stage_timings_enabled();
    let (phys_w, phys_h) = phys_size.unwrap_or((log_raw.width, log_raw.height));
    let pix_um = pixel_size_um(params.camera.film_format_mm, phys_w, phys_h);
    let log_exposure_f64 = film.log_exposure_f64();
    let density_curves_f64 = film.density_curves_f64();
    let norm_curves_f64 =
        spektrafilm_model::density_curves::normalize_density_curves_f64(&density_curves_f64);
    let t = Instant::now();
    let mut density_cmy =
        backend.density_curve_interp(&log_raw, &log_exposure_f64, &norm_curves_f64, 1.0);
    print_stage_timing(stage_timings, "filming_develop.density_interp", t);

    let dir = &params.film_render.dir_couplers;
    if dir.active {
        let t = Instant::now();
        let model =
            dir_couplers_model(dir, &norm_curves_f64, &log_exposure_f64, film.is_positive());
        density_cmy = spektrafilm_model::couplers::apply_density_correction(
            density_cmy,
            log_raw,
            pix_um,
            &log_exposure_f64,
            &model,
            dir.diffusion_size_um,
            dir.diffusion_tail_um,
            dir.diffusion_tail_weight,
            1.0,
            backend,
        );
        print_stage_timing(stage_timings, "filming_develop.dir_couplers", t);
    } else {
        drop(log_raw);
    }
    density_cmy
}

pub(crate) fn develop_tiled(
    log_raw: ImageBuf,
    film: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    tile: Option<(u32, u32, u32, u32)>,
    grain_usm_sums: Option<[f32; 6]>,
    pixel_scale: f64,
) -> ImageBuf {
    let stage_timings = stage_timings_enabled();
    let phys_size = tile.map(|(fw, fh, _, _)| (fw, fh));
    let (phys_w, phys_h) = phys_size.unwrap_or((log_raw.width, log_raw.height));
    let mut density_cmy = develop_pre_grain_tiled(log_raw, film, params, backend, phys_size);

    // Log exposure has been consumed/released before allocating grain scratch.
    crate::pipeline::dump_if_env("SPEKTRAFILM_DUMP_FILM_PRE_GRAIN", &density_cmy);
    if crate::grain::grain_active(params) {
        let t = Instant::now();
        let pixel_size_um = grain_pixel_size_um(params, phys_w, phys_h);
        if let Some((fw, _, ox, oy)) = tile {
            density_cmy = spektrafilm_model::grain::apply_grain_tiled(
                density_cmy,
                pixel_size_um,
                &crate::grain::grain_settings_for_runtime(film, params, pixel_scale),
                &crate::grain::grain_curves(film),
                film.is_positive(),
                params.film_render.grain.monochrome,
                (ox, oy, fw),
                grain_usm_sums,
            );
        } else {
            density_cmy = spektrafilm_model::grain::apply_grain(
                density_cmy,
                pixel_size_um,
                &crate::grain::grain_settings_for_runtime(film, params, pixel_scale),
                &crate::grain::grain_curves(film),
                film.is_positive(),
                params.film_render.grain.monochrome,
                params.settings.serial_grain,
            );
        }
        print_stage_timing(stage_timings, "filming_develop.grain", t);
    }

    density_cmy
}

/// Full filming stage: expose + develop.
pub fn process(
    image: ImageBuf,
    film: &Profile,
    params: &RuntimeParams,
    backend: &dyn ComputeBackend,
    tc_lut: Option<&TcLut>,
) -> ImageBuf {
    let ref_illuminant = crate::illuminants::select_illuminant(&film.info.reference_illuminant);
    let autoexposure_ev = if params.camera.auto_exposure {
        let preview = metering_preview(&image);
        let raw = encoded_rgb_to_film_raw(&preview, params, backend, tc_lut, &ref_illuminant);
        measure_raw_autoexposure_ev(raw.as_ref().unwrap_or(&preview), &params.camera.auto_exposure_method, 1.0)
    } else {
        0.0
    };
    let log_raw = expose(
        image,
        film,
        params,
        backend,
        tc_lut,
        &ref_illuminant,
        1.0,
        autoexposure_ev,
    );
    develop(log_raw, film, params, backend)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metering_methods_are_the_ones_meter_field_knows() {
        let field = [0.1, 0.2, 0.3, 0.4];
        for method in METERING_METHODS {
            assert!(meter_field(&field, 2, 2, method).is_some(), "{method}");
        }
        assert!(meter_field(&field, 2, 2, "spot").is_none());
    }

    #[test]
    fn metering_preview_streaming_is_bit_identical() {
        for (w, h) in [(64u32, 48u32), (600, 400), (401, 603), (1000, 20)] {
            let mut data = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h {
                for x in 0..w {
                    let r = ((x as f64 * 0.37 + y as f64 * 0.19).sin() * 0.5 + 0.5) * 1.3;
                    let g = ((x as f64 * 0.13 - y as f64 * 0.41).cos() * 0.5 + 0.5) * 0.9;
                    let b = ((x ^ y) as f64 % 97.0) / 97.0;
                    data.extend_from_slice(&[from_f64(r), from_f64(g), from_f64(b)]);
                }
            }
            let img = ImageBuf::from_data(w, h, data);
            let want = metering_preview(&img);
            let got = metering_preview_streaming(w, h, |y0, rows| -> Result<ImageBuf, ()> {
                let start = y0 as usize * w as usize * 3;
                let end = (y0 + rows) as usize * w as usize * 3;
                Ok(ImageBuf::from_data(w, rows, img.data[start..end].to_vec()))
            })
            .unwrap();
            assert_eq!((got.width, got.height), (want.width, want.height), "{w}x{h}");
            assert_eq!(
                got.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                want.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                "bit mismatch for {w}x{h}"
            );
        }
    }

    #[test]
    fn wb_matrix_fused_operations_are_bit_identical() {
        let wbs = [
            spektrafilm_io::RawWhiteBalance {
                mode: spektrafilm_io::RawWhiteBalanceMode::Tungsten,
                temperature: 2850.0,
                tint: 1.0,
            },
            spektrafilm_io::RawWhiteBalance {
                mode: spektrafilm_io::RawWhiteBalanceMode::Custom,
                temperature: 10_000.0,
                tint: 1.35,
            },
            spektrafilm_io::RawWhiteBalance {
                mode: spektrafilm_io::RawWhiteBalanceMode::Custom,
                temperature: 2500.0,
                tint: 0.72,
            },
        ];
        for (w, h) in [(64u32, 48u32), (600, 400), (401, 603)] {
            let mut data = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h {
                for x in 0..w {
                    let r = ((x as f64 * 0.37 + y as f64 * 0.19).sin() * 0.5 + 0.5) * 1.3 - 0.05;
                    let g = ((x as f64 * 0.13 - y as f64 * 0.41).cos() * 0.5 + 0.5) * 0.9;
                    let b = ((x ^ y) as f64 % 97.0) / 97.0;
                    data.extend_from_slice(&[from_f32(r as f32), from_f32(g as f32), from_f32(b as f32)]);
                }
            }
            let img = ImageBuf::from_data(w, h, data);
            for wb in wbs {
                let m = spektrafilm_io::wb_adjustment_matrix(wb).unwrap();
                let adjusted = spektrafilm_io::applied_wb_image(&img, &m);

                let want_meter = metering_preview(&adjusted);
                let got_meter = metering_preview_with_matrix(&img, Some(m));
                assert_eq!(
                    got_meter.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    want_meter.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "metering_preview_with_matrix mismatch for {w}x{h} {wb:?}"
                );

                let target = (w / 3, h / 3);
                let want_area = crate::preview::downsample_area(&adjusted, target);
                let got_area = crate::preview::downsample_area_with_matrix(&img, target, Some(m));
                assert_eq!(
                    got_area.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    want_area.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "downsample_area_with_matrix mismatch for {w}x{h} {wb:?}"
                );

                let want_cr = spektrafilm_io::resize::catmull_rom(&adjusted, target);
                let got_cr = spektrafilm_io::resize::catmull_rom_with_matrix(&img, target, Some(m));
                assert_eq!(
                    got_cr.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    want_cr.data.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "catmull_rom_with_matrix mismatch for {w}x{h} {wb:?}"
                );
            }
        }
    }
}
