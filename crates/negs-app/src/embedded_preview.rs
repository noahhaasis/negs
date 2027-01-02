//! A RAW file's embedded JPEG previews found from its header, without
//! reading the file whole or decoding anything: what `CGImageSource` does
//! for the Mac's thumbnails. The strip and grid decode the smallest one big
//! enough, through WIC, which scales a JPEG as it decodes it (an eighth of
//! the work for a 24 MP preview shown 400 pixels wide), and know every
//! photograph's shape from the largest one's size before any is decoded.
//!
//! TIFF-based RAWs (CR2, NEF, ARW, DNG, ORF, RW2, PEF and the like): the
//! JPEGs named by `JPEGInterchangeFormat`, by a single strip with JPEG
//! compression, or by RW2's `JpgFromRaw`, in IFD0, the IFDs chained after
//! it and their SubIFDs. Olympus and OM SYSTEM ORF keep their big preview
//! in the maker note's camera settings instead. Fuji RAF: the JPEG its header points at. Canon
//! CR3 (ISO BMFF): `THMB`, `PRVW`, the preview `trak` in `mdat`, and EXIF
//! orientation from `CMT1`. Anything else (a lossless-JPEG raw strip, a
//! tiled preview, a PQ HEIF preview) finds nothing, and the caller decodes
//! the preview through rawler as before.

use std::fs::File;
use std::path::Path;

/// Reads in 16 KB blocks kept for the header walk: dozens of tiny IFD and
/// JPEG-marker reads collapse into a handful of positional reads (matching
/// macOS File Provider's 16 KB minimum fetch and Apple Silicon's page size).
const BLOCK_SIZE: usize = 16_384;

/// Upper bound on cached 16 KB blocks per open file (1 MiB), so a
/// pathological IFD chain cannot grow the cache unboundedly.
const MAX_CACHED_BLOCKS: usize = 64;

/// Sanity cap on a single embedded JPEG read, so a corrupt TIFF length
/// cannot trigger a multi-gigabyte allocation.
const MAX_JPEG_BYTES: u64 = 64 << 20;

/// One embedded JPEG: where it is and its size as stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Jpeg {
    pub offset: u64,
    pub length: u64,
    pub width: u32,
    pub height: u32,
}

impl Jpeg {
    fn long_side(&self) -> u32 {
        self.width.max(self.height)
    }
    fn ratio(&self) -> f64 {
        self.width as f64 / self.height.max(1) as f64
    }
}

/// What the header says: the previews, and the EXIF orientation (1 to 8)
/// if the file's own IFDs give one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Previews {
    pub jpegs: Vec<Jpeg>,
    pub orientation: Option<u16>,
}

/// Previews further than this from the largest one's shape are left out:
/// a camera's small thumbnail is often 4:3 with black bands round a 3:2
/// picture.
const SHAPE_TOLERANCE: f64 = 0.015;

impl Previews {
    /// The largest preview, the photograph's shape as its camera shows it.
    pub fn largest(&self) -> Option<Jpeg> {
        self.jpegs.iter().copied().max_by_key(|j| (u64::from(j.width) * u64::from(j.height), j.length))
    }

    /// The smallest preview at least `pixels` on its long side and of the
    /// largest one's shape, else the largest.
    pub fn for_size(&self, pixels: u32) -> Option<Jpeg> {
        let largest = self.largest()?;
        let shaped = |j: &&Jpeg| ((j.ratio() - largest.ratio()) / largest.ratio()).abs() <= SHAPE_TOLERANCE;
        self.jpegs.iter().filter(shaped).filter(|j| j.long_side() >= pixels).min_by_key(|j| (j.long_side(), j.length)).copied().or(Some(largest))
    }

    /// The camera's own small thumbnail (160 × 120, as a rule): the largest
    /// up to `pixels` on its long side and `bytes` long. It may be of
    /// another shape than the photograph, with black bands round it.
    pub fn small(&self, pixels: u32, bytes: u64) -> Option<Jpeg> {
        self.jpegs.iter().filter(|j| j.long_side() <= pixels && j.length <= bytes).max_by_key(|j| j.long_side()).copied()
    }

    /// Width ÷ height as shown upright: the largest preview's, turned by
    /// the orientation.
    pub fn ratio(&self) -> Option<f64> {
        let j = self.largest()?;
        let turned = self.orientation.is_some_and(|o| o >= 5);
        Some(if turned { j.height as f64 / j.width.max(1) as f64 } else { j.ratio() })
    }
}

/// An open RAW file whose header has been scanned for embedded JPEGs.
/// Keeps the file handle and cached 16 KB header blocks so reading the
/// chosen preview needs no second open.
pub struct Open {
    reader: FileReader,
    previews: Previews,
}

impl Open {
    pub fn previews(&self) -> &Previews {
        &self.previews
    }

    /// Reads the bytes of `jpeg` from this already-open file.
    pub fn bytes(&mut self, jpeg: &Jpeg) -> Option<Vec<u8>> {
        if jpeg.length > MAX_JPEG_BYTES {
            return None;
        }
        let len = usize::try_from(jpeg.length).ok()?;
        self.reader.read(jpeg.offset, len)
    }
}

/// Opens `path` and scans its header for embedded JPEGs; `None` if it has
/// none this can find (or can't be read).
pub fn open(path: &Path) -> Option<Open> {
    let mut reader = FileReader::open(path)?;
    let previews = find_in(&mut reader)?;
    (!previews.jpegs.is_empty()).then_some(Open { reader, previews })
}

/// Reads `path`'s header for its embedded JPEGs; `None` if it has none this
/// can find (or can't be read).
pub fn find(path: &Path) -> Option<Previews> {
    open(path).map(|o| o.previews)
}

