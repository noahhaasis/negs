//! Baseline JPEG encoding on every core.
//!
//! Writes the same bytes as the `image` crate's `JpegEncoder` (0.25), which
//! runs on one core: 4:4:4, the standard Huffman tables, libjpeg's quality
//! scale, and no restart markers.
//!
//! The scan is one long run of bits, where a block's place depends on all
//! blocks before it. So it's made in two passes. Strips of block rows are
//! first coded side by side, each as if it began on a byte. Once every
//! strip's length is known, so is where it starts, and the strips are
//! shifted into place side by side too. The only other tie between strips is
//! that a block's DC is coded as the difference from the block before; a
//! strip works out that one block again.

use std::io::{self, Write};

use anyhow::{Context, Result, ensure};
use rayon::prelude::*;

/// Fewest blocks in a strip, so that narrow images don't spend their time on
/// the repeated block and on tasks.
const STRIP_BLOCKS: usize = 256;

/// Largest payload of a marker segment: its length counts its own 2 bytes.
const MAX_SEGMENT: usize = 65533;

// Tables K.1 and K.2 of the JPEG standard.
#[rustfmt::skip]
const LUMA_QUANT: [u8; 64] = [
    16, 11, 10, 16,  24,  40,  51,  61,
    12, 12, 14, 19,  26,  58,  60,  55,
    14, 13, 16, 24,  40,  57,  69,  56,
    14, 17, 22, 29,  51,  87,  80,  62,
    18, 22, 37, 56,  68, 109, 103,  77,
    24, 35, 55, 64,  81, 104, 113,  92,
    49, 64, 78, 87, 103, 121, 120, 101,
    72, 92, 95, 98, 112, 100, 103,  99,
];
#[rustfmt::skip]
const CHROMA_QUANT: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99,
    18, 21, 26, 66, 99, 99, 99, 99,
    24, 26, 56, 99, 99, 99, 99, 99,
    47, 66, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99, 99, 99, 99, 99,
];

/// Where each coefficient of the zigzag order lies in the block.
#[rustfmt::skip]
const ZIGZAG: [u8; 64] = [
     0,  1,  8, 16,  9,  2,  3, 10,
    17, 24, 32, 25, 18, 11,  4,  5,
    12, 19, 26, 33, 40, 48, 41, 34,
    27, 20, 13,  6,  7, 14, 21, 28,
    35, 42, 49, 56, 57, 50, 43, 36,
    29, 22, 15, 23, 30, 37, 44, 51,
    58, 59, 52, 45, 38, 31, 39, 46,
    53, 60, 61, 54, 47, 55, 62, 63,
];

/// A Huffman table as the file holds it: how many codes there are of each
/// length from 1 to 16 bits, and the symbols in code order.
struct HuffmanSpec {
    lengths: [u8; 16],
    symbols: &'static [u8],
}

// Tables K.3 to K.6 of the JPEG standard.
#[rustfmt::skip]
const LUMA_DC: HuffmanSpec = HuffmanSpec {
    lengths: [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0],
    symbols: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};
#[rustfmt::skip]
const LUMA_AC: HuffmanSpec = HuffmanSpec {
    lengths: [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125],
    symbols: &[
        0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
        0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0,
        0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28,
        0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49,
        0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
        0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89,
        0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7,
        0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
        0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2,
        0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
        0xF9, 0xFA,
    ],
};
#[rustfmt::skip]
const CHROMA_DC: HuffmanSpec = HuffmanSpec {
    lengths: [0, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0],
    symbols: &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};
#[rustfmt::skip]
const CHROMA_AC: HuffmanSpec = HuffmanSpec {
    lengths: [0, 2, 1, 2, 4, 4, 3, 4, 7, 5, 4, 4, 0, 1, 2, 119],
    symbols: &[
        0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61, 0x71,
        0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52, 0xF0,
        0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A, 0x26,
        0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48,
        0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68,
        0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
        0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5,
        0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3,
        0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
        0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
        0xF9, 0xFA,
    ],
};

/// Code and length of each symbol.
type HuffmanCodes = [(u16, u8); 256];

