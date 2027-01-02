// Viewing glare simulation.
// Adds a small fraction of randomized blurred illuminant to simulate surface reflections.

use rand::rngs::StdRng;
use rand::{RngCore, SeedableRng};
use rand_distr::{Distribution, LogNormal};
use rayon::prelude::*;
use spektrafilm_math::gaussian;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{Scalar, from_f32, from_f64};

/// Generate the per-pixel glare_amount field (lognormal sampled, then blurred, then /100).
///
/// Port of Python `compute_random_glare_amount` (model/glare.py:19). The lognormal
/// parameters are inverted from linear-space mean and std:
///   σ = sqrt( ln(1 + (s²/m²)) )
///   μ = ln(m) - σ²/2
///
/// Spatial blur uses our 2D gaussian filter; the result is divided by 100 (CC-style fraction).
pub fn compute_random_glare_amount(
    width: u32,
    height: u32,
    percent: f32,
    roughness: f32,
    blur: f32,
    seed: u64,
) -> Vec<Scalar> {
    let n_pixels = (width as usize) * (height as usize);
    if percent <= 0.0 {
        return vec![Scalar::default(); n_pixels];
    }
    let m = percent as f64;
    let s = (roughness * percent) as f64;
    let sigma2 = (1.0 + (s * s) / (m * m)).ln();
    let sigma = sigma2.sqrt();
    let mu = m.ln() - sigma2 / 2.0;
    let dist = LogNormal::new(mu, sigma).unwrap_or_else(|_| LogNormal::new(0.0, 1.0).unwrap());
    let mut glare = vec![Scalar::default(); n_pixels];
    sample_stream(seed, &dist, &mut glare);

    if blur > 0.0 {
        // Glare is a scalar field: use the same separable filter directly
        // instead of allocating and blurring three identical RGB channels.
        glare = gaussian::gaussian_blur_channel(&glare, width, height, blur);
    }

    // Divide by 100 (CC-style fraction).
    let inv100 = from_f64(1.0 / 100.0);
    glare.par_iter_mut().for_each(|v| *v *= inv100);
    glare
}

// The values are those of one `StdRng` drawn from in turn, so each draw starts
// where the last one stopped, and the ziggurat takes a varying number of the
// generator's words. To use every core anyway, a round computes a stretch of
// the keystream, decodes each chunk of it from the chunk's first word on a
// guess, then goes through the chunks in order, decoding from the true
// position until a draw ends where one of the guessed draws did: from there
// on the two are the same stream.

/// Keystream words (`u64`) a round decodes at most.
const ROUND: usize = 1 << 20;
/// Words one task takes.
const CHUNK: usize = 1 << 13;
/// Words of the four ChaCha blocks computed side by side.
const GROUP: usize = 32;

/// `StdRng`'s key for `seed`, through `seed_from_u64` itself.
fn stream_key(seed: u64) -> [u32; 8] {
    struct Key([u8; 32]);
    impl SeedableRng for Key {
        type Seed = [u8; 32];
        fn from_seed(seed: [u8; 32]) -> Self {
            Key(seed)
        }
    }
    let bytes = Key::seed_from_u64(seed).0;
    std::array::from_fn(|i| u32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap()))
}