/// The bytes of `jpeg` in `path`.
pub fn bytes(path: &Path, jpeg: &Jpeg) -> Option<Vec<u8>> {
    if jpeg.length > MAX_JPEG_BYTES {
        return None;
    }
    let len = usize::try_from(jpeg.length).ok()?;
    FileReader::open(path)?.read(jpeg.offset, len)
}

pub(crate) trait At {
    fn read(&mut self, offset: u64, length: usize) -> Option<Vec<u8>>;
    fn size(&self) -> u64;
}

#[cfg(unix)]
fn read_exact_at(file: &mut File, buf: &mut [u8], offset: u64) -> Option<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset).ok()
}

#[cfg(windows)]
fn read_exact_at(file: &mut File, mut buf: &mut [u8], mut offset: u64) -> Option<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        match file.seek_read(buf, offset) {
            Ok(0) => return None,
            Ok(n) => {
                buf = &mut buf[n..];
                offset = offset.checked_add(n as u64)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        }
    }
    Some(())
}

#[cfg(not(any(unix, windows)))]
fn read_exact_at(file: &mut File, buf: &mut [u8], offset: u64) -> Option<()> {
    use std::io::{Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(offset)).ok()?;
    file.read_exact(buf).ok()
}

pub(crate) struct FileReader {
    file: File,
    size: u64,
    blocks: Vec<(u64, Vec<u8>)>,
}

impl FileReader {
    pub(crate) fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let size = file.metadata().ok()?.len();
        Some(Self { file, size, blocks: Vec::with_capacity(8) })
    }

    fn direct(&mut self, offset: u64, length: usize) -> Option<Vec<u8>> {
        let mut buffer = vec![0u8; length];
        read_exact_at(&mut self.file, &mut buffer, offset)?;
        Some(buffer)
    }

    fn block(&mut self, index: u64) -> Option<&[u8]> {
        if let Some(pos) = self.blocks.iter().position(|(i, _)| *i == index) {
            return Some(&self.blocks[pos].1);
        }
        let start = index.checked_mul(BLOCK_SIZE as u64)?;
        let len = self.size.saturating_sub(start).min(BLOCK_SIZE as u64) as usize;
        if len == 0 {
            return None;
        }
        let data = self.direct(start, len)?;
        if self.blocks.len() >= MAX_CACHED_BLOCKS {
            self.blocks.remove(0);
        }
        self.blocks.push((index, data));
        self.blocks.last().map(|(_, b)| b.as_slice())
    }
}

impl At for FileReader {
    fn read(&mut self, offset: u64, length: usize) -> Option<Vec<u8>> {
        if offset.checked_add(length as u64)? > self.size {
            return None;
        }
        if length == 0 {
            return Some(Vec::new());
        }
        // Large reads (e.g. the chosen JPEG itself) go straight to disk
        // without polluting or copying through the 16 KB header cache.
        if length > 2 * BLOCK_SIZE {
            return self.direct(offset, length);
        }
        let mut out = Vec::with_capacity(length);
        let block_size = BLOCK_SIZE as u64;
        let mut p = offset;
        let end = offset + length as u64;
        while p < end {
            let index = p / block_size;
            let start = (p - index * block_size) as usize;
            let block = self.block(index)?;
            let take = block.len().checked_sub(start)?.min((end - p) as usize);
            if take == 0 {
                return None;
            }
            out.extend_from_slice(&block[start..start + take]);
            p += take as u64;
        }
        Some(out)
    }
    fn size(&self) -> u64 {
        self.size
    }
}

impl At for &[u8] {
    fn read(&mut self, offset: u64, length: usize) -> Option<Vec<u8>> {
        let start = usize::try_from(offset).ok()?;
        self.get(start..start.checked_add(length)?).map(<[u8]>::to_vec)
    }
    fn size(&self) -> u64 {
        self.len() as u64
    }
}

pub(crate) fn find_in(at: &mut impl At) -> Option<Previews> {
    let head = at.read(0, 16.min(at.size() as usize))?;
    if head.len() >= 16 && &head[..15] == b"FUJIFILMCCD-RAW" {
        return raf(at);
    }
    if head.len() >= 12 && &head[4..12] == b"ftypcrx " {
        return cr3(at);
    }
    tiff_previews(at, &head)
}

fn tiff_walk(at: &mut impl At, head: &[u8]) -> Option<Walk> {
    if head.len() < 8 {
        return None;
    }
    let little = match &head[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let e = Endian(little);
    // TIFF's 42, Olympus' "RO"/"RS" and Panasonic's 0x55.
    if !matches!(e.u16(&head[2..4]), 42 | 0x4f52 | 0x5352 | 0x55) {
        return None;
    }
    let mut walk = Walk { e, jpegs: vec![], orientation: None, visited: vec![] };
    let first = u64::from(e.u32(&head[4..8]));
    walk.chain(at, first, 0);
    Some(walk)
}

fn tiff_previews(at: &mut impl At, head: &[u8]) -> Option<Previews> {
    let walk = tiff_walk(at, head)?;
    let mut jpegs = vec![];
    for (offset, length) in walk.jpegs {
        if let Some(jpeg) = jpeg_at(at, offset, length) {
            if !jpegs.iter().any(|j: &Jpeg| j.offset == jpeg.offset) {
                jpegs.push(jpeg);
            }
        }
    }
    Some(Previews { jpegs, orientation: walk.orientation })
}

fn tiff_orientation(at: &mut impl At, head: &[u8]) -> Option<u16> {
    tiff_walk(at, head)?.orientation
}

/// Sub-slice view over `At` for embedded TIFF blocks (e.g. CR3 `CMT1`).
pub(crate) struct SliceAt<'a, A: At> {
    pub(crate) inner: &'a mut A,
    pub(crate) base: u64,
    pub(crate) len: u64,
}

