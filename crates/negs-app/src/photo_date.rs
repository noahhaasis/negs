//! When a photograph was taken, for the grid's order by date: from the first
//! few kilobytes of the file, since a folder holds thousands. EXIF's
//! DateTimeOriginal, else DateTimeDigitized, else the file's DateTime, from a
//! TIFF-based RAW, RAF, CR3, JPEG, PNG or TIFF; other RAWs through rawler. A
//! photograph without one, such as most scans, goes by its file's date.

use std::path::Path;
use std::time::SystemTime;

use negs_library::{PhotoFile, Taken};

use crate::embedded_preview::{At, CANON_UUID, Endian, FileReader, SliceAt, box_header, find_child, jpeg_exif};
use crate::lightroom::days_from_civil;

/// Read at once: a disk or a network share answers several files together
/// faster than one after the other.
const READERS: usize = 4;

/// The dates of `files`. Off the UI thread.
pub fn read_all(files: Vec<PhotoFile>) -> Vec<(PhotoFile, Taken)> {
    let share = files.len().div_ceil(READERS).max(1);
    std::thread::scope(|scope| {
        let readers: Vec<_> = files.chunks(share).map(|files| scope.spawn(move || files.iter().map(|f| (f.clone(), of(f))).collect::<Vec<_>>())).collect();
        // A reader that failed leaves its photographs to their files' dates.
        let shares = readers.into_iter().zip(files.chunks(share));
        shares.flat_map(|(r, files)| r.join().unwrap_or_else(|_| files.iter().map(|f| (f.clone(), of_file(f))).collect())).collect()
    })
}

/// When `file` was taken, else its own date. A file still in the cloud isn't
/// fetched for it.
pub fn of(file: &PhotoFile) -> Taken {
    let exif = if crate::platform::is_cloud_placeholder(&file.path) { None } else { taken(&file.path) };
    exif.unwrap_or_else(|| of_file(file))
}

fn of_file(file: &PhotoFile) -> Taken {
    file.modified.map_or(0, local_ms)
}

/// The camera's date in `path`.
pub fn taken(path: &Path) -> Option<Taken> {
    let mut reader = FileReader::open(path)?;
    if let Some(found) = find(&mut reader) {
        return Some(found);
    }
    if !negs_library::folder::is_raw(path) {
        return None;
    }
    let exif = spektrafilm_io::read_metadata(path)?.exif;
    [exif.date_time_original, exif.create_date, exif.modify_date].into_iter().flatten().find_map(|text| parse(&text))
}

fn find(at: &mut impl At) -> Option<Taken> {
    let head = at.read(0, 16.min(at.size() as usize))?;
    if head.len() < 16 {
        return None;
    }
    if &head[..15] == b"FUJIFILMCCD-RAW" {
        let field = at.read(84, 8)?;
        let e = Endian(false);
        return jpeg_exif(at, u64::from(e.u32(&field[..4])), u64::from(e.u32(&field[4..])), |tiff| tiff_date(tiff));
    }
    if &head[4..12] == b"ftypcrx " {
        return cr3(at);
    }
    if head[..2] == [0xff, 0xd8] {
        let size = at.size();
        return jpeg_exif(at, 0, size, |tiff| tiff_date(tiff));
    }
    if &head[..8] == b"\x89PNG\r\n\x1a\n" {
        return png(at);
    }
    tiff_date(at)
}

/// Canon's `CMT2` is the Exif IFD as a TIFF of its own, `CMT1` the first IFD.
fn cr3(at: &mut impl At) -> Option<Taken> {
    let size = at.size();
    let (moov, moov_end) = find_child(at, 0, size, b"moov")?;
    let mut pos = moov;
    for _ in 0..64 {
        let (kind, payload, end) = box_header(at, pos, moov_end)?;
        if &kind == b"uuid" && at.read(payload, 16)? == CANON_UUID {
            return [b"CMT2", b"CMT1"].into_iter().find_map(|name| {
                let (base, block_end) = find_child(at, payload + 16, end, name)?;
                tiff_date(&mut SliceAt { inner: &mut *at, base, len: block_end - base })
            });
        }
        pos = end;
    }
    None
}