/// The `next_u64`s of `StdRng` (ChaCha12) with `key`, from word
/// `first * GROUP` on. `rand_chacha` can't start in the middle of the stream
/// behind `StdRng`, so the blocks are computed here.
fn keystream(key: &[u32; 8], first: usize, words: &mut [u64]) {
    #[inline(always)]
    fn quarter(s: &mut [[u32; 4]; 16], a: usize, b: usize, c: usize, d: usize) {
        for (x, y, z, r) in [(a, b, d, 16), (c, d, b, 12), (a, b, d, 8), (c, d, b, 7)] {
            let y = s[y];
            for (x, y) in s[x].iter_mut().zip(y) {
                *x = x.wrapping_add(y);
            }
            let x = s[x];
            for (z, x) in s[z].iter_mut().zip(x) {
                *z = (*z ^ x).rotate_left(r);
            }
        }
    }
    for (n, group) in words.chunks_exact_mut(GROUP).enumerate() {
        let counter = ((first + n) * 4) as u64;
        let mut start = [[0u32; 4]; 16];
        for (row, word) in start.iter_mut().zip([0x61707865, 0x3320646e, 0x79622d32, 0x6b206574].iter().chain(key)) {
            *row = [*word; 4];
        }
        start[12] = std::array::from_fn(|l| (counter + l as u64) as u32);
        start[13] = std::array::from_fn(|l| ((counter + l as u64) >> 32) as u32);
        let mut s = start;
        for _ in 0..6 {
            quarter(&mut s, 0, 4, 8, 12);
            quarter(&mut s, 1, 5, 9, 13);
            quarter(&mut s, 2, 6, 10, 14);
            quarter(&mut s, 3, 7, 11, 15);
            quarter(&mut s, 0, 5, 10, 15);
            quarter(&mut s, 1, 6, 11, 12);
            quarter(&mut s, 2, 7, 8, 13);
            quarter(&mut s, 3, 4, 9, 14);
        }
        for (j, pair) in s.chunks_exact(2).zip(start.chunks_exact(2)).enumerate() {
            let (out, start) = pair;
            for l in 0..4 {
                let low = out[0][l].wrapping_add(start[0][l]);
                let high = out[1][l].wrapping_add(start[1][l]);
                group[l * 8 + j] = u64::from(low) | u64::from(high) << 32;
            }
        }
    }
}

/// The keystream words as a generator for `rand_distr`. Past their end it
/// gives a word every branch of the ziggurat accepts, so the draw finishes and
/// the caller, seeing `pos` beyond the end, throws it away.
struct Words<'a> {
    words: &'a [u64],
    pos: usize,
}

impl RngCore for Words<'_> {
    #[inline]
    fn next_u64(&mut self) -> u64 {
        let word = self.words.get(self.pos).copied().unwrap_or(1 << 63);
        self.pos += 1;
        word
    }
    fn next_u32(&mut self) -> u32 {
        unreachable!("the normal distribution draws u64s")
    }
    fn fill_bytes(&mut self, _: &mut [u8]) {
        unreachable!("the normal distribution draws u64s")
    }
}

/// A decoded draw: its value and the word after it.
#[derive(Clone, Copy)]
struct Draw {
    value: Scalar,
    end: u32,
}

/// The draws starting in the [`CHUNK`] words from `from`, decoded as if one
/// started at `from`.
fn guess(words: &[u64], from: usize, dist: &LogNormal<f64>, draws: &mut Vec<Draw>) {
    draws.clear();
    let mut rng = Words { words, pos: from };
    while rng.pos < from + CHUNK {
        let value = from_f64(dist.sample(&mut rng));
        if rng.pos > words.len() {
            break;
        }
        draws.push(Draw { value, end: rng.pos as u32 });
    }
}

/// The first `out.len()` draws of `dist` from `StdRng::seed_from_u64(seed)`.
fn sample_stream(seed: u64, dist: &LogNormal<f64>, out: &mut [Scalar]) {
    let key = stream_key(seed);
    let chunks = (out.len() + out.len() / 32 + 2048).min(ROUND).div_ceil(CHUNK);
    let mut words = vec![0u64; chunks * CHUNK];
    let mut guesses = vec![Vec::new(); chunks];
    let mut rest = out;
    // The stream word the next draw starts at.
    let mut next = 0;
    while !rest.is_empty() {
        let first = next / GROUP;
        words.par_chunks_mut(CHUNK).enumerate().for_each(|(c, chunk)| {
            keystream(&key, first + c * (CHUNK / GROUP), chunk);
        });
        guesses.par_iter_mut().enumerate().for_each(|(c, draws)| guess(&words, c * CHUNK, dist, draws));
        let mut rng = Words { words: &words, pos: next - first * GROUP };
        // Stretches of `out` that are guessed draws, copied in parallel below.
        let mut runs = Vec::with_capacity(chunks);
        'chunks: for (c, draws) in guesses.iter().enumerate() {
            let (start, mut j) = (c * CHUNK, 0);
            let mut taken = false;
            while !rest.is_empty() && rng.pos < start + CHUNK {
                // Decode properly until the guess agrees, then take the rest
                // of it.
                while draws.get(j).is_some_and(|d| (d.end as usize) < rng.pos) {
                    j += 1;
                }
                let agrees = draws.get(j).is_some_and(|d| d.end as usize == rng.pos);
                if !taken && (agrees || rng.pos == start) {
                    taken = true;
                    let from = if rng.pos == start { 0 } else { j + 1 };
                    let len = (draws.len() - from).min(rest.len());
                    if len > 0 {
                        let (run, after) = std::mem::take(&mut rest).split_at_mut(len);
                        runs.push((run, &draws[from..from + len]));
                        rest = after;
                        rng.pos = draws[from + len - 1].end as usize;
                        continue;
                    }
                }
                let before = rng.pos;
                let value = from_f64(dist.sample(&mut rng));
                if rng.pos > words.len() {
                    rng.pos = before;
                    break 'chunks;
                }
                let (one, after) = std::mem::take(&mut rest).split_at_mut(1);
                one[0] = value;
                rest = after;
            }
        }
        next = first * GROUP + rng.pos;
        runs.into_par_iter().for_each(|(out, draws)| {
            for (out, draw) in out.iter_mut().zip(draws) {
                *out = draw.value;
            }
        });
    }
}

