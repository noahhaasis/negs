//! The order of the strip and grid, and what a photograph's file says about
//! itself, for that order and for searching.

use crate::folder::{PhotoFile, standard_compare};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortBy {
    /// Folder after folder, by name in each: the roll's own order.
    #[default]
    Folder,
    Name,
    Taken,
    Rating,
}

impl SortBy {
    /// In the menu's order, with its words.
    pub const CHOICES: [(SortBy, &'static str); 4] =
        [(SortBy::Folder, "Folder"), (SortBy::Name, "File Name"), (SortBy::Taken, "Capture Time"), (SortBy::Rating, "Rating")];

    fn key(self) -> &'static str {
        match self {
            SortBy::Folder => "folder",
            SortBy::Name => "name",
            SortBy::Taken => "taken",
            SortBy::Rating => "rating",
        }
    }

    /// From the start, and from the end.
    pub fn directions(self) -> [&'static str; 2] {
        match self {
            SortBy::Folder => ["In Order", "Reversed"],
            SortBy::Name => ["A to Z", "Z to A"],
            SortBy::Taken => ["Oldest First", "Newest First"],
            SortBy::Rating => ["Lowest First", "Highest First"],
        }
    }
}

/// Remembered for the app, as the filter is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sort {
    pub by: SortBy,
    pub descending: bool,
}

impl Sort {
    /// The best first, everything else from the start.
    pub fn new(by: SortBy) -> Sort {
        Sort { by, descending: by == SortBy::Rating }
    }

    /// For the grid's sentence: "Showing all 12 photographs, newest first".
    pub fn words(self) -> &'static str {
        match (self.by, self.descending) {
            (SortBy::Folder, false) => "by folder",
            (SortBy::Folder, true) => "by folder, reversed",
            (SortBy::Name, false) => "by name",
            (SortBy::Name, true) => "by name, Z to A",
            (SortBy::Taken, false) => "oldest first",
            (SortBy::Taken, true) => "newest first",
            (SortBy::Rating, false) => "lowest rated first",
            (SortBy::Rating, true) => "highest rated first",
        }
    }

    pub fn to_text(self) -> String {
        format!("{}{}", if self.descending { "-" } else { "" }, self.by.key())
    }

    /// Reads `to_text`'s form. Anything else is the roll's own order.
    pub fn from_text(text: &str) -> Sort {
        let (descending, key) = text.strip_prefix('-').map_or((false, text), |key| (true, key));
        SortBy::CHOICES.iter().find(|(by, _)| by.key() == key).map_or_else(Sort::default, |(by, _)| Sort { by: *by, descending })
    }

    /// `order` holds indices into `files`, in the roll's own order. Equals
    /// keep it, or its reverse with everything else, except that photographs
    /// of the same rating always read forwards.
    pub fn arrange(self, order: &mut [usize], files: &[PhotoFile], facts: &HashMap<PathBuf, Facts>, rating: impl Fn(&PhotoFile) -> u8) {
        match self.by {
            SortBy::Folder => {}
            SortBy::Name => order.sort_by(|&a, &b| standard_compare(&files[a].name, &files[b].name)),
            SortBy::Taken => order.sort_by_cached_key(|&i| taken(&files[i], facts)),
            SortBy::Rating => order.sort_by_cached_key(|&i| if self.descending { u8::MAX - rating(&files[i]) } else { rating(&files[i]) }),
        }
        if self.descending && self.by != SortBy::Rating {
            order.reverse();
        }
    }
}

/// From the file's EXIF data. Empty where it says nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// The camera's clock, in milliseconds as if it ran on UTC: cameras
    /// seldom say which time zone they are in.
    pub taken: Option<i64>,
    pub camera: String,
    pub lens: String,
}

/// "2026-12-21", of `Facts::taken`.
pub fn day(taken: i64) -> String {
    let (y, m, d) = civil_from_days(taken.div_euclid(86_400_000));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Days since 1970 to a date, and back (Howard Hinnant's algorithms).
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((yoe + era * 400 + i64::from(m <= 2)) as i32, m, d)
}

pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// A scan has no capture time: when the file was written stands in for it.
fn taken(file: &PhotoFile, facts: &HashMap<PathBuf, Facts>) -> i64 {
    let written = || file.modified?.duration_since(SystemTime::UNIX_EPOCH).ok().map(|d| d.as_millis() as i64);
    facts.get(&file.path).and_then(|f| f.taken).or_else(written).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn file(path: &str, written: u64) -> PhotoFile {
        let mut file = PhotoFile::new(path.into(), None);
        file.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_millis(written));
        file
    }

    #[test]
    fn the_orders() {
        let files = [file("/a/IMG_10.dng", 40), file("/a/IMG_9.dng", 10), file("/b/IMG_2.dng", 20), file("/b/scan.tif", 25)];
        let facts = HashMap::from([
            ("/a/IMG_10.dng".into(), Facts { taken: Some(30), ..Facts::default() }),
            ("/a/IMG_9.dng".into(), Facts { taken: Some(20), ..Facts::default() }),
            ("/b/IMG_2.dng".into(), Facts { taken: Some(20), ..Facts::default() }),
        ]);
        let order = |by, descending| {
            let mut order = vec![0, 1, 2, 3];
            Sort { by, descending }.arrange(&mut order, &files, &facts, |f| if f.name == "IMG_9.dng" { 5 } else { 1 });
            order
        };
        assert_eq!(order(SortBy::Folder, false), [0, 1, 2, 3]);
        assert_eq!(order(SortBy::Folder, true), [3, 2, 1, 0]);
        assert_eq!(order(SortBy::Name, false), [2, 1, 0, 3], "2 before 10");
        assert_eq!(order(SortBy::Taken, false), [1, 2, 3, 0], "the scan by its file");
        assert_eq!(order(SortBy::Taken, true), [0, 3, 2, 1]);
        assert_eq!(order(SortBy::Rating, true), [1, 0, 2, 3], "equals still read forwards");
        assert_eq!(order(SortBy::Rating, false), [0, 2, 3, 1]);
    }

    #[test]
    fn dates_count_both_ways() {
        for days in (-800_000..800_000).step_by(37) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y.into(), m.into(), d.into()), days);
        }
    }

    #[test]
    fn an_order_is_remembered() {
        for (by, _) in SortBy::CHOICES {
            for descending in [false, true] {
                let sort = Sort { by, descending };
                assert_eq!(Sort::from_text(&sort.to_text()), sort);
            }
        }
        assert_eq!(Sort::from_text("by moon"), Sort::default());
        assert!(Sort::new(SortBy::Rating).descending);
    }
}
