//! The order the strip and the grid show photographs in: by name, as Finder
//! does, by the date each was taken, or by rating.

use crate::folder::{PhotoFile, modified_ms, standard_compare};

/// A photograph's date: milliseconds since 1970 as a clock where it was
/// taken showed them (EXIF rarely says which time zone).
pub type Taken = i64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    /// Folder after folder, by name in each: how an import starts. In a
    /// single folder it is `Name`.
    Folder,
    #[default]
    Name,
    NameReversed,
    OldestFirst,
    NewestFirst,
    HighestRated,
    LowestRated,
}

impl Order {
    /// The menus' rows.
    pub const CHOICES: [(Order, &'static str); 7] = [
        (Order::Folder, "Folder"),
        (Order::Name, "Name"),
        (Order::NameReversed, "Name, Z to A"),
        (Order::OldestFirst, "Date Taken, Oldest First"),
        (Order::NewestFirst, "Date Taken, Newest First"),
        (Order::HighestRated, "Rating, Highest First"),
        (Order::LowestRated, "Rating, Lowest First"),
    ];

    /// How the preferences keep it.
    pub fn key(self) -> &'static str {
        match self {
            Order::Folder => "folder",
            Order::Name => "name",
            Order::NameReversed => "nameReversed",
            Order::OldestFirst => "oldestFirst",
            Order::NewestFirst => "newestFirst",
            Order::HighestRated => "highestRated",
            Order::LowestRated => "lowestRated",
        }
    }

    /// By name for one a later version may have.
    pub fn from_key(key: &str) -> Order {
        Order::CHOICES.iter().map(|(order, _)| *order).find(|o| o.key() == key).unwrap_or_default()
    }

    pub fn by_date(self) -> bool {
        matches!(self, Order::OldestFirst | Order::NewestFirst)
    }

    pub fn by_rating(self) -> bool {
        matches!(self, Order::HighestRated | Order::LowestRated)
    }

    /// Puts `files` in this order. One whose date isn't read yet goes by its
    /// file's, which a camera's files share; ones taken at the same time, or
    /// rated the same, go by name. Newest first is oldest first backwards.
    pub fn arrange(self, files: &mut [PhotoFile], taken: impl Fn(&PhotoFile) -> Option<Taken>, rating: impl Fn(&PhotoFile) -> u8) {
        if self == Order::Folder {
            return files.sort_by(|a, b| a.path.parent().cmp(&b.path.parent()).then_with(|| standard_compare(&a.name, &b.name)));
        }
        files.sort_by(|a, b| standard_compare(&a.name, &b.name).then_with(|| a.path.cmp(&b.path)));
        match self {
            Order::Folder | Order::Name => {}
            Order::NameReversed => files.reverse(),
            Order::OldestFirst | Order::NewestFirst => {
                files.sort_by_cached_key(|f| taken(f).unwrap_or_else(|| modified_ms(f)));
                if self == Order::NewestFirst {
                    files.reverse();
                }
            }
            Order::HighestRated => files.sort_by_cached_key(|f| std::cmp::Reverse(rating(f))),
            Order::LowestRated => files.sort_by_cached_key(rating),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn the_orders() {
        let file = |path: &str, written: u64| {
            let mut file = PhotoFile::new(path.into(), None);
            file.modified = Some(SystemTime::UNIX_EPOCH + Duration::from_millis(written));
            file
        };
        let files = [file("/a/IMG_10.dng", 40), file("/a/IMG_9.dng", 10), file("/b/IMG_2.dng", 20), file("/b/scan.tif", 25)];
        let taken = |f: &PhotoFile| match f.name.as_str() {
            "IMG_10.dng" => Some(30),
            "scan.tif" => None,
            _ => Some(20),
        };
        let order = |order: Order| {
            let mut files = files.clone();
            order.arrange(&mut files, taken, |f| if f.name == "IMG_9.dng" { 5 } else { 1 });
            files.map(|f| f.name.trim_start_matches("IMG_").split('.').next().unwrap().to_string())
        };
        assert_eq!(order(Order::Folder), ["9", "10", "2", "scan"]);
        assert_eq!(order(Order::Name), ["2", "9", "10", "scan"], "2 before 10");
        assert_eq!(order(Order::NameReversed), ["scan", "10", "9", "2"]);
        assert_eq!(order(Order::OldestFirst), ["2", "9", "scan", "10"], "the scan by its file");
        assert_eq!(order(Order::NewestFirst), ["10", "scan", "9", "2"]);
        assert_eq!(order(Order::HighestRated), ["9", "2", "10", "scan"], "equals still read forwards");
        assert_eq!(order(Order::LowestRated), ["2", "10", "scan", "9"]);
    }
}