/// Tiled CPU counterpart of [`compute_random_glare_amount`] using per-pixel
/// PCG-hashed Box-Muller indexed by global coordinate
/// `gidx = (ly + origin_y) * full_width + (lx + origin_x)` — matching
/// `glare_gen.wgsl` so CPU fallback tiles are seamless across tile boundaries.
pub fn compute_random_glare_amount_tiled(
    width: u32,
    height: u32,
    percent: f32,
    roughness: f32,
    blur: f32,
    base_seed: u32,
    tile_origin: (u32, u32, u32),
) -> Vec<Scalar> {
    let n_pixels = (width as usize) * (height as usize);
    if percent <= 0.0 {
        return vec![Scalar::default(); n_pixels];
    }
    let (ox, oy, full_w) = tile_origin;
    let m = percent as f64;
    let s = (roughness * percent) as f64;
    let sigma2 = (1.0 + (s * s) / (m * m)).ln();
    let sigma = sigma2.sqrt() as f32;
    let mu = (m.ln() - sigma2 / 2.0) as f32;

    let splitmix32 = |mut z: u32| -> u32 {
        z = (z ^ (z >> 16)).wrapping_mul(0x85eb_ca6b);
        z = (z ^ (z >> 13)).wrapping_mul(0xc2b2_ae35);
        z ^ (z >> 16)
    };
    let pcg = |state: u32| -> u32 {
        let s = state.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        let word = ((s >> ((s >> 28) + 4)) ^ s).wrapping_mul(277_803_737);
        (word >> 22) ^ word
    };

    let seed_mix = splitmix32(base_seed);
    let mut glare: Vec<Scalar> = (0..n_pixels)
        .into_par_iter()
        .map(|idx| {
            let lx = (idx as u32) % width;
            let ly = (idx as u32) / width;
            let gidx = (ly + oy).wrapping_mul(full_w).wrapping_add(lx + ox);
            let mut rng = seed_mix ^ splitmix32(gidx);
            rng = pcg(rng);
            let u1 = (rng as f32) * (1.0 / 4_294_967_296.0);
            rng = pcg(rng);
            let u2 = (rng as f32) * (1.0 / 4_294_967_296.0);
            let z = (-2.0f32 * u1.max(1e-7).ln()).sqrt() * (std::f32::consts::TAU * u2).cos();
            from_f32((mu + sigma * z).exp())
        })
        .collect();

    if blur > 0.0 {
        glare = gaussian::gaussian_blur_channel(&glare, width, height, blur);
    }
    let inv100 = from_f64(1.0 / 100.0);
    glare.par_iter_mut().for_each(|v| *v *= inv100);
    glare
}

/// Add glare in any 3-channel image space — XYZ or RGB.
///
/// `space_per_pixel_offset` is the per-color constant offset vector. For XYZ-space glare
/// this is `illuminant_xyz`. For RGB-space glare it's `M * illuminant_xyz` where M is the
/// CAT+matrix that would convert XYZ → output RGB. By linearity:
///   `M * (xyz + g * illu) = M*xyz + g * (M*illu)`
/// so applying glare in either space gives the same result.
///
/// `glare_amount` must be `width*height` Scalar values from `compute_random_glare_amount`.
pub fn add_glare_with_amount(
    image: &mut ImageBuf,
    glare_amount: &[Scalar],
    space_offset: [Scalar; 3],
) {
    debug_assert_eq!(glare_amount.len(), image.pixel_count());
    add_glare_to(&mut image.data, glare_amount, space_offset);
}