const fn codes(spec: &HuffmanSpec) -> HuffmanCodes {
    let mut out = [(0, 0); 256];
    let (mut code, mut next, mut length) = (0u16, 0, 0);
    while length < 16 {
        let mut i = 0;
        while i < spec.lengths[length] {
            out[spec.symbols[next] as usize] = (code, length as u8 + 1);
            // The code of 16 ones is never given out, so this can't overflow.
            code += 1;
            next += 1;
            i += 1;
        }
        code <<= 1;
        length += 1;
    }
    out
}

static LUMA_DC_CODES: HuffmanCodes = codes(&LUMA_DC);
static LUMA_AC_CODES: HuffmanCodes = codes(&LUMA_AC);
static CHROMA_DC_CODES: HuffmanCodes = codes(&CHROMA_DC);
static CHROMA_AC_CODES: HuffmanCodes = codes(&CHROMA_AC);

/// Write 8-bit RGB (`width × height × 3`) as a JPEG with `dpi`, `exif` (a
/// TIFF block) and `icc` embedded.
pub(crate) fn write_rgb8(
    out: &mut impl Write,
    rgb: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    dpi: u16,
    exif: &[u8],
    icc: &[u8],
) -> Result<()> {
    let (Ok(w @ 1..), Ok(h @ 1..)) = (u16::try_from(width), u16::try_from(height)) else {
        anyhow::bail!("a JPEG can't be {width}×{height}: each side must be 1 to 65535 pixels");
    };
    ensure!(rgb.len() == w as usize * h as usize * 3, "RGB8 buffer size mismatch for {width}x{height}");
    let quant = [quant_table(&LUMA_QUANT, quality), quant_table(&CHROMA_QUANT, quality)];
    write_header(out, w, h, &quant, dpi, exif, icc)?;
    let scan = scan(rgb, w as usize, h as usize, &quant.map(|t| Quantiser::new(&t)));
    for part in scan {
        out.write_all(&part)?;
    }
    out.write_all(&[0xFF, 0xD9])?;
    Ok(())
}

/// libjpeg's scaling of the standard tables.
fn quant_table(standard: &[u8; 64], quality: u8) -> [u8; 64] {
    let quality = quality.clamp(1, 100) as u32;
    let scale = if quality < 50 { 5000 / quality } else { 200 - quality * 2 };
    standard.map(|v| ((v as u32 * scale + 50) / 100).clamp(1, 255) as u8)
}

fn write_segment(out: &mut impl Write, marker: u8, parts: &[&[u8]]) -> io::Result<()> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    debug_assert!(len <= MAX_SEGMENT);
    out.write_all(&[0xFF, marker])?;
    out.write_all(&(len as u16 + 2).to_be_bytes())?;
    parts.iter().try_for_each(|p| out.write_all(p))
}

fn write_header(
    out: &mut impl Write,
    width: u16,
    height: u16,
    quant: &[[u8; 64]; 2],
    dpi: u16,
    exif: &[u8],
    icc: &[u8],
) -> Result<()> {
    out.write_all(&[0xFF, 0xD8])?;
    let [d0, d1] = dpi.to_be_bytes();
    // Version 1.2, density in pixels per inch, no thumbnail.
    write_segment(out, 0xE0, &[b"JFIF\0", &[1, 2, 1, d0, d1, d0, d1, 0, 0]])?;
    if !exif.is_empty() {
        let id = b"Exif\0\0";
        ensure!(id.len() + exif.len() <= MAX_SEGMENT, "the EXIF data is too large for a JPEG");
        write_segment(out, 0xE1, &[id, exif])?;
    }
    let id = b"ICC_PROFILE\0";
    let chunks = icc.chunks(MAX_SEGMENT - id.len() - 2);
    let count = u8::try_from(chunks.len()).ok().context("the ICC profile is too large for a JPEG")?;
    for (i, chunk) in chunks.enumerate() {
        write_segment(out, 0xE2, &[id, &[i as u8 + 1, count], chunk])?;
    }
    let ([h0, h1], [w0, w1]) = (height.to_be_bytes(), width.to_be_bytes());
    // 8 bits, three components at full resolution; chroma shares its tables.
    write_segment(out, 0xC0, &[&[8, h0, h1, w0, w1, 3, 1, 0x11, 0, 2, 0x11, 1, 3, 0x11, 1]])?;
    for (i, table) in quant.iter().enumerate() {
        write_segment(out, 0xDB, &[&[i as u8], &ZIGZAG.map(|k| table[k as usize])])?;
    }
    for (id, spec) in [(0x00, &LUMA_DC), (0x10, &LUMA_AC), (0x01, &CHROMA_DC), (0x11, &CHROMA_AC)] {
        write_segment(out, 0xC4, &[&[id], &spec.lengths, spec.symbols])?;
    }
    write_segment(out, 0xDA, &[&[3, 1, 0x00, 2, 0x11, 3, 0x11, 0, 63, 0]])?;
    Ok(())
}