impl<A: At> At for SliceAt<'_, A> {
    fn read(&mut self, offset: u64, length: usize) -> Option<Vec<u8>> {
        if offset.checked_add(length as u64)? > self.len {
            return None;
        }
        self.inner.read(self.base.checked_add(offset)?, length)
    }
    fn size(&self) -> u64 {
        self.len
    }
}

/// The `uuid` box in a CR3's `moov` that holds its EXIF (`CMT1`…) and `THMB`.
pub(crate) const CANON_UUID: [u8; 16] = [0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48];

/// Sanity cap on the boxes looked through at one level.
const MAX_BOXES: usize = 64;

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// An ISO BMFF box at `pos`: its type, and where its payload starts and ends.
pub(crate) fn box_header(at: &mut impl At, pos: u64, limit: u64) -> Option<([u8; 4], u64, u64)> {
    if pos.checked_add(8)? > limit {
        return None;
    }
    let h = at.read(pos, 8)?;
    let size32 = u64::from(be32(&h[0..4]));
    let typ = [h[4], h[5], h[6], h[7]];
    let (payload, end) = match size32 {
        0 => (pos + 8, limit),
        1 => {
            let ext = at.read(pos + 8, 8)?;
            let size64 = be64(&ext);
            if size64 < 16 {
                return None;
            }
            (pos + 16, pos.checked_add(size64)?)
        }
        s if s >= 8 => (pos + 8, pos.checked_add(s)?),
        _ => return None,
    };
    (payload <= end && end <= limit).then_some((typ, payload, end))
}

/// The first `target` box from `cur`: where its payload starts and ends.
pub(crate) fn find_child(at: &mut impl At, mut cur: u64, end: u64, target: &[u8; 4]) -> Option<(u64, u64)> {
    for _ in 0..MAX_BOXES {
        let (typ, p, e) = box_header(at, cur, end)?;
        if &typ == target {
            return Some((p, e));
        }
        cur = e;
    }
    None
}

/// Canon CR3 (ISO BMFF): walks top-level boxes (`moov`, preview `uuid`),
/// skipping `mdat`, to find `THMB`, `PRVW`, any JPEG `trak` sample, and
/// EXIF orientation from `CMT1`.
fn cr3(at: &mut impl At) -> Option<Previews> {
    const CANON_PREVIEW_UUID: [u8; 16] = [0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16];

    fn trak_sample0(at: &mut impl At, pos: u64, end: u64) -> Option<(u64, u64)> {
        let (p, e) = find_child(at, pos, end, b"mdia")?;
        let (p, e) = find_child(at, p, e, b"minf")?;
        let (p, e) = find_child(at, p, e, b"stbl")?;
        stbl_sample0(at, p, e)
    }

    fn stbl_sample0(at: &mut impl At, mut cur: u64, end: u64) -> Option<(u64, u64)> {
        let (mut offset, mut size) = (None, None);
        for _ in 0..MAX_BOXES {
            let Some((typ, p, e)) = box_header(at, cur, end) else { break };
            match &typ {
                b"stsz" if e - p >= 12 => {
                    if let Some(b) = at.read(p, 12) {
                        let fixed = be32(&b[4..8]);
                        let count = be32(&b[8..12]);
                        if fixed > 0 {
                            size = Some(u64::from(fixed));
                        } else if count > 0 && e - p >= 16 {
                            size = at.read(p + 12, 4).map(|s| u64::from(be32(&s)));
                        }
                    }
                }
                b"co64" if e - p >= 16 => {
                    if let Some(b) = at.read(p, 16) {
                        if be32(&b[4..8]) > 0 {
                            offset = Some(be64(&b[8..16]));
                        }
                    }
                }
                b"stco" if e - p >= 12 => {
                    if let Some(b) = at.read(p, 12) {
                        if be32(&b[4..8]) > 0 {
                            offset = Some(u64::from(be32(&b[8..12])));
                        }
                    }
                }
                _ => {}
            }
            cur = e;
        }
        Some((offset?, size?))
    }

    let limit = at.size();
    let mut candidates: Vec<(u64, u64)> = vec![];
    let mut orientation: Option<u16> = None;
    let mut cur = 0u64;
    for _ in 0..MAX_BOXES {
        let Some((typ, payload, end)) = box_header(at, cur, limit) else { break };
        match &typ {
            b"moov" => {
                let mut mcur = payload;
                for _ in 0..MAX_BOXES {
                    let Some((mtyp, mp, me)) = box_header(at, mcur, end) else { break };
                    match &mtyp {
                        b"uuid" if me - mp >= 16 => {
                            if at.read(mp, 16).as_deref() == Some(&CANON_UUID) {
                                let mut ccur = mp + 16;
                                for _ in 0..MAX_BOXES {
                                    let Some((ctyp, cp, ce)) = box_header(at, ccur, me) else { break };
                                    match &ctyp {
                                        b"CMT1" if orientation.is_none() && ce - cp >= 8 => {
                                            let mut slice = SliceAt { inner: at, base: cp, len: ce - cp };
                                            if let Some(head) = slice.read(0, 8) {
                                                orientation = tiff_orientation(&mut slice, &head);
                                            }
                                        }
                                        b"THMB" if ce - cp > 16 => {
                                            let avail = ce - cp - 16;
                                            let len = at
                                                .read(cp, 12)
                                                .map(|h| u64::from(be32(&h[8..12])))
                                                .filter(|&n| (64..=avail).contains(&n))
                                                .unwrap_or(avail);
                                            candidates.push((cp + 16, len));
                                        }
                                        _ => {}
                                    }
                                    ccur = ce;
                                }
                            }
                        }
                        b"trak" => {
                            if let Some(sample) = trak_sample0(at, mp, me) {
                                candidates.push(sample);
                            }
                        }
                        _ => {}
                    }
                    mcur = me;
                }
            }
            b"uuid" if end - payload > 48 => {
                if at.read(payload, 16).as_deref() == Some(&CANON_PREVIEW_UUID) {
                    if let Some(xdata) = at.read(payload + 16, 32) {
                        if &xdata[12..16] == b"PRVW" {
                            let jpeg_offset = payload + 48;
                            let avail = end - jpeg_offset;
                            let stored = u64::from(be32(&xdata[28..32]));
                            let len = if (64..=avail).contains(&stored) { stored } else { avail };
                            candidates.push((jpeg_offset, len));
                        }
                    }
                }
            }
            _ => {}
        }
        cur = end;
    }

    let mut jpegs = vec![];
    for (offset, length) in candidates {
        if let Some(jpeg) = jpeg_at(at, offset, length) {
            if !jpegs.iter().any(|j: &Jpeg| j.offset == jpeg.offset) {
                jpegs.push(jpeg);
            }
        }
    }
    (!jpegs.is_empty()).then_some(Previews { jpegs, orientation })
}

