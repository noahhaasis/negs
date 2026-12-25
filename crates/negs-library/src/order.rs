//! The order the strip and the grid show a folder in: by name, as Finder
//! does, or by the date each photograph was taken.

/// A photograph's date: milliseconds since 1970 as a clock where it was
/// taken showed them (EXIF rarely says which time zone).
pub type Taken = i64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Name,
    OldestFirst,
    NewestFirst,
}

impl Order {
    /// The menus' rows.
    pub const CHOICES: [(Order, &'static str); 3] =
        [(Order::Name, "Name"), (Order::OldestFirst, "Date Taken, Oldest First"), (Order::NewestFirst, "Date Taken, Newest First")];

    /// How the preferences keep it.
    pub fn key(self) -> &'static str {
        match self {
            Order::Name => "name",
            Order::OldestFirst => "oldestFirst",
            Order::NewestFirst => "newestFirst",
        }
    }

    /// By name for one a later version may have.
    pub fn from_key(key: &str) -> Order {
        Order::CHOICES.iter().map(|(order, _)| *order).find(|o| o.key() == key).unwrap_or_default()
    }

    pub fn by_date(self) -> bool {
        self != Order::Name
    }
}