/// The entropy-coded data, in pieces to be written one after the other.
fn scan(rgb: &[u8], width: usize, height: usize, quant: &[Quantiser; 2]) -> Vec<Vec<u8>> {
    let columns = width.div_ceil(8);
    let rows = height.div_ceil(8);
    let strip_rows = STRIP_BLOCKS.div_ceil(columns);
    let strips: Vec<Bits> = (0..rows.div_ceil(strip_rows))
        .into_par_iter()
        .map(|i| {
            let first = i * strip_rows;
            let mut bits = Bits::new((columns * strip_rows * 32).min(1 << 20));
            let mut dc = match first {
                0 => [0; 3],
                _ => mcu(rgb, width, height, columns - 1, first - 1, quant).map(|b| b[0]),
            };
            for row in first..(first + strip_rows).min(rows) {
                for column in 0..columns {
                    let [y, cb, cr] = mcu(rgb, width, height, column, row, quant);
                    bits.put_block(&y, &mut dc[0], &LUMA_DC_CODES, &LUMA_AC_CODES);
                    bits.put_block(&cb, &mut dc[1], &CHROMA_DC_CODES, &CHROMA_AC_CODES);
                    bits.put_block(&cr, &mut dc[2], &CHROMA_DC_CODES, &CHROMA_AC_CODES);
                }
            }
            bits.finish()
        })
        .collect();

    // Each strip's first bit, and the bits that follow it: a strip ends with
    // the byte it began, which takes up to 7 bits of the next one. A block of
    // three components has at least 14. The last byte is filled with ones.
    let starts: Vec<usize> = strips
        .iter()
        .scan(0, |at, s| Some(std::mem::replace(at, *at + s.len)))
        .collect();
    let follow: Vec<u64> = strips[1..].iter().map(|s| s.words[0]).chain([u64::MAX]).collect();
    strips
        .into_par_iter()
        .zip(starts)
        .zip(follow)
        .map(|((strip, start), follow)| strip.into_bytes(start, follow))
        .collect()
}

/// Bits, first one highest.
struct Bits {
    words: Vec<u64>,
    /// The bits not yet in `words`, in the low end; what is above them has
    /// already been written.
    pending: u64,
    /// How many bits of `pending` are still free.
    free: u32,
    len: usize,
}

impl Bits {
    fn new(bytes: usize) -> Self {
        Self { words: Vec::with_capacity(bytes / 8), pending: 0, free: 64, len: 0 }
    }

    /// Append the low `count` bits of `bits` (at most 32, the rest zero).
    #[inline(always)]
    fn put(&mut self, bits: u32, count: u32) {
        if count <= self.free {
            self.pending = (self.pending << count) | bits as u64;
            self.free -= count;
        } else {
            let over = count - self.free;
            self.words.push((self.pending << self.free) | (bits >> over) as u64);
            self.pending = bits as u64;
            self.free = 64 - over;
        }
    }

    /// `symbol` and the bits of `value`, whose length is the symbol's low half.
    #[inline(always)]
    fn put_value(&mut self, run: u32, value: i16, codes: &HuffmanCodes) {
        let size = 16 - value.unsigned_abs().leading_zeros();
        let (code, length) = codes[((run << 4) | size) as usize & 0xFF];
        // A negative value is sent as the bits of the value less one.
        let bits = (value as i32 + (value as i32 >> 31)) as u32 & ((1 << size) - 1);
        self.put(((code as u32) << size) | bits, length as u32 + size);
    }

    #[inline(always)]
    fn put_block(&mut self, block: &Block, dc: &mut i16, dc_codes: &HuffmanCodes, ac_codes: &HuffmanCodes) {
        self.put_value(0, block[0] - *dc, dc_codes);
        *dc = block[0];
        let mut left = nonzero(block) & !1;
        let mut last = 0;
        while left != 0 {
            let at = left.trailing_zeros();
            let mut run = at - last - 1;
            while run > 15 {
                let (code, length) = ac_codes[0xF0];
                self.put(code as u32, length as u32);
                run -= 16;
            }
            self.put_value(run, block[at as usize & 63], ac_codes);
            last = at;
            left &= left - 1;
        }
        if last != 63 {
            let (code, length) = ac_codes[0x00];
            self.put(code as u32, length as u32);
        }
    }