/// RAF: the header's JPEG offset and length at 84 and 88, big-endian,
/// plus EXIF orientation from the embedded JPEG's APP1 header if present.
fn raf(at: &mut impl At) -> Option<Previews> {
    let field = at.read(84, 8)?;
    let e = Endian(false);
    let (offset, length) = (u64::from(e.u32(&field[..4])), u64::from(e.u32(&field[4..])));
    let jpeg = jpeg_at(at, offset, length)?;
    let orientation = jpeg_exif_orientation(at, jpeg.offset, jpeg.length);
    Some(Previews { jpegs: vec![jpeg], orientation })
}

/// Reads EXIF orientation (1..=8) from a JPEG's APP1 (`Exif\0\0`) segment.
fn jpeg_exif_orientation(at: &mut impl At, offset: u64, length: u64) -> Option<u16> {
    jpeg_exif(at, offset, length, |tiff| {
        let head = tiff.read(0, 8)?;
        tiff_orientation(tiff, &head)
    })
}

/// What `read` finds in the first EXIF block (a TIFF of its own) it finds
/// something in, of the JPEG at `offset`.
pub(crate) fn jpeg_exif<A: At, T>(at: &mut A, offset: u64, length: u64, mut read: impl FnMut(&mut SliceAt<'_, A>) -> Option<T>) -> Option<T> {
    let mut p = offset.checked_add(2)?;
    let end = offset.checked_add(length)?;
    for _ in 0..64 {
        if p + 4 > end {
            return None;
        }
        let marker = at.read(p, 4)?;
        if marker[0] != 0xff {
            return None;
        }
        let kind = marker[1];
        if kind == 0xff {
            p += 1;
            continue;
        }
        if matches!(kind, 0xd8 | 0xd9 | 0xda) {
            return None;
        }
        let len = u64::from(u16::from_be_bytes([marker[2], marker[3]]));
        if len < 2 {
            return None;
        }
        let seg_end = p.checked_add(2)?.checked_add(len)?;
        if seg_end > end {
            return None;
        }
        if kind == 0xe1 && len >= 16 {
            let payload_start = p + 4;
            if at.read(payload_start, 6).as_deref() == Some(b"Exif\0\0") {
                let tiff_base = payload_start + 6;
                let mut slice = SliceAt { inner: at, base: tiff_base, len: seg_end - tiff_base };
                if let Some(found) = read(&mut slice) {
                    return Some(found);
                }
            }
        }
        p = seg_end;
    }
    None
}

#[derive(Clone, Copy)]
pub(crate) struct Endian(pub(crate) bool);

impl Endian {
    pub(crate) fn u16(self, b: &[u8]) -> u16 {
        let b = [b[0], b[1]];
        if self.0 { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }
    }
    pub(crate) fn u32(self, b: &[u8]) -> u32 {
        let b = [b[0], b[1], b[2], b[3]];
        if self.0 { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    }
}

struct Walk {
    e: Endian,
    jpegs: Vec<(u64, u64)>,
    orientation: Option<u16>,
    visited: Vec<u64>,
}

const MAX_IFDS: usize = 32;
const MAX_ENTRIES: usize = 1000;

impl Walk {
    /// An IFD and those chained after it.
    fn chain(&mut self, at: &mut impl At, mut offset: u64, depth: u32) {
        let mut ifd0 = depth == 0;
        while offset != 0 && self.visited.len() < MAX_IFDS && !self.visited.contains(&offset) {
            self.visited.push(offset);
            let Some(next) = self.ifd(at, offset, depth, ifd0) else { return };
            ifd0 = false;
            offset = next;
        }
    }

    /// Reads one IFD's previews; the next IFD's offset.
    fn ifd(&mut self, at: &mut impl At, offset: u64, depth: u32, ifd0: bool) -> Option<u64> {
        let e = self.e;
        let count = usize::from(e.u16(&at.read(offset, 2)?));
        if count == 0 || count > MAX_ENTRIES {
            return None;
        }
        let table = at.read(offset + 2, count * 12 + 4)?;
        let (mut interchange, mut interchange_length) = (None, None);
        let (mut strip, mut strip_length, mut compression) = (None, None, None);
        let mut subs = vec![];
        let mut exif = None;
        let mut note = None;
        for entry in table[..count * 12].chunks_exact(12) {
            let (tag, kind, n) = (e.u16(&entry[0..2]), e.u16(&entry[2..4]), e.u32(&entry[4..8]));
            let value = &entry[8..12];
            // The first value of a SHORT or LONG.
            let first = || match kind {
                3 => Some(u64::from(e.u16(value))),
                4 | 13 => Some(u64::from(e.u32(value))),
                _ => None,
            };
            match tag {
                0x0103 => compression = first(),
                0x0111 if n == 1 => strip = first(),
                0x0117 if n == 1 => strip_length = first(),
                0x0201 => interchange = first(),
                0x0202 => interchange_length = first(),
                // RW2's JpgFromRaw: the JPEG's bytes as the value.
                0x002e if kind == 7 && n > 4 => self.jpegs.push((u64::from(e.u32(value)), u64::from(n))),
                0x0112 if ifd0 || self.orientation.is_none() => {
                    if let Some(o) = first().filter(|o| (1..=8).contains(o)) {
                        if ifd0 || self.orientation.is_none() {
                            self.orientation = Some(o as u16);
                        }
                    }
                }
                0x014a if depth < 3 => {
                    if n == 1 {
                        subs.extend(first());
                    } else if kind == 4 || kind == 13 {
                        let n = (n as usize).min(MAX_IFDS);
                        if let Some(list) = at.read(u64::from(e.u32(value)), n * 4) {
                            subs.extend(list.chunks_exact(4).map(|c| u64::from(e.u32(c))));
                        }
                    }
                }
                0x8769 if depth < 3 => exif = first(),
                0x927c if kind == 7 && n > 16 => note = Some(u64::from(e.u32(value))),
                _ => {}
            }
        }
        if let (Some(o), Some(l)) = (interchange, interchange_length) {
            self.jpegs.push((o, l));
        }
        // A single strip of old- or new-style JPEG (a lossless raw is
        // weeded out by its SOF3).
        if let (Some(o), Some(l), Some(6 | 7)) = (strip, strip_length, compression) {
            self.jpegs.push((o, l));
        }
        for sub in subs {
            self.chain(at, sub, depth + 1);
        }
        self.jpegs.extend(note.and_then(|note| olympus_preview(at, note, e)));
        if let Some(exif) = exif {
            // Its orientation, when IFD0 has none, and an Olympus' maker note.
            if !self.visited.contains(&exif) && self.visited.len() < MAX_IFDS {
                self.visited.push(exif);
                let _ = self.ifd(at, exif, depth + 1, false);
            }
        }
        Some(u64::from(e.u32(&table[count * 12..])))
    }
}

/// Where the preview of an Olympus or OM SYSTEM photograph is, whose maker
/// note is at `note`: `PreviewImageStart` and `PreviewImageLength` in its
/// CameraSettings directory. Another maker's note gives `None`.
fn olympus_preview(at: &mut impl At, note: u64, e: Endian) -> Option<(u64, u64)> {
    let head = at.read(note, 16)?;
    // The directory follows the name and, but in the oldest, a byte order.
    // Offsets count from the note, in the oldest from the file.
    let (ifd, base, e) = if head.starts_with(b"OLYMPUS\0") {
        (note + 12, note, Endian(&head[8..10] == b"II"))
    } else if head.starts_with(b"OM SYSTEM\0") {
        (note + 16, note, Endian(&head[12..14] == b"II"))
    } else if head.starts_with(b"OLYMP\0") {
        (note + 8, 0, e)
    } else {
        return None;
    };
    // Named by its offset, or held as the entry's bytes, which are there too.
    let settings = base.checked_add(value_of(at, e, ifd, 0x2020, &[4, 7, 13])?)?;
    let start = value_of(at, e, settings, 0x0101, &[4])?;
    let length = value_of(at, e, settings, 0x0102, &[4])?;
    Some((base.checked_add(start)?, length))
}

/// The four bytes `tag` holds in the directory at `ifd`, if it's of one of
/// `kinds`.
fn value_of(at: &mut impl At, e: Endian, ifd: u64, tag: u16, kinds: &[u16]) -> Option<u64> {
    let count = usize::from(e.u16(&at.read(ifd, 2)?)).min(MAX_ENTRIES);
    let table = at.read(ifd.checked_add(2)?, count * 12)?;
    let entry = table.chunks_exact(12).find(|entry| e.u16(&entry[0..2]) == tag)?;
    kinds.contains(&e.u16(&entry[2..4])).then(|| u64::from(e.u32(&entry[8..12])))
}

/// A baseline or progressive JPEG at `offset`: its stored size from its
/// frame header. A lossless or arithmetic one (a raw strip), or anything
/// else, gives `None`.
fn jpeg_at(at: &mut impl At, offset: u64, length: u64) -> Option<Jpeg> {
    if !(64..=MAX_JPEG_BYTES).contains(&length) || offset.checked_add(length)? > at.size() {
        return None;
    }
    if at.read(offset, 2)? != [0xff, 0xd8] {
        return None;
    }
    let mut p = offset + 2;
    let end = offset + length;
    for _ in 0..64 {
        if p + 4 > end {
            return None;
        }
        let marker = at.read(p, 4)?;
        if marker[0] != 0xff {
            return None;
        }
        let kind = marker[1];
        if kind == 0xff {
            p += 1;
            continue;
        }
        let len = u64::from(u16::from_be_bytes([marker[2], marker[3]]));
        match kind {
            0xc0..=0xc2 => {
                let sof = at.read(p + 4, 5)?;
                let height = u32::from(u16::from_be_bytes([sof[1], sof[2]]));
                let width = u32::from(u16::from_be_bytes([sof[3], sof[4]]));
                return (width > 0 && height > 0).then_some(Jpeg { offset, length, width, height });
            }
            // Lossless, hierarchical or arithmetic: not a picture WIC shows.
            0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => return None,
            0xd8 | 0xd9 | 0xda => return None,
            _ => {
                if len < 2 {
                    return None;
                }
                p = p.checked_add(2)?.checked_add(len)?;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian TIFF: IFD0 with an orientation and a JPEG by
    /// JPEGInterchangeFormat, one SubIFD with a bigger JPEG strip, and a
    /// lossless-JPEG raw strip in another.
    fn tiff() -> Vec<u8> {
        fn jpeg(sof: u8, w: u16, h: u16) -> Vec<u8> {
            let mut j = vec![0xff, 0xd8, 0xff, 0xe1, 0x00, 0x04, 0, 0, 0xff, sof, 0x00, 0x11, 8];
            j.extend(h.to_be_bytes());
            j.extend(w.to_be_bytes());
            j.resize(200, 0);
            j
        }
        fn entry(tag: u16, kind: u16, n: u32, value: u32) -> Vec<u8> {
            let mut e = tag.to_le_bytes().to_vec();
            e.extend(kind.to_le_bytes());
            e.extend(n.to_le_bytes());
            e.extend(value.to_le_bytes());
            e
        }
        let small = jpeg(0xc0, 640, 480);
        let big = jpeg(0xc0, 6000, 4000);
        let mid = jpeg(0xc2, 1620, 1080);
        let raw = jpeg(0xc3, 6000, 4000);
        let mut f = b"II*\0".to_vec();
        f.extend(8u32.to_le_bytes());
        // IFD0 at 8: 4 entries.
        let ifd0 = 8;
        let sub_list = ifd0 + 2 + 4 * 12 + 4;
        let sub_a = sub_list + 8;
        let sub_b = sub_a + 2 + 3 * 12 + 4;
        let data = sub_b + 2 + 3 * 12 + 4;
        let (small_at, big_at, mid_at, raw_at) = (data, data + 200, data + 400, data + 600);
        f.extend(4u16.to_le_bytes());
        f.extend(entry(0x0112, 3, 1, 6));
        f.extend(entry(0x014a, 4, 2, sub_list));
        f.extend(entry(0x0201, 4, 1, small_at));
        f.extend(entry(0x0202, 4, 1, 200));
        f.extend(0u32.to_le_bytes());
        f.extend(sub_a.to_le_bytes());
        f.extend(sub_b.to_le_bytes());
        f.extend(3u16.to_le_bytes());
        f.extend(entry(0x0103, 3, 1, 6));
        f.extend(entry(0x0111, 4, 1, big_at));
        f.extend(entry(0x0117, 4, 1, 200));
        f.extend(0u32.to_le_bytes());
        f.extend(3u16.to_le_bytes());
        f.extend(entry(0x0103, 3, 1, 7));
        f.extend(entry(0x0111, 4, 1, raw_at));
        f.extend(entry(0x0117, 4, 1, 200));
        f.extend(0u32.to_le_bytes());
        assert_eq!(f.len() as u32, data, "layout");
        let _ = mid_at;
        f.extend(small);
        f.extend(big);
        f.extend(mid);
        f.extend(raw);
        f
    }

    #[test]
    fn finds_the_baseline_and_progressive_previews_and_not_the_lossless_raw() {
        let file = tiff();
        let previews = find_in(&mut file.as_slice()).unwrap();
        let sizes: Vec<(u32, u32)> = previews.jpegs.iter().map(|j| (j.width, j.height)).collect();
        assert_eq!(sizes, vec![(640, 480), (6000, 4000)], "the 1620 one isn't named by any IFD");
        assert_eq!(previews.orientation, Some(6));
        assert_eq!(previews.largest().unwrap().width, 6000);
        // Turned a quarter: 4000 wide, 6000 high.
        assert!((previews.ratio().unwrap() - 4000.0 / 6000.0).abs() < 1e-9);
    }

    /// An ORF: IFD0 with an orientation and the EXIF, whose maker note, `head`
    /// first, has the preview's place in its camera settings.
    fn orf(head: &[u8], from_note: bool, settings_kind: u16) -> Vec<u8> {
        fn ifd(entries: &[(u16, u16, u32, u32)]) -> Vec<u8> {
            let mut out = (entries.len() as u16).to_le_bytes().to_vec();
            for &(tag, kind, n, value) in entries {
                out.extend(tag.to_le_bytes());
                out.extend(kind.to_le_bytes());
                out.extend(n.to_le_bytes());
                out.extend(value.to_le_bytes());
            }
            out.extend(0u32.to_le_bytes());
            out
        }
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 8];
        jpeg.extend(2400u16.to_be_bytes());
        jpeg.extend(3200u16.to_be_bytes());
        jpeg.resize(200, 0);
        let exif = 8 + 2 + 2 * 12 + 4;
        let note = exif + 2 + 12 + 4;
        let settings = note + head.len() as u32 + 2 + 12 + 4;
        let preview = settings + 2 + 2 * 12 + 4;
        let base = if from_note { note } else { 0 };
        let mut f = b"IIRO".to_vec();
        f.extend(8u32.to_le_bytes());
        f.extend(ifd(&[(0x0112, 3, 1, 8), (0x8769, 4, 1, exif)]));
        f.extend(ifd(&[(0x927c, 7, preview - note, note)]));
        f.extend(head);
        f.extend(ifd(&[(0x2020, settings_kind, if settings_kind == 7 { 30 } else { 1 }, settings - base)]));
        f.extend(ifd(&[(0x0101, 4, 1, preview - base), (0x0102, 4, 1, 200)]));
        assert_eq!(f.len() as u32, preview, "layout");
        f.extend(jpeg);
        f
    }

    #[test]
    fn finds_the_preview_in_an_olympus_maker_note() {
        for (head, from_note) in [(&b"OLYMPUS\0II\x03\0"[..], true), (b"OM SYSTEM\0\0\0II\x04\0", true), (b"OLYMP\0\x01\0", false)] {
            for kind in [13, 4, 7] {
                let file = orf(head, from_note, kind);
                let previews = find_in(&mut file.as_slice()).unwrap();
                assert_eq!(previews.jpegs.iter().map(|j| (j.width, j.height)).collect::<Vec<_>>(), [(3200, 2400)], "{head:?}, {kind}");
                assert_eq!(previews.orientation, Some(8));
                // Cut anywhere, it finds nothing and doesn't fail.
                for end in 0..file.len() - 200 {
                    assert!(find_in(&mut &file[..end]).is_none_or(|p| p.jpegs.is_empty()));
                }
            }
        }
        // Another maker's note is left alone.
        let file = orf(b"Panasonic\0\0\0", true, 13);
        assert!(find_in(&mut file.as_slice()).unwrap().jpegs.is_empty());
    }

    #[test]
    fn the_smallest_big_enough_of_the_largest_ones_shape() {
        let j = |w, h| Jpeg { offset: u64::from(w), length: 1000, width: w, height: h };
        let previews = Previews { jpegs: vec![j(160, 120), j(1620, 1080), j(6000, 4000), j(570, 380)], orientation: None };
        assert_eq!(previews.for_size(432).unwrap().width, 570);
        assert_eq!(previews.for_size(768).unwrap().width, 1620);
        assert_eq!(previews.for_size(8000).unwrap().width, 6000);
        // The 4:3 one is never chosen, however small the size.
        assert_eq!(previews.for_size(100).unwrap().width, 570);
    }

    #[test]
    fn nothing_from_what_isnt_tiff_or_raf() {
        assert!(find_in(&mut b"\0\0\0\x18ftypcrx \0\0\0\x01".as_slice()).is_none());
        assert!(find_in(&mut b"short".as_slice()).is_none());
    }

    #[test]
    fn finds_raf_preview_and_app1_orientation() {
        // Minimal little-endian TIFF with IFD0 orientation = 8 (90° CCW).
        let mut exif_tiff = b"II*\0".to_vec();
        exif_tiff.extend(8u32.to_le_bytes());
        exif_tiff.extend(1u16.to_le_bytes());
        exif_tiff.extend(0x0112u16.to_le_bytes());
        exif_tiff.extend(3u16.to_le_bytes());
        exif_tiff.extend(1u32.to_le_bytes());
        exif_tiff.extend(8u32.to_le_bytes());
        exif_tiff.extend(0u32.to_le_bytes());

        let mut app1_payload = b"Exif\0\0".to_vec();
        app1_payload.extend(&exif_tiff);
        let app1_len = (app1_payload.len() + 2) as u16;

        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend(app1_len.to_be_bytes());
        jpeg.extend(&app1_payload);
        jpeg.extend([0xff, 0xc0, 0x00, 0x11, 8]);
        jpeg.extend(4000u16.to_be_bytes()); // height
        jpeg.extend(6000u16.to_be_bytes()); // width
        jpeg.resize(256, 0);

        let mut raf_file = b"FUJIFILMCCD-RAW 0201".to_vec();
        raf_file.resize(84, 0);
        let offset = 160u32;
        raf_file.extend(offset.to_be_bytes());
        raf_file.extend((jpeg.len() as u32).to_be_bytes());
        raf_file.resize(offset as usize, 0);
        raf_file.extend(&jpeg);
        raf_file.resize(raf_file.len() + 512, 0);

        let previews = find_in(&mut raf_file.as_slice()).unwrap();
        assert_eq!(previews.jpegs, vec![Jpeg { offset: 160, length: jpeg.len() as u64, width: 6000, height: 4000 }]);
        assert_eq!(previews.orientation, Some(8));
        assert!((previews.ratio().unwrap() - 4000.0 / 6000.0).abs() < 1e-9);
    }

    #[test]
    fn finds_cr3_thmb_prvw_trak_and_cmt1_orientation() {
        fn make_jpeg(w: u16, h: u16) -> Vec<u8> {
            let mut j = vec![0xff, 0xd8, 0xff, 0xe1, 0x00, 0x04, 0, 0, 0xff, 0xc0, 0x00, 0x11, 8];
            j.extend(h.to_be_bytes());
            j.extend(w.to_be_bytes());
            j.resize(200, 0);
            j
        }
        fn bmff_box(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            let mut b = ((8 + payload.len()) as u32).to_be_bytes().to_vec();
            b.extend_from_slice(typ);
            b.extend_from_slice(payload);
            b
        }
        fn trak_box(sample_offset: u64, sample_size: u32) -> Vec<u8> {
            let mut stsz = vec![0u8; 4]; // version/flags
            stsz.extend(sample_size.to_be_bytes());
            stsz.extend(1u32.to_be_bytes());
            let mut co64 = vec![0u8; 4];
            co64.extend(1u32.to_be_bytes());
            co64.extend(sample_offset.to_be_bytes());
            let mut stbl = bmff_box(b"stsz", &stsz);
            stbl.extend(bmff_box(b"co64", &co64));
            let minf = bmff_box(b"minf", &bmff_box(b"stbl", &stbl));
            let mdia = bmff_box(b"mdia", &minf);
            bmff_box(b"trak", &mdia)
        }

        // CMT1: minimal little-endian TIFF with IFD0 orientation = 6.
        let mut cmt1 = b"II*\0".to_vec();
        cmt1.extend(8u32.to_le_bytes());
        cmt1.extend(1u16.to_le_bytes());
        cmt1.extend(0x0112u16.to_le_bytes());
        cmt1.extend(3u16.to_le_bytes());
        cmt1.extend(1u32.to_le_bytes());
        cmt1.extend(6u32.to_le_bytes());
        cmt1.extend(0u32.to_le_bytes());

        // THMB: 16-byte header + 160x120 JPEG.
        let mut thmb_payload = vec![0u8; 16];
        thmb_payload.extend(make_jpeg(160, 120));

        // Canon moov/uuid box containing CMT1 + THMB.
        let mut canon_uuid: Vec<u8> = [0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48].into();
        canon_uuid.extend(bmff_box(b"CMT1", &cmt1));
        canon_uuid.extend(bmff_box(b"THMB", &thmb_payload));
        let canon_uuid_box = bmff_box(b"uuid", &canon_uuid);

        // PRVW top-level uuid box (16-byte UUID + 32-byte header with "PRVW" at +12 + 1620x1080 JPEG).
        let mut prvw_uuid: Vec<u8> = [0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16].into();
        let mut xdata = vec![0u8; 32];
        xdata[12..16].copy_from_slice(b"PRVW");
        prvw_uuid.extend(xdata);
        prvw_uuid.extend(make_jpeg(1620, 1080));
        let prvw_box = bmff_box(b"uuid", &prvw_uuid);

        let ftyp = bmff_box(b"ftyp", b"crx \0\0\0\x01crx isom");

        // Compute exact mdat payload offset (ftyp + moov + prvw + mdat 8-byte header).
        let dummy_moov = {
            let mut m = canon_uuid_box.clone();
            m.extend(trak_box(0, 200));
            m.extend(trak_box(0, 200));
            bmff_box(b"moov", &m)
        };
        let mdat_payload_offset = (ftyp.len() + dummy_moov.len() + prvw_box.len() + 8) as u64;
        let full_jpeg = make_jpeg(6000, 4000);
        let raw_crx = vec![0x00u8; 200]; // non-JPEG raw track

        let mut moov_payload = canon_uuid_box;
        moov_payload.extend(trak_box(mdat_payload_offset, full_jpeg.len() as u32));
        moov_payload.extend(trak_box(mdat_payload_offset + full_jpeg.len() as u64, raw_crx.len() as u32));
        let moov = bmff_box(b"moov", &moov_payload);
        assert_eq!(moov.len(), dummy_moov.len());

        let mut mdat_payload = full_jpeg;
        mdat_payload.extend(raw_crx);
        let mdat = bmff_box(b"mdat", &mdat_payload);

        let mut file = ftyp;
        file.extend(moov);
        file.extend(prvw_box);
        file.extend(mdat);

        let previews = find_in(&mut file.as_slice()).unwrap();
        let sizes: Vec<(u32, u32)> = previews.jpegs.iter().map(|j| (j.width, j.height)).collect();
        assert_eq!(sizes, vec![(160, 120), (6000, 4000), (1620, 1080)]);
        assert_eq!(previews.orientation, Some(6));
        assert_eq!(previews.for_size(432).unwrap().width, 1620);
        assert_eq!(previews.for_size(2048).unwrap().width, 6000);
        assert!((previews.ratio().unwrap() - 4000.0 / 6000.0).abs() < 1e-9);
    }

    #[test]
    fn open_reads_small_and_cross_block_previews_from_disk() {
        let mut file = tiff();
        // Pad past a 16 KB block boundary and append a second small check via FileReader.
        let dir = std::env::temp_dir().join(format!("negs-embedded-preview-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("sample.dng");
        std::fs::write(&path, &file).unwrap();
        let mut opened = open(&path).unwrap();
        assert_eq!(opened.previews().orientation, Some(6));
        let largest = opened.previews().largest().unwrap();
        let got = opened.bytes(&largest).unwrap();
        let expected = &file[largest.offset as usize..(largest.offset + largest.length) as usize];
        assert_eq!(got, expected);
        assert_eq!(bytes(&path, &largest).unwrap(), expected);

        // Cross-block and > 2 * BLOCK_SIZE direct reads match the raw file bytes.
        file.resize(BLOCK_SIZE * 3 + 500, 0x5a);
        for (i, b) in file.iter_mut().enumerate().skip(BLOCK_SIZE - 10) {
            *b = (i % 251) as u8;
        }
        std::fs::write(&path, &file).unwrap();
        let mut reader = FileReader::open(&path).unwrap();
        let cross = reader.read((BLOCK_SIZE - 10) as u64, 64).unwrap();
        assert_eq!(cross, &file[BLOCK_SIZE - 10..BLOCK_SIZE - 10 + 64]);
        let direct = reader.read(123, BLOCK_SIZE * 2 + 17).unwrap();
        assert_eq!(direct, &file[123..123 + BLOCK_SIZE * 2 + 17]);

        // Oversized JPEG lengths are refused before allocating.
        let bogus = Jpeg { offset: 0, length: MAX_JPEG_BYTES + 1, width: 100, height: 100 };
        assert!(opened.bytes(&bogus).is_none());
        assert!(bytes(&path, &bogus).is_none());

        drop(opened);
        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `NEGS_PREVIEW_FOLDER=<folder>`: what each file's header gives.
    #[test]
    #[ignore]
    fn lists_a_folders_previews() {
        let Some(folder) = std::env::var_os("NEGS_PREVIEW_FOLDER") else { return };
        let mut paths: Vec<_> = std::fs::read_dir(folder).unwrap().flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            let started = std::time::Instant::now();
            let found = find(&path);
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            let sizes = found.as_ref().map(|p| p.jpegs.iter().map(|j| format!("{}x{}", j.width, j.height)).collect::<Vec<_>>().join(" "));
            println!("{:>6.2} ms {:?} {:?} {}", ms, found.as_ref().and_then(|p| p.orientation), sizes, path.file_name().unwrap().to_string_lossy());
        }
    }
}
