//! The rating an export carries, as Lightroom writes it: `xmp:Rating`, the
//! stars or −1 for a reject (`ExportRating` in `BatchExport.swift`). Added
//! to the finished file without touching its image data, so the pixels
//! stay as the exporter wrote them. macOS uses ImageIO for JPEG and TIFF and
//! its own code for PNG; here all three are done by hand.

use crate::item::Summary;
use crate::sidecar::Flag;

/// The rating an export embeds: the stars, or −1 for a reject. `None` (no
/// packet at all) for an unrated, unrejected photograph.
pub fn export_rating(summary: &Summary) -> Option<i32> {
    if summary.flag == Some(Flag::Reject) {
        return Some(-1);
    }
    (summary.rating > 0).then_some(summary.rating as i32)
}

/// The XMP packet with only the rating (`ExportRating.packet`).
pub fn packet(rating: i32) -> String {
    format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"><rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"{rating}\"/></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    )
}

/// `bytes` (a PNG, JPEG, TIFF or HEIF/HEIC) with the rating, replacing any XMP
/// packet it had. `None` for anything else, which is left as it is.
pub fn embed(bytes: &[u8], rating: i32) -> Option<Vec<u8>> {
    if bytes.starts_with(&PNG_SIGNATURE) {
        embed_png(bytes, rating)
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        embed_jpeg(bytes, rating)
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        embed_tiff(bytes, rating)
    } else if is_heif(bytes) {
        embed_heif(bytes, rating)
    } else {
        None
    }
}