    fn finish(mut self) -> Self {
        self.len = self.words.len() * 64 + (64 - self.free) as usize;
        if self.free < 64 {
            self.words.push(self.pending << self.free);
        }
        self
    }

    /// The bytes that begin in these bits when the first of them is bit
    /// `start` of the scan, with a zero after each 0xFF so that it doesn't
    /// read as a marker. `follow` is what comes after the last bit.
    fn into_bytes(self, start: usize, follow: u64) -> Vec<u8> {
        // The byte that is under way belongs to the strip before.
        let skip = start.wrapping_neg() % 8;
        let len = self.len - skip;
        let mut out = Vec::with_capacity(len / 8 + len / 512 + 16);
        // Two shifts, as one by 64 isn't allowed.
        let joined = |a: u64, b: u64| (a << skip) | (b >> 1 >> (63 - skip));
        let whole = (len / 64).min(self.words.len() - 1);
        for pair in self.words.windows(2).take(whole) {
            push_stuffed(&mut out, joined(pair[0], pair[1]), 8);
        }
        // Up to 64 bits are left, the byte under way at the end included.
        let rest = len - whole * 64;
        let mut tail = joined(self.words[whole], self.words.get(whole + 1).copied().unwrap_or(0));
        if rest < 64 {
            tail = (tail & !(u64::MAX >> rest)) | (follow >> rest);
        }
        push_stuffed(&mut out, tail, rest.div_ceil(8));
        out
    }
}

/// Append the first `count` bytes of `word`, a zero after each 0xFF.
#[inline(always)]
fn push_stuffed(out: &mut Vec<u8>, word: u64, count: usize) {
    const ONES: u64 = 0x0101_0101_0101_0101;
    let bytes = word.to_be_bytes();
    // Any byte of 0xFF, by the usual test for a zero byte in `!word`.
    if (!word).wrapping_sub(ONES) & word & (ONES << 7) == 0 {
        out.extend_from_slice(&bytes[..count]);
    } else {
        for &b in &bytes[..count] {
            out.push(b);
            if b == 0xFF {
                out.push(0);
            }
        }
    }
}

/// Quantised coefficients in zigzag order.
type Block = [i16; 64];

/// Which coefficients aren't zero, the first in the lowest bit.
#[inline(always)]
fn nonzero(block: &Block) -> u64 {
    let mut mask = 0;
    for (i, eight) in block.chunks_exact(8).enumerate() {
        let mut bits = 0u16;
        for (j, &v) in eight.iter().enumerate() {
            bits |= ((v != 0) as u16) << j;
        }
        mask |= (bits as u64) << (i * 8);
    }
    mask
}

/// Division by a quantisation table, rounded half away from zero.
struct Quantiser {
    half: [u32; 64],
    /// 2^20 / the step, rounded up.
    scale: [u32; 64],
}

impl Quantiser {
    fn new(table: &[u8; 64]) -> Self {
        Self {
            half: table.map(|q| q as u32 / 2),
            scale: table.map(|q| (1 << 20) / q as u32 + 1),
        }
    }

    /// `(v / 8) / step`. The inner division drops its remainder, as `image`
    /// does. Exact as long as `|v|` is under 2^15 − 2^10: a coefficient is at
    /// most 2^13.
    #[inline(always)]
    fn apply(&self, v: i32, i: usize) -> i16 {
        let size = ((v.unsigned_abs() >> 3) + self.half[i]) * self.scale[i] >> 20;
        let sign = v >> 31;
        ((size as i32 ^ sign) - sign) as i16
    }
}