/// [`add_glare_with_amount`] for a run of interleaved pixels and their
/// amounts.
#[inline(always)]
pub fn add_glare_to(rgb: &mut [Scalar], glare_amount: &[Scalar], space_offset: [Scalar; 3]) {
    for (px, &g) in rgb.chunks_exact_mut(3).zip(glare_amount) {
        px[0] += g * space_offset[0];
        px[1] += g * space_offset[1];
        px[2] += g * space_offset[2];
    }
}

/// Add viewing glare to an XYZ image.
///
/// Port of Python `add_glare`. Generates a random glare pattern
/// using lognormal distribution, blurs it, and adds it as
/// a fraction of the illuminant.
pub fn add_glare(
    xyz: &ImageBuf,
    illuminant_xyz: [f32; 3],
    percent: f32,
    roughness: f32,
    blur: f32,
) -> ImageBuf {
    if percent <= 0.0 {
        return xyz.clone();
    }

    let n_pixels = xyz.pixel_count();
    let amount = percent;
    let sigma = roughness * amount;

    // Generate random glare amount per pixel
    let mu = (amount as f64).ln() - 0.5 * (sigma as f64 / amount as f64).powi(2).ln_1p();
    let s = ((sigma as f64 / amount as f64).powi(2).ln_1p()).sqrt();
    let dist = LogNormal::new(mu, s).unwrap_or_else(|_| LogNormal::new(0.0, 1.0).unwrap());
    let mut rng = StdRng::seed_from_u64(42);

    let mut glare_map: Vec<Scalar> = (0..n_pixels)
        .map(|_| from_f64(dist.sample(&mut rng)))
        .collect();

    // Blur the glare map
    if blur > 0.0 {
        let mut glare_img = ImageBuf::from_data(
            xyz.width,
            xyz.height,
            glare_map.iter().flat_map(|&v| [v, v, v]).collect(),
        );
        glare_img = gaussian::gaussian_blur(&glare_img, blur);
        glare_map = glare_img.extract_channel(0);
    }

    // Apply: xyz += glare_amount * illuminant_xyz / 100
    let illum = [
        from_f32(illuminant_xyz[0]),
        from_f32(illuminant_xyz[1]),
        from_f32(illuminant_xyz[2]),
    ];
    let inv100 = from_f64(1.0 / 100.0);
    let mut result = xyz.clone();
    for (i, px) in result.pixels_mut().enumerate() {
        let g = glare_map[i] * inv100;
        px[0] += g * illum[0];
        px[1] += g * illum[1];
        px[2] += g * illum[2];
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keystream_is_std_rng_s() {
        for (seed, first) in [(42, 0), (0, 3), (u64::MAX, 100)] {
            let mut rng = StdRng::seed_from_u64(seed);
            for _ in 0..first * GROUP {
                rng.next_u64();
            }
            let mut words = vec![0; 4 * GROUP];
            keystream(&stream_key(seed), first, &mut words);
            for (i, word) in words.into_iter().enumerate() {
                assert_eq!(word, rng.next_u64(), "seed {seed}, word {i} after {first} groups");
            }
        }
    }

    #[test]
    fn the_parallel_draws_are_the_serial_ones() {
        // Long enough for several rounds, with the ziggurat's wedges and tail
        // among them.
        let dist = LogNormal::new(-1.5, 0.6).unwrap();
        for n in [0, 1, 7, CHUNK - 1, CHUNK + 1, 2 * ROUND + 12345] {
            let mut rng = StdRng::seed_from_u64(42);
            let want: Vec<Scalar> = (0..n).map(|_| from_f64(dist.sample(&mut rng))).collect();
            let mut got = vec![Scalar::default(); n];
            sample_stream(42, &dist, &mut got);
            let first = got.iter().zip(&want).position(|(a, b)| a.to_bits() != b.to_bits());
            assert_eq!(first, None, "{n} draws");
        }
    }
}