/// Adds the rating to the file at `path` through a hidden file beside it
/// and a rename, as macOS does.
pub fn embed_in_file(path: &std::path::Path, rating: i32) -> std::io::Result<bool> {
    let bytes = std::fs::read(path)?;
    let Some(out) = embed(&bytes, rating) else { return Ok(false) };
    let staging = path.with_file_name(format!(".negs-rating-{}-{}", std::process::id(), crate::item::file_name(path)));
    let result = std::fs::write(&staging, out).and_then(|_| std::fs::rename(&staging, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    result.map(|_| true)
}

/// The rating a file carries, for tests and checks: the last packet's (a
/// TIFF keeps its old one, unreferenced, before the new).
pub fn read_rating(bytes: &[u8]) -> Option<i32> {
    let text = String::from_utf8_lossy(bytes);
    let at = text.rfind("xmp:Rating")?;
    let rest = &text[at + "xmp:Rating".len()..];
    let value: String = rest.trim_start_matches(['=', '"', '>', ' ']).chars().take_while(|c| *c == '-' || c.is_ascii_digit()).collect();
    value.parse().ok()
}

const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];
const XMP_KEYWORD: &[u8] = b"XML:com.adobe.xmp";

fn crc32(data: &[u8]) -> u32 {
    let mut c: u32 = 0xFFFF_FFFF;
    for &byte in data {
        c ^= byte as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    c ^ 0xFFFF_FFFF
}

/// A PNG gets the packet as an `iTXt` chunk before its image data,
/// replacing one already there; every other byte stays
/// (`ExportRating.embedInPNG`).
fn embed_png(data: &[u8], rating: i32) -> Option<Vec<u8>> {
    let mut chunks: Vec<(&[u8], std::ops::Range<usize>)> = Vec::new();
    let mut at = 8;
    while at + 12 <= data.len() {
        let length = u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as usize;
        if at + 12 + length > data.len() {
            return None;
        }
        chunks.push((&data[at + 4..at + 8], at..at + 12 + length));
        at += 12 + length;
    }
    let image = chunks.iter().position(|(kind, _)| *kind == b"IDAT")?;
    let mut body = b"iTXt".to_vec();
    body.extend_from_slice(XMP_KEYWORD);
    body.extend_from_slice(&[0, 0, 0, 0, 0]);
    body.extend_from_slice(packet(rating).as_bytes());
    let mut chunk = ((body.len() - 4) as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(&body);
    chunk.extend_from_slice(&crc32(&body).to_be_bytes());
    let mut out = PNG_SIGNATURE.to_vec();
    for (index, (kind, range)) in chunks.iter().enumerate() {
        if index == image {
            out.extend_from_slice(&chunk);
        }
        let start = range.start + 8;
        let is_xmp = *kind == b"iTXt" && data[start..range.end.min(start + XMP_KEYWORD.len())] == *XMP_KEYWORD;
        if !is_xmp {
            out.extend_from_slice(&data[range.clone()]);
        }
    }
    Some(out)
}

const JPEG_XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// A JPEG gets the packet as an APP1 segment after its JFIF and Exif
/// segments, replacing one already there.
fn embed_jpeg(data: &[u8], rating: i32) -> Option<Vec<u8>> {
    let mut at = 2;
    let mut insert = 2;
    let mut segments: Vec<std::ops::Range<usize>> = Vec::new();
    // The markers before the image data, each with its length.
    while at + 4 <= data.len() && data[at] == 0xFF {
        let marker = data[at + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let length = u16::from_be_bytes([data[at + 2], data[at + 3]]) as usize;
        if length < 2 || at + 2 + length > data.len() {
            return None;
        }
        let range = at..at + 2 + length;
        if marker == 0xE0 || (marker == 0xE1 && !data[at + 4..range.end].starts_with(JPEG_XMP)) {
            if insert == range.start {
                insert = range.end;
            }
        }
        segments.push(range);
        at += 2 + length;
    }
    let mut payload = JPEG_XMP.to_vec();
    payload.extend_from_slice(packet(rating).as_bytes());
    if payload.len() + 2 > 0xFFFF {
        return None;
    }
    let mut segment = vec![0xFF, 0xE1];
    segment.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    segment.extend_from_slice(&payload);
    let old_xmp: Vec<std::ops::Range<usize>> =
        segments.into_iter().filter(|r| data[r.start + 1] == 0xE1 && data[r.start + 4..r.end].starts_with(JPEG_XMP)).collect();
    let mut out = Vec::with_capacity(data.len() + segment.len());
    let mut position = 0;
    for range in &old_xmp {
        if range.start >= insert {
            break;
        }
        out.extend_from_slice(&data[position..range.start]);
        position = range.end;
    }
    out.extend_from_slice(&data[position..insert]);
    out.extend_from_slice(&segment);
    position = insert;
    for range in old_xmp.iter().filter(|r| r.start >= insert) {
        out.extend_from_slice(&data[position..range.start]);
        position = range.end;
    }
    out.extend_from_slice(&data[position..]);
    Some(out)
}

/// A TIFF gets the packet as tag 700 of its first image: the image's
/// directory is written again at the end of the file with the tag, and the
/// header points to it. The image data stays where it is.
fn embed_tiff(data: &[u8], rating: i32) -> Option<Vec<u8>> {
    let little = data.starts_with(b"II");
    let u16_at = |at: usize| -> Option<u16> {
        let b: [u8; 2] = data.get(at..at + 2)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let b: [u8; 4] = data.get(at..at + 4)?.try_into().ok()?;
        Some(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    let put16 = |v: u16| if little { v.to_le_bytes() } else { v.to_be_bytes() };
    let put32 = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    let next = u32_at(ifd + 2 + count * 12)?;
    let mut entries: Vec<[u8; 12]> = Vec::with_capacity(count + 1);
    for i in 0..count {
        let entry: [u8; 12] = data.get(ifd + 2 + i * 12..ifd + 14 + i * 12)?.try_into().ok()?;
        if u16_at(ifd + 2 + i * 12)? != 700 {
            entries.push(entry);
        }
    }
    let xmp = packet(rating).into_bytes();
    let mut out = data.to_vec();
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let xmp_at = out.len() as u32;
    out.extend_from_slice(&xmp);
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let mut tag = [0u8; 12];
    tag[0..2].copy_from_slice(&put16(700));
    tag[2..4].copy_from_slice(&put16(1)); // BYTE
    tag[4..8].copy_from_slice(&put32(xmp.len() as u32));
    tag[8..12].copy_from_slice(&put32(xmp_at));
    entries.push(tag);
    let tag_of = |e: &[u8; 12]| if little { u16::from_le_bytes([e[0], e[1]]) } else { u16::from_be_bytes([e[0], e[1]]) };
    entries.sort_by_key(tag_of);
    let new_ifd = u32::try_from(out.len()).ok()?;
    out.extend_from_slice(&put16(entries.len() as u16));
    for entry in &entries {
        out.extend_from_slice(entry);
    }
    out.extend_from_slice(&put32(next));
    out[4..8].copy_from_slice(&put32(new_ifd));
    Some(out)
}

const HEIF_BRANDS: [&[u8; 4]; 10] = [
    b"heic", b"heix", b"hevc", b"hevx", b"mif1", b"msf1", b"heim", b"heis", b"hevm", b"hevs",
];

fn is_heif(data: &[u8]) -> bool {
    if data.len() < 12 || &data[4..8] != b"ftyp" {
        return false;
    }
    let size = u32::from_be_bytes(data[0..4].try_into().unwrap()) as usize;
    let end = size.min(data.len());
    if end < 12 {
        return false;
    }
    let major = &data[8..12];
    if HEIF_BRANDS.iter().any(|b| *b == major) {
        return true;
    }
    let mut at = 16;
    while at + 4 <= end {
        let brand = &data[at..at + 4];
        if HEIF_BRANDS.iter().any(|b| *b == brand) {
            return true;
        }
        at += 4;
    }
    false
}

struct IsoBox {
    kind: [u8; 4],
    start: usize,
    end: usize,
    header: usize,
}

fn read_boxes(data: &[u8], mut at: usize, limit: usize) -> Option<Vec<IsoBox>> {
    let mut out = Vec::new();
    while at < limit {
        if at + 8 > limit {
            return None;
        }
        let size32 = u32::from_be_bytes(data[at..at + 4].try_into().ok()?) as u64;
        let kind: [u8; 4] = data[at + 4..at + 8].try_into().ok()?;
        let (size, header) = if size32 == 1 {
            if at + 16 > limit {
                return None;
            }
            let s = u64::from_be_bytes(data[at + 8..at + 16].try_into().ok()?);
            if s < 16 {
                return None;
            }
            (usize::try_from(s).ok()?, 16)
        } else if size32 == 0 {
            (limit - at, 8)
        } else if size32 < 8 {
            return None;
        } else {
            (size32 as usize, 8)
        };
        let end = at.checked_add(size)?;
        if end > limit {
            return None;
        }
        out.push(IsoBox { kind, start: at, end, header });
        at = end;
    }
    Some(out)
}

fn read_uint(data: &[u8], at: usize, size: usize) -> Option<u64> {
    match size {
        0 => Some(0),
        4 => Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as u64),
        8 => Some(u64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?)),
        _ => None,
    }
}

fn write_uint(out: &mut [u8], value: u64, size: usize) -> Option<()> {
    match size {
        0 => Some(()),
        4 => {
            let v = u32::try_from(value).ok()?;
            out.copy_from_slice(&v.to_be_bytes());
            Some(())
        }
        8 => {
            out.copy_from_slice(&value.to_be_bytes());
            Some(())
        }
        _ => None,
    }
}

fn make_box(kind: &[u8; 4], payload: &[u8]) -> Option<Vec<u8>> {
    let total = u32::try_from(8 + payload.len()).ok()?;
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    Some(out)
}

/// Embeds or replaces the XMP `xmp:Rating` packet inside a HEIF/HEIC ISOBMFF
/// container without re-encoding image pixels: appends a new `mdat` box holding
/// the XMP packet, updates `iinf`/`iref`/`iloc` inside `meta`, and shifts any
/// file-relative `iloc` offsets located after `meta` by the `meta` size delta.
fn embed_heif(data: &[u8], rating: i32) -> Option<Vec<u8>> {
    let top = read_boxes(data, 0, data.len())?;
    let meta = top.iter().find(|b| &b.kind == b"meta")?;
    let meta_body_start = meta.start + meta.header;
    if meta_body_start + 4 > meta.end {
        return None;
    }
    let meta_ver_flags = &data[meta_body_start..meta_body_start + 4];
    let children = read_boxes(data, meta_body_start + 4, meta.end)?;

    // Locate primary item ID from `pitm`.
    let pitm = children.iter().find(|b| &b.kind == b"pitm")?;
    let pitm_body = &data[pitm.start + pitm.header..pitm.end];
    if pitm_body.len() < 6 {
        return None;
    }
    let primary_id: u32 = if pitm_body[0] == 0 {
        u16::from_be_bytes(pitm_body[4..6].try_into().ok()?) as u32
    } else if pitm_body.len() >= 8 {
        u32::from_be_bytes(pitm_body[4..8].try_into().ok()?)
    } else {
        return None;
    };

    // Inspect `iinf` for existing XMP item and highest item ID.
    let iinf = children.iter().find(|b| &b.kind == b"iinf")?;
    let iinf_body = &data[iinf.start + iinf.header..iinf.end];
    if iinf_body.len() < 6 {
        return None;
    }
    let iinf_ver = iinf_body[0];
    let iinf_flags = &iinf_body[1..4];
    let (iinf_count, entries_start) = if iinf_ver == 0 {
        (u16::from_be_bytes(iinf_body[4..6].try_into().ok()?) as usize, 6)
    } else if iinf_body.len() >= 8 {
        (u32::from_be_bytes(iinf_body[4..8].try_into().ok()?) as usize, 8)
    } else {
        return None;
    };
    let infe_boxes = read_boxes(iinf_body, entries_start, iinf_body.len())?;
    let mut max_id: u32 = primary_id;
    let mut existing_xmp_id: Option<u32> = None;
    for infe in &infe_boxes {
        if &infe.kind != b"infe" {
            continue;
        }
        let body = &iinf_body[infe.start + infe.header..infe.end];
        if body.len() < 4 {
            return None;
        }
        let ver = body[0];
        let (id, typ_off) = if ver == 2 && body.len() >= 12 {
            (u16::from_be_bytes(body[4..6].try_into().ok()?) as u32, 8)
        } else if ver == 3 && body.len() >= 14 {
            (u32::from_be_bytes(body[4..8].try_into().ok()?) , 10)
        } else {
            continue;
        };
        max_id = max_id.max(id);
        let item_type = &body[typ_off..typ_off + 4];
        if item_type == b"mime" {
            // Skip item_name (null-terminated), check content_type (null-terminated).
            let rest = &body[typ_off + 4..];
            if let Some(name_end) = rest.iter().position(|&c| c == 0) {
                let ct_rest = &rest[name_end + 1..];
                let ct_end = ct_rest.iter().position(|&c| c == 0).unwrap_or(ct_rest.len());
                if &ct_rest[..ct_end] == b"application/rdf+xml" {
                    existing_xmp_id = Some(id);
                }
            }
        }
    }

    let xmp_bytes = packet(rating).into_bytes();
    let xmp_id = existing_xmp_id.unwrap_or(max_id.checked_add(1)?);
    let adding_new = existing_xmp_id.is_none();

    // Build updated `iinf` (if adding a new XMP item).
    let new_iinf_bytes = if adding_new {
        let mut payload = Vec::with_capacity(iinf_body.len() + 48);
        payload.push(iinf_ver);
        payload.extend_from_slice(iinf_flags);
        let new_count = iinf_count.checked_add(1)?;
        if iinf_ver == 0 {
            payload.extend_from_slice(&u16::try_from(new_count).ok()?.to_be_bytes());
        } else {
            payload.extend_from_slice(&u32::try_from(new_count).ok()?.to_be_bytes());
        }
        payload.extend_from_slice(&iinf_body[entries_start..]);
        let mut infe = Vec::with_capacity(40);
        if xmp_id <= u16::MAX as u32 {
            infe.extend_from_slice(&[2, 0, 0, 0]);
            infe.extend_from_slice(&(xmp_id as u16).to_be_bytes());
        } else {
            infe.extend_from_slice(&[3, 0, 0, 0]);
            infe.extend_from_slice(&xmp_id.to_be_bytes());
        }
        infe.extend_from_slice(&0u16.to_be_bytes()); // protection index
        infe.extend_from_slice(b"mime");
        infe.push(0); // empty item_name
        infe.extend_from_slice(b"application/rdf+xml\0");
        payload.extend_from_slice(&make_box(b"infe", &infe)?);
        make_box(b"iinf", &payload)?
    } else {
        data[iinf.start..iinf.end].to_vec()
    };

    // Build updated `iref` (if adding a new XMP item, append `cdsc`: xmp_id -> primary_id).
    let existing_iref = children.iter().find(|b| &b.kind == b"iref");
    let new_iref_bytes = if adding_new {
        if let Some(iref) = existing_iref {
            let body = &data[iref.start + iref.header..iref.end];
            if body.len() < 4 {
                return None;
            }
            let ver = body[0];
            let id_sz = if ver == 0 { 2 } else { 4 };
            let mut cdsc = Vec::with_capacity(id_sz * 2 + 2);
            if id_sz == 2 {
                cdsc.extend_from_slice(&u16::try_from(xmp_id).ok()?.to_be_bytes());
                cdsc.extend_from_slice(&1u16.to_be_bytes());
                cdsc.extend_from_slice(&u16::try_from(primary_id).ok()?.to_be_bytes());
            } else {
                cdsc.extend_from_slice(&xmp_id.to_be_bytes());
                cdsc.extend_from_slice(&1u16.to_be_bytes());
                cdsc.extend_from_slice(&primary_id.to_be_bytes());
            }
            let mut payload = body.to_vec();
            payload.extend_from_slice(&make_box(b"cdsc", &cdsc)?);
            make_box(b"iref", &payload)?
        } else {
            let ver = if xmp_id > u16::MAX as u32 || primary_id > u16::MAX as u32 { 1u8 } else { 0u8 };
            let mut cdsc = Vec::new();
            if ver == 0 {
                cdsc.extend_from_slice(&(xmp_id as u16).to_be_bytes());
                cdsc.extend_from_slice(&1u16.to_be_bytes());
                cdsc.extend_from_slice(&(primary_id as u16).to_be_bytes());
            } else {
                cdsc.extend_from_slice(&xmp_id.to_be_bytes());
                cdsc.extend_from_slice(&1u16.to_be_bytes());
                cdsc.extend_from_slice(&primary_id.to_be_bytes());
            }
            let mut payload = vec![ver, 0, 0, 0];
            payload.extend_from_slice(&make_box(b"cdsc", &cdsc)?);
            make_box(b"iref", &payload)?
        }
    } else {
        existing_iref.map(|b| data[b.start..b.end].to_vec()).unwrap_or_default()
    };

    // Parse `iloc` to compute exact size delta before rewriting offsets.
    let iloc = children.iter().find(|b| &b.kind == b"iloc")?;
    let iloc_body = &data[iloc.start + iloc.header..iloc.end];
    if iloc_body.len() < 8 {
        return None;
    }
    let iloc_ver = iloc_body[0];
    let offset_size = (iloc_body[4] >> 4) as usize;
    let length_size = (iloc_body[4] & 0x0F) as usize;
    let base_offset_size = (iloc_body[5] >> 4) as usize;
    let index_size = if matches!(iloc_ver, 1 | 2) { (iloc_body[5] & 0x0F) as usize } else { 0 };
    if offset_size != 4 && offset_size != 8 {
        return None;
    }
    if length_size != 4 && length_size != 8 {
        return None;
    }
    let id_size = if iloc_ver < 2 { 2 } else { 4 };
    let mut cur = 6usize;
    let item_count = if iloc_ver < 2 {
        let c = u16::from_be_bytes(iloc_body.get(cur..cur + 2)?.try_into().ok()?) as usize;
        cur += 2;
        c
    } else {
        let c = u32::from_be_bytes(iloc_body.get(cur..cur + 4)?.try_into().ok()?) as usize;
        cur += 4;
        c
    };

    struct IlocExtent {
        index: u64,
        offset: u64,
        length: u64,
    }
    struct IlocItem {
        item_id: u32,
        method: u8,
        data_ref_index: u16,
        base_offset: u64,
        extents: Vec<IlocExtent>,
    }
    let mut items = Vec::with_capacity(item_count);
    for _ in 0..item_count {
        let item_id = if id_size == 2 {
            let v = u16::from_be_bytes(iloc_body.get(cur..cur + 2)?.try_into().ok()?) as u32;
            cur += 2;
            v
        } else {
            let v = u32::from_be_bytes(iloc_body.get(cur..cur + 4)?.try_into().ok()?);
            cur += 4;
            v
        };
        let method = if matches!(iloc_ver, 1 | 2) {
            let m = iloc_body.get(cur + 1)? & 0x0F;
            cur += 2;
            m
        } else {
            0
        };
        let data_ref_index = u16::from_be_bytes(iloc_body.get(cur..cur + 2)?.try_into().ok()?);
        cur += 2;
        let base_offset = read_uint(iloc_body, cur, base_offset_size)?;
        cur += base_offset_size;
        let ext_count = u16::from_be_bytes(iloc_body.get(cur..cur + 2)?.try_into().ok()?) as usize;
        cur += 2;
        let mut extents = Vec::with_capacity(ext_count);
        for _ in 0..ext_count {
            let index = read_uint(iloc_body, cur, index_size)?;
            cur += index_size;
            let offset = read_uint(iloc_body, cur, offset_size)?;
            cur += offset_size;
            let length = read_uint(iloc_body, cur, length_size)?;
            cur += length_size;
            extents.push(IlocExtent { index, offset, length });
        }
        items.push(IlocItem { item_id, method, data_ref_index, base_offset, extents });
    }

    // Calculate new `iloc` box size (exact — depends only on item count and sizes).
    let iloc_item_byte_len = |ext_count: usize| -> usize {
        id_size
            + if matches!(iloc_ver, 1 | 2) { 2 } else { 0 }
            + 2
            + base_offset_size
            + 2
            + ext_count * (index_size + offset_size + length_size)
    };
    let mut new_iloc_payload_len = 6 + if iloc_ver < 2 { 2 } else { 4 };
    let mut found_xmp_iloc = false;
    for item in &items {
        if item.item_id == xmp_id {
            found_xmp_iloc = true;
            new_iloc_payload_len += iloc_item_byte_len(1);
        } else {
            new_iloc_payload_len += iloc_item_byte_len(item.extents.len());
        }
    }
    if !found_xmp_iloc {
        new_iloc_payload_len += iloc_item_byte_len(1);
    }
    let new_iloc_box_len = 8 + new_iloc_payload_len;

    // Calculate new `meta` box length and file-offset delta.
    let mut new_meta_children_len = 0usize;
    let mut saw_iref = false;
    for child in &children {
        if &child.kind == b"iinf" {
            new_meta_children_len += new_iinf_bytes.len();
        } else if &child.kind == b"iref" {
            saw_iref = true;
            new_meta_children_len += new_iref_bytes.len();
        } else if &child.kind == b"iloc" {
            new_meta_children_len += new_iloc_box_len;
        } else {
            new_meta_children_len += child.end - child.start;
        }
    }
    if adding_new && !saw_iref {
        new_meta_children_len += new_iref_bytes.len();
    }
    let new_meta_box_len = 8 + 4 + new_meta_children_len;
    let meta_delta = (new_meta_box_len as i64) - ((meta.end - meta.start) as i64);
    let new_xmp_data_offset = ((data.len() as i64) + meta_delta + 8) as u64;

    // Update `iloc` entries: shift file-relative offsets past old `meta.end`
    // and point `xmp_id` to the newly appended `mdat` payload.
    for item in &mut items {
        if item.item_id == xmp_id {
            item.method = 0;
            item.data_ref_index = 0;
            item.base_offset = 0;
            item.extents = vec![IlocExtent { index: 0, offset: new_xmp_data_offset, length: xmp_bytes.len() as u64 }];
        } else if item.method == 0 && item.data_ref_index == 0 {
            if base_offset_size > 0 && item.base_offset >= meta.end as u64 {
                item.base_offset = (item.base_offset as i64 + meta_delta) as u64;
            } else {
                for ext in &mut item.extents {
                    let abs = item.base_offset + ext.offset;
                    if abs >= meta.end as u64 {
                        ext.offset = (ext.offset as i64 + meta_delta) as u64;
                    }
                }
            }
        }
    }
    if !found_xmp_iloc {
        items.push(IlocItem {
            item_id: xmp_id,
            method: 0,
            data_ref_index: 0,
            base_offset: 0,
            extents: vec![IlocExtent { index: 0, offset: new_xmp_data_offset, length: xmp_bytes.len() as u64 }],
        });
    }

    // Serialize new `iloc`.
    let mut iloc_payload = Vec::with_capacity(new_iloc_payload_len);
    iloc_payload.extend_from_slice(&iloc_body[..6]);
    if iloc_ver < 2 {
        iloc_payload.extend_from_slice(&u16::try_from(items.len()).ok()?.to_be_bytes());
    } else {
        iloc_payload.extend_from_slice(&u32::try_from(items.len()).ok()?.to_be_bytes());
    }
    for item in &items {
        if id_size == 2 {
            iloc_payload.extend_from_slice(&u16::try_from(item.item_id).ok()?.to_be_bytes());
        } else {
            iloc_payload.extend_from_slice(&item.item_id.to_be_bytes());
        }
        if matches!(iloc_ver, 1 | 2) {
            iloc_payload.extend_from_slice(&[0, item.method & 0x0F]);
        }
        iloc_payload.extend_from_slice(&item.data_ref_index.to_be_bytes());
        let mut tmp = [0u8; 8];
        write_uint(&mut tmp[..base_offset_size], item.base_offset, base_offset_size)?;
        iloc_payload.extend_from_slice(&tmp[..base_offset_size]);
        iloc_payload.extend_from_slice(&u16::try_from(item.extents.len()).ok()?.to_be_bytes());
        for ext in &item.extents {
            write_uint(&mut tmp[..index_size], ext.index, index_size)?;
            iloc_payload.extend_from_slice(&tmp[..index_size]);
            write_uint(&mut tmp[..offset_size], ext.offset, offset_size)?;
            iloc_payload.extend_from_slice(&tmp[..offset_size]);
            write_uint(&mut tmp[..length_size], ext.length, length_size)?;
            iloc_payload.extend_from_slice(&tmp[..length_size]);
        }
    }
    let new_iloc_bytes = make_box(b"iloc", &iloc_payload)?;
    debug_assert_eq!(new_iloc_bytes.len(), new_iloc_box_len);

    // Serialize new `meta`.
    let mut meta_payload = Vec::with_capacity(4 + new_meta_children_len);
    meta_payload.extend_from_slice(meta_ver_flags);
    for child in &children {
        if &child.kind == b"iinf" {
            meta_payload.extend_from_slice(&new_iinf_bytes);
        } else if &child.kind == b"iref" {
            meta_payload.extend_from_slice(&new_iref_bytes);
        } else if &child.kind == b"iloc" {
            meta_payload.extend_from_slice(&new_iloc_bytes);
        } else {
            meta_payload.extend_from_slice(&data[child.start..child.end]);
        }
    }
    if adding_new && !saw_iref {
        meta_payload.extend_from_slice(&new_iref_bytes);
    }
    let new_meta_bytes = make_box(b"meta", &meta_payload)?;
    debug_assert_eq!(new_meta_bytes.len(), new_meta_box_len);

    // Assemble final file: everything before `meta`, new `meta`, everything after `meta`, new `mdat`.
    let new_mdat = make_box(b"mdat", &xmp_bytes)?;
    let mut out = Vec::with_capacity(meta.start + new_meta_bytes.len() + (data.len() - meta.end) + new_mdat.len());
    out.extend_from_slice(&data[..meta.start]);
    out.extend_from_slice(&new_meta_bytes);
    out.extend_from_slice(&data[meta.end..]);
    out.extend_from_slice(&new_mdat);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rating_an_export_carries() {
        assert_eq!(export_rating(&Summary::default()), None);
        assert_eq!(export_rating(&Summary { rating: 4, ..Summary::default() }), Some(4));
        assert_eq!(export_rating(&Summary { rating: 4, flag: Some(Flag::Reject), ..Summary::default() }), Some(-1));
        assert_eq!(export_rating(&Summary { flag: Some(Flag::Pick), ..Summary::default() }), None, "picks have no standard field");
    }

    fn png() -> Vec<u8> {
        let mut out = PNG_SIGNATURE.to_vec();
        for (kind, body) in [(&b"IHDR"[..], &[0u8; 13][..]), (b"IDAT", b"pixels"), (b"IEND", b"")] {
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            let mut chunk = kind.to_vec();
            chunk.extend_from_slice(body);
            out.extend_from_slice(&chunk);
            out.extend_from_slice(&crc32(&chunk).to_be_bytes());
        }
        out
    }

    #[test]
    fn png_jpeg_and_tiff_keep_their_image_data() {
        let original = png();
        let rated = embed(&original, 3).unwrap();
        assert_eq!(read_rating(&rated), Some(3));
        let again = embed(&rated, -1).unwrap();
        assert_eq!(read_rating(&again), Some(-1));
        assert_eq!(again.len(), rated.len() + 1, "the packet is replaced, not added");
        assert!(again.windows(6).any(|w| w == b"pixels"));

        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x4A, 0x46];
        jpeg.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02, 1, 2, 3, 0xFF, 0xD9]);
        let rated = embed(&jpeg, 5).unwrap();
        assert_eq!(read_rating(&rated), Some(5));
        assert_eq!(&rated[..8], &jpeg[..8], "after the JFIF segment");
        assert!(rated.ends_with(&jpeg[8..]));
        let again = embed(&rated, 2).unwrap();
        assert_eq!(read_rating(&again), Some(2));
        assert_eq!(again.len(), rated.len());

        // A one-entry TIFF directory, little-endian.
        let mut tiff = b"II*\0".to_vec();
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&[0x00, 0x01, 3, 0, 1, 0, 0, 0, 16, 0, 0, 0]);
        tiff.extend_from_slice(&0u32.to_le_bytes());
        let rated = embed(&tiff, 1).unwrap();
        assert_eq!(read_rating(&rated), Some(1));
        assert!(rated.starts_with(&tiff[..4]) && rated[8..tiff.len()] == tiff[8..], "the old directory and image data stay");
        let directory = u32::from_le_bytes(rated[4..8].try_into().unwrap()) as usize;
        assert_eq!(u16::from_le_bytes([rated[directory], rated[directory + 1]]), 2);
        let again = embed(&rated, 4).unwrap();
        let directory = u32::from_le_bytes(again[4..8].try_into().unwrap()) as usize;
        assert_eq!(u16::from_le_bytes([again[directory], again[directory + 1]]), 2, "one XMP tag");
        assert_eq!(embed(b"GIF89a", 3), None);
    }
}