/// The three quantised blocks at `column`, `row`. Past the right and bottom
/// edges the last pixels repeat.
#[inline(always)]
fn mcu(rgb: &[u8], width: usize, height: usize, column: usize, row: usize, quant: &[Quantiser; 2]) -> [Block; 3] {
    let mut pixels = [[0u8; 24]; 8];
    let (x0, y0) = (column * 8, row * 8);
    for (y, line) in pixels.iter_mut().enumerate() {
        let start = (y0 + y).min(height - 1) * width * 3;
        let source = &rgb[start..start + width * 3];
        if let Some(whole) = source.get(x0 * 3..x0 * 3 + 24) {
            line.copy_from_slice(whole);
        } else {
            for (x, pixel) in line.chunks_exact_mut(3).enumerate() {
                let at = (x0 + x).min(width - 1) * 3;
                pixel.copy_from_slice(&source[at..at + 3]);
            }
        }
    }

    // BT.601 in 16-bit fixed point. The half is one short, as in `image`.
    const HALF: i32 = (1 << 15) - 1;
    const MIDDLE: i32 = (128 << 16) + HALF;
    let mut samples = [[[0i32; 8]; 8]; 3];
    let [ys, cbs, crs] = &mut samples;
    for (y, line) in pixels.iter().enumerate() {
        for x in 0..8 {
            let [r, g, b] = [0, 1, 2].map(|c| line[x * 3 + c] as i32);
            ys[y][x] = (19595 * r + 38469 * g + 7471 * b + HALF) >> 16;
            cbs[y][x] = (-11059 * r - 21709 * g + 32768 * b + MIDDLE) >> 16;
            crs[y][x] = (32768 * r - 27439 * g - 5329 * b + MIDDLE) >> 16;
        }
    }
    let [y, cb, cr] = samples;
    [block(y, &quant[0]), block(cb, &quant[1]), block(cr, &quant[1])]
}

#[inline(always)]
fn block(samples: [[i32; 8]; 8], quant: &Quantiser) -> Block {
    let coefficients = dct(samples);
    let mut quantised = [0i16; 64];
    for (i, (q, &v)) in quantised.iter_mut().zip(coefficients.as_flattened()).enumerate() {
        *q = quant.apply(v, i);
    }
    ZIGZAG.map(|k| quantised[k as usize & 63])
}

fn transpose(m: [[i32; 8]; 8]) -> [[i32; 8]; 8] {
    std::array::from_fn(|y| std::array::from_fn(|x| m[x][y]))
}

/// libjpeg's accurate integer DCT (jfdctint.c, as `image` translates it),
/// scaled up by 8. Based in part on the work of the Independent JPEG Group.
///
/// Each pass takes eight lines at once, so that it compiles to vector
/// instructions; the rows are turned into columns for theirs.
#[inline(always)]
fn dct(samples: [[i32; 8]; 8]) -> [[i32; 8]; 8] {
    let mut m = transpose(samples);
    dct_pass::<true>(&mut m);
    m = transpose(m);
    dct_pass::<false>(&mut m);
    m
}