/// The `eXIf` chunk, before or after the picture.
fn png(at: &mut impl At) -> Option<Taken> {
    let mut pos = 8u64;
    for _ in 0..4096 {
        let head = at.read(pos, 8)?;
        let len = u64::from(Endian(false).u32(&head[..4]));
        if &head[4..] == b"eXIf" {
            return tiff_date(&mut SliceAt { inner: at, base: pos + 8, len });
        }
        pos = pos.checked_add(12 + len)?;
    }
    None
}

/// The date in a TIFF's first IFD and its Exif IFD.
fn tiff_date(at: &mut impl At) -> Option<Taken> {
    let head = at.read(0, 8)?;
    let e = match &head[..2] {
        b"II" => Endian(true),
        b"MM" => Endian(false),
        _ => return None,
    };
    // As `embedded_preview`: TIFF's own, Olympus' and Panasonic's.
    if !matches!(e.u16(&head[2..4]), 42 | 0x4f52 | 0x5352 | 0x55) {
        return None;
    }
    let first = entries(at, e, u64::from(e.u32(&head[4..8])))?;
    let exif = find_tag(&first, 0x8769).and_then(|(_, at_)| entries(at, e, u64::from(at_))).unwrap_or_default();
    // CR3's CMT2 has the Exif tags in its first IFD.
    [(&exif, 0x9003, 0x9291), (&first, 0x9003, 0x9291), (&exif, 0x9004, 0x9292), (&first, 0x9004, 0x9292), (&first, 0x0132, 0x9290)]
        .into_iter()
        .find_map(|(ifd, date, fraction)| {
            let seconds = parse(&text(at, find_tag(ifd, date)?)?)?;
            // A burst's order: "07" is 70 ms.
            let fraction = find_tag(if date == 0x0132 { &exif } else { ifd }, fraction).and_then(|(n, offset)| fraction_ms(at, e, n, offset));
            Some(seconds + fraction.unwrap_or(0))
        })
}

/// An IFD's ASCII and LONG entries: (tag, count, value or offset).
fn entries(at: &mut impl At, e: Endian, offset: u64) -> Option<Vec<(u16, u32, u32)>> {
    let count = usize::from(e.u16(&at.read(offset, 2)?)).min(1000);
    let table = at.read(offset.checked_add(2)?, count * 12)?;
    Some(table.chunks_exact(12).filter(|c| matches!(e.u16(&c[2..4]), 2 | 4 | 13)).map(|c| (e.u16(&c[..2]), e.u32(&c[4..8]), e.u32(&c[8..12]))).collect())
}

fn find_tag(ifd: &[(u16, u32, u32)], tag: u16) -> Option<(u32, u32)> {
    ifd.iter().find(|e| e.0 == tag).map(|e| (e.1, e.2))
}

fn text(at: &mut impl At, (count, offset): (u32, u32)) -> Option<String> {
    if !(19..=64).contains(&count) {
        return None;
    }
    Some(String::from_utf8_lossy(&at.read(u64::from(offset), count as usize)?).into_owned())
}

/// SubSecTime's digits as milliseconds; up to four bytes are in the entry.
fn fraction_ms(at: &mut impl At, e: Endian, count: u32, value: u32) -> Option<i64> {
    let bytes = match count {
        0..=4 => (if e.0 { value.to_le_bytes() } else { value.to_be_bytes() })[..count as usize].to_vec(),
        5..=16 => at.read(u64::from(value), count as usize)?,
        _ => return None,
    };
    let digits: String = bytes.iter().map(|b| *b as char).take_while(char::is_ascii_digit).take(3).collect();
    let scale = 10i64.pow(3 - digits.len() as u32);
    digits.parse::<i64>().ok().map(|n| n * scale)
}

