//! Capture times, cameras and lenses for the Library's order and search.
//! Reading a file's EXIF takes a few milliseconds, more on a share: it's
//! done off the UI thread when first needed, and kept in the cache folder.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;

use negs_library::{Facts, PhotoFile};
use serde::{Deserialize, Serialize};

use crate::lightroom::exif_date;
use crate::photo_facts::PhotoFacts;

/// More would only wait for the same card or share.
const READERS: usize = 4;
/// Folders browsed once and forgotten would otherwise add up.
const KEPT: usize = 200_000;

/// The file as it was read. It's read again once it changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Read {
    size: u64,
    modified_ms: i64,
    taken: Option<i64>,
    camera: String,
    lens: String,
}

pub fn cache_file() -> PathBuf {
    crate::session::cache_dir().join("Facts.json")
}

/// The facts of `files`, from `cache` or the files themselves. Stops early
/// once `cancelled`, keeping what it has read.
pub fn read(files: &[PhotoFile], cache: &Path, cancelled: &AtomicBool) -> HashMap<PathBuf, Facts> {
    let mut kept: HashMap<PathBuf, Read> = std::fs::read(cache).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default();
    let new: Vec<&PhotoFile> = files.iter().filter(|f| kept.get(&f.path).is_none_or(|r| (r.size, r.modified_ms) != stamp(f))).collect();
    let next = AtomicUsize::new(0);
    let found: Vec<(PathBuf, Read)> = std::thread::scope(|scope| {
        let reader = || {
            let mut found = vec![];
            while !cancelled.load(Ordering::Relaxed)
                && let Some(file) = new.get(next.fetch_add(1, Ordering::Relaxed))
            {
                // Reading one that's only in the cloud would download it.
                if !crate::platform::is_cloud_placeholder(&file.path) {
                    found.push((file.path.clone(), read_one(file)));
                }
            }
            found
        };
        let readers: Vec<_> = (0..READERS.min(new.len())).map(|_| scope.spawn(reader)).collect();
        readers.into_iter().flat_map(|r| r.join().unwrap_or_default()).collect()
    });
    let changed = !found.is_empty();
    kept.extend(found);
    let facts = files
        .iter()
        .filter_map(|f| {
            let r = kept.get(&f.path)?;
            Some((f.path.clone(), Facts { taken: r.taken, camera: r.camera.clone(), lens: r.lens.clone() }))
        })
        .collect::<HashMap<_, _>>();
    if changed {
        if kept.len() > KEPT {
            kept.retain(|path, _| facts.contains_key(path));
        }
        // JSON can't hold a name that isn't Unicode: those are read each time.
        kept.retain(|path, _| path.to_str().is_some());
        if let Ok(data) = serde_json::to_vec(&kept) {
            let _ = crate::session::write_atomic(cache, &data);
        }
    }
    facts
}

fn stamp(file: &PhotoFile) -> (u64, i64) {
    let modified = file.modified.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
    (file.size.unwrap_or(0), modified.map_or(0, |d| d.as_millis() as i64))
}

fn read_one(file: &PhotoFile) -> Read {
    let (size, modified_ms) = stamp(file);
    let metadata = spektrafilm_io::read_metadata(&file.path).unwrap_or_default();
    let exif = &metadata.exif;
    let taken = [
        (&exif.date_time_original, &exif.sub_sec_time_original),
        (&exif.create_date, &exif.sub_sec_time_digitized),
    ]
    .into_iter()
    .find_map(|(time, fraction)| taken(time.as_deref()?, fraction.as_deref()));
    let camera = PhotoFacts::camera(metadata.make.as_deref(), metadata.model.as_deref()).unwrap_or_default();
    let lens = exif.lens_model.as_deref().unwrap_or_default().trim_matches(['\0', ' ']).to_owned();
    Read { size, modified_ms, taken, camera, lens }
}

/// "2026:11:15 14:03:22", and "07" hundredths in a field of their own: a
/// burst takes several photographs a second.
fn taken(time: &str, fraction: Option<&str>) -> Option<i64> {
    let (year, month, day) = exif_date(time)?;
    let clock: Vec<i64> = time.get(11..19).unwrap_or_default().split(':').filter_map(|p| p.parse().ok()).collect();
    let seconds = if let [h @ 0..24, m @ 0..60, s @ 0..=60] = clock[..] { h * 3600 + m * 60 + s } else { 0 };
    let digits: String = fraction.unwrap_or_default().chars().take_while(char::is_ascii_digit).take(3).collect();
    let millis = format!("{digits:0<3}").parse::<i64>().unwrap_or(0);
    Some((negs_library::facts::days_from_civil(year.into(), month.into(), day.into()) * 86_400 + seconds) * 1000 + millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_times() {
        assert_eq!(taken("1970:01:02 00:00:01", None), Some(86_401_000));
        assert_eq!(taken("1970:01:01 00:00:00", Some("07")), Some(70));
        assert_eq!(taken("1970:01:01 00:00:00", Some("123456 ")), Some(123));
        assert_eq!(taken("2026:12:21", None).map(negs_library::facts::day).as_deref(), Some("2026-12-21"));
        assert_eq!(taken("0000:00:00 00:00:00", None), None);
        assert_eq!(taken("", None), None);
    }

    #[test]
    fn files_are_read_once_until_they_change() {
        let dir = std::env::temp_dir().join(format!("negs-facts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/sample/DSC_2498.dng");
        let photo = dir.join("a.dng");
        std::fs::copy(&sample, &photo).unwrap();
        std::fs::write(dir.join("b.jpg"), b"no photograph").unwrap();
        let files = || negs_library::folder::listing(&dir, false).unwrap().photos;
        let (cache, go) = (dir.join("cache.json"), AtomicBool::new(false));

        let first = read(&files(), &cache, &go);
        assert_eq!(first[&photo].camera, "Nikon D800");
        assert_eq!(first[&dir.join("b.jpg")], Facts::default());

        // From the cache: a marked entry comes back as it is.
        let marked = std::fs::read_to_string(&cache).unwrap().replace("Nikon", "Kept");
        std::fs::write(&cache, marked).unwrap();
        assert!(read(&files(), &cache, &go)[&photo].camera.starts_with("Kept"));
        std::fs::File::options().append(true).open(&photo).unwrap().set_len(400_000).unwrap();
        assert!(!read(&files(), &cache, &go)[&photo].camera.starts_with("Kept"));

        std::fs::remove_file(&cache).unwrap();
        assert!(read(&files(), &cache, &AtomicBool::new(true)).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