/// The DCT down the columns. `ROWS` is the first pass, over the rows, which
/// also takes 128 off the samples and leaves results scaled up by 4.
#[inline(always)]
fn dct_pass<const ROWS: bool>(m: &mut [[i32; 8]; 8]) {
    const CONST_BITS: i32 = 13;
    const PASS1_BITS: i32 = 2;
    let shift = if ROWS { CONST_BITS - PASS1_BITS } else { CONST_BITS + PASS1_BITS };
    let round = 1 << (shift - 1);
    // The odd half's rounding in the second pass is the first's, a slip in
    // `image`. Kept, since the picture would change.
    let round_odd = 1 << (CONST_BITS - PASS1_BITS - 1);
    for x in 0..8 {
        let [a0, a1, a2, a3, a4, a5, a6, a7]: [i32; 8] = std::array::from_fn(|y| m[y][x]);
        let (t0, t1, t2, t3) = (a0 + a7, a1 + a6, a2 + a5, a3 + a4);
        let (t10, t12, t11, t13) = (t0 + t3, t0 - t3, t1 + t2, t1 - t2);
        if ROWS {
            m[0][x] = (t10 + t11 - 8 * 128) << PASS1_BITS;
            m[4][x] = (t10 - t11) << PASS1_BITS;
        } else {
            m[0][x] = (t10 + t11 + 2) >> PASS1_BITS;
            m[4][x] = (t10 - t11 + 2) >> PASS1_BITS;
        }
        let z = (t12 + t13) * 4433 + round;
        m[2][x] = (z + t12 * 6270) >> shift;
        m[6][x] = (z - t13 * 15137) >> shift;

        let (t0, t1, t2, t3) = (a0 - a7, a1 - a6, a2 - a5, a3 - a4);
        let (t12, t13) = (t0 + t2, t1 + t3);
        let z = (t12 + t13) * 9633 + round_odd;
        let (t12, t13) = (z - t12 * 3196, z - t13 * 16069);
        let z = (t0 + t3) * -7373;
        m[1][x] = (t0 * 12299 + z + t12) >> shift;
        m[7][x] = (t3 * 2446 + z + t13) >> shift;
        let z = (t1 + t2) * -20995;
        m[3][x] = (t1 * 25172 + z + t13) >> shift;
        m[5][x] = (t2 * 16819 + z + t12) >> shift;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder;

    /// What saving used before this module.
    fn reference(rgb: &[u8], width: u32, height: u32, quality: u8, exif: &[u8], icc: &[u8]) -> Vec<u8> {
        use image::codecs::jpeg::{JpegEncoder, PixelDensity};
        let mut out = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
        enc.set_pixel_density(PixelDensity::dpi(300));
        enc.set_exif_metadata(exif.to_vec()).unwrap();
        enc.set_icc_profile(icc.to_vec()).unwrap();
        enc.write_image(rgb, width, height, image::ExtendedColorType::Rgb8).unwrap();
        out
    }

    fn random(seed: &mut u64) -> u8 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        (*seed >> 32) as u8
    }

    /// Noise, a smooth ramp, one flat colour, hard black and white edges, and
    /// a ramp with some grain.
    fn picture(kind: usize, width: u32, height: u32) -> Vec<u8> {
        let mut seed = 0x9E37_79B9_7F4A_7C15 ^ kind as u64;
        let mut out = Vec::new();
        for y in 0..height {
            for x in 0..width {
                for c in 0..3 {
                    let ramp = x * 200 / width + y * 40 / height + c * 7;
                    out.push(match kind {
                        0 => random(&mut seed),
                        1 => ramp as u8,
                        2 => [255, 0, 90][c as usize],
                        3 => if random(&mut seed) & 1 == 0 { 0 } else { 255 },
                        _ => ramp as u8 + random(&mut seed) % 8,
                    });
                }
            }
        }
        out
    }

    #[test]
    fn writes_the_same_bytes_as_image() {
        // The larger ones are cut into several strips.
        let sizes = [(1, 1), (7, 9), (8, 8), (16, 16), (17, 33), (1, 5000), (5000, 1), (2051, 21), (131, 403), (640, 480)];
        for (width, height) in sizes {
            for kind in 0..5 {
                let rgb = picture(kind, width, height);
                for quality in [1, 2, 25, 49, 50, 51, 75, 90, 95, 99, 100] {
                    let mut out = Vec::new();
                    write_rgb8(&mut out, &rgb, width, height, quality, 300, b"exif", b"icc").unwrap();
                    assert!(
                        out == reference(&rgb, width, height, quality, b"exif", b"icc"),
                        "{width}×{height}, picture {kind}, quality {quality}"
                    );
                }
            }
        }
    }

    #[test]
    fn long_profiles_are_split_and_impossible_files_refused() {
        let rgb = [10, 20, 30];
        let write = |exif: &[u8], icc: &[u8]| {
            let mut out = Vec::new();
            write_rgb8(&mut out, &rgb, 1, 1, 95, 300, exif, icc).map(|()| out)
        };
        let icc: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
        assert!(write(&[], &icc).unwrap() == reference(&rgb, 1, 1, 95, &[], &icc));
        assert!(write(&vec![0; 65_527], &[]).is_ok());
        assert!(write(&vec![0; 65_528], &[]).is_err());
        assert!(write_rgb8(&mut Vec::new(), &[], 0, 5, 95, 300, &[], &[]).is_err());
        let wide = vec![0; 65_536 * 3];
        assert!(write_rgb8(&mut Vec::new(), &wide, 65_536, 1, 95, 300, &[], &[]).is_err());
    }

    /// The bound in `Quantiser::apply`, against the division `image` does.
    #[test]
    fn quantising_rounds_as_the_float_division() {
        for step in 1..=255u8 {
            let quant = Quantiser::new(&[step; 64]);
            for v in -(1 << 15) + (1 << 10)..(1 << 15) - (1 << 10) {
                let want = ((v / 8) as f32 / step as f32).round() as i16;
                assert_eq!(quant.apply(v, 0), want, "{v} / 8 / {step}");
            }
        }
    }
}