/// `2026:11:15 14:03:22`, or with other marks between; `None` for a clock
/// never set ("0000:00:00 00:00:00").
pub(crate) fn parse(text: &str) -> Option<Taken> {
    let mut parts = text.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse::<i64>().ok());
    let mut next = || parts.next().flatten();
    let (year, month, day) = (next()?, next()?, next()?);
    let (hour, minute, second) = (next()?, next()?, next()?);
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let days = days_from_civil(year as i32, month as u32, day as u32);
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000)
}

/// `time` as a clock here shows it, as EXIF's dates are.
pub fn local_ms(time: SystemTime) -> Taken {
    let ms = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    };
    ms + offset_ms(ms.div_euclid(1000))
}

#[cfg(not(windows))]
fn offset_ms(seconds: i64) -> i64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let at = seconds as libc::time_t;
    if unsafe { libc::localtime_r(&at, &mut tm) }.is_null() { 0 } else { tm.tm_gmtoff as i64 * 1000 }
}

/// By today's offset, summer time or not.
#[cfg(windows)]
fn offset_ms(seconds: i64) -> i64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    let ticks = ((seconds + 11_644_473_600).max(0) * 10_000_000) as u64;
    let utc = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut local = FILETIME::default();
    if unsafe { FileTimeToLocalFileTime(&utc, &mut local) }.is_err() {
        return 0;
    }
    let local = (u64::from(local.dwHighDateTime) << 32) | u64::from(local.dwLowDateTime);
    (local as i64 - ticks as i64) / 10_000
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATE: &str = "2026:11:15 14:03:22";
    const AT: Taken = 1_794_751_402_000;

    /// A TIFF whose Exif IFD holds `date` as DateTimeOriginal with ".25",
    /// and whose first IFD has a later DateTime.
    fn tiff(little: bool, date: &str) -> Vec<u8> {
        let u16_ = |v: u16| if little { v.to_le_bytes() } else { v.to_be_bytes() };
        let u32_ = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
        let entry = |tag: u16, kind: u16, n: u32, value: [u8; 4]| [&u16_(tag)[..], &u16_(kind), &u32_(n), &value].concat();
        let (exif, dates) = (8 + 2 + 24 + 4, 8 + 2 + 24 + 4 + 2 + 24 + 4);
        let mut f = if little { b"II".to_vec() } else { b"MM".to_vec() };
        f.extend(u16_(42));
        f.extend(u32_(8));
        f.extend(u16_(2));
        f.extend(entry(0x0132, 2, 20, u32_(dates + 20)));
        f.extend(entry(0x8769, 4, 1, u32_(exif)));
        f.extend(u32_(0));
        f.extend(u16_(2));
        f.extend(entry(0x9003, 2, 20, u32_(dates)));
        f.extend(entry(0x9291, 2, 3, *b"25\0\0"));
        f.extend(u32_(0));
        assert_eq!(f.len(), dates as usize);
        f.extend(date.as_bytes());
        f.push(0);
        f.extend(b"2027:01:01 00:00:00\0");
        f
    }

    fn jpeg() -> Vec<u8> {
        let exif = [b"Exif\0\0".to_vec(), tiff(false, DATE)].concat();
        // A JFIF segment first.
        let mut j = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xe1];
        j.extend((exif.len() as u16 + 2).to_be_bytes());
        j.extend(exif);
        j.extend([0xff, 0xda, 0, 2]);
        j
    }

    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        [&(payload.len() as u32 + 8).to_be_bytes()[..], kind, payload].concat()
    }

    #[test]
    fn the_date_taken_is_found_in_every_container() {
        assert_eq!(find(&mut tiff(true, DATE).as_slice()), Some(AT + 250));
        assert_eq!(find(&mut tiff(false, DATE).as_slice()), Some(AT + 250));
        assert_eq!(find(&mut jpeg().as_slice()), Some(AT + 250));

        let mut raf = b"FUJIFILMCCD-RAW 0201".to_vec();
        raf.resize(84, 0);
        raf.extend(100u32.to_be_bytes());
        raf.extend((jpeg().len() as u32).to_be_bytes());
        raf.resize(100, 0);
        raf.extend(jpeg());
        assert_eq!(find(&mut raf.as_slice()), Some(AT + 250));

        let canon = [CANON_UUID.to_vec(), boxed(b"CNCV", b"x"), boxed(b"CMT2", &tiff(true, DATE))].concat();
        let cr3 = [boxed(b"ftyp", b"crx \0\0\0\x01"), boxed(b"moov", &boxed(b"uuid", &canon))].concat();
        assert_eq!(find(&mut cr3.as_slice()), Some(AT + 250));

        let chunk = |kind: &[u8; 4], data: &[u8]| [&(data.len() as u32).to_be_bytes()[..], kind, data, &[0; 4]].concat();
        let png = [b"\x89PNG\r\n\x1a\n".to_vec(), chunk(b"IHDR", &[0; 13]), chunk(b"IDAT", &[0; 99]), chunk(b"eXIf", &tiff(true, DATE))].concat();
        assert_eq!(find(&mut png.as_slice()), Some(AT + 250));
    }

    #[test]
    fn a_clock_never_set_gives_way_and_broken_files_give_none() {
        // The file's own DateTime.
        assert_eq!(find(&mut tiff(true, "0000:00:00 00:00:00").as_slice()), parse("2027:01:01 00:00:00"));
        for text in ["", "    :  :     :  :  ", "2026:13:01 00:00:00", "2026:11:15"] {
            assert_eq!(parse(text), None, "{text}");
        }
        assert_eq!(parse("2026-11-15T14:03:22"), Some(AT));
        let whole = [tiff(true, DATE), jpeg()];
        for file in &whole {
            for cut in 0..file.len() {
                let _ = find(&mut &file[..cut]);
            }
        }
        assert_eq!(find(&mut [0u8; 64].as_slice()), None);
    }

    #[test]
    fn without_exif_the_files_date_stands_as_a_clock_here_shows_it() {
        let dir = std::env::temp_dir().join(format!("negs-photo-date-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (scan, shot) = (dir.join("scan.png"), dir.join("shot.jpg"));
        std::fs::write(&scan, b"no picture").unwrap();
        std::fs::write(&shot, jpeg()).unwrap();
        let read = read_all(vec![PhotoFile::new(scan.clone(), None), PhotoFile::new(shot.clone(), None)]);
        assert_eq!(read.iter().map(|(f, _)| &f.path).collect::<Vec<_>>(), [&scan, &shot]);
        assert_eq!(read[1].1, AT + 250);
        let utc = read[0].0.modified.unwrap().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as i64;
        let offset = read[0].1 - utc;
        assert!(offset.abs() <= 14 * 3_600_000 && offset % 900_000 == 0, "{offset}");
        assert!(read_all(vec![]).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `NEGS_DATE_FOLDER=<folder>`: how long its dates took, and each file
    /// whose date isn't what rawler reads.
    #[test]
    #[ignore]
    fn lists_a_folders_dates() {
        let Some(folder) = std::env::var_os("NEGS_DATE_FOLDER") else { return };
        let files = negs_library::folder::listing(Path::new(&folder), false).unwrap().photos;
        let started = std::time::Instant::now();
        let read = read_all(files);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let mut none = 0;
        for (file, _) in &read {
            let found = FileReader::open(&file.path).and_then(|mut r| find(&mut r)).map(|t| t.div_euclid(1000));
            let rawler = spektrafilm_io::read_metadata(&file.path).and_then(|m| m.exif.date_time_original).and_then(|t| parse(&t)).map(|t| t / 1000);
            none += usize::from(found.is_none());
            if found != rawler {
                println!("DIFFERS {} {found:?} rawler {rawler:?}", file.name);
            }
        }
        println!("{} files in {ms:.1} ms, {none} without a date", read.len());
    }
}
