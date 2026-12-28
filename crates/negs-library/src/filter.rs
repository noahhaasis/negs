//! Which photographs the strip and grid show, and the words for it
//! (`LibraryFilter`, `SheetWords`, `FilterMenu`).

use crate::folder::PhotoFile;
use crate::item::Summary;
use crate::json::Json;
use crate::sidecar::Flag;
use crate::facts::{Facts, day};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RatingFilter {
    #[default]
    Any,
    /// At least this many stars, 1 to 5.
    AtLeast(u8),
    Unrated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FlagFilter {
    Pick,
    Unflagged,
    Reject,
}

impl FlagFilter {
    /// In the menu's order, with its words.
    pub const CHOICES: [(FlagFilter, &'static str); 3] = [(FlagFilter::Pick, "Picks"), (FlagFilter::Unflagged, "Unflagged"), (FlagFilter::Reject, "Rejected")];

    fn key(self) -> &'static str {
        match self {
            FlagFilter::Pick => "pick",
            FlagFilter::Unflagged => "unflagged",
            FlagFilter::Reject => "reject",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum EditsFilter {
    #[default]
    Any,
    Edited,
    Unedited,
}

/// Remembered for the app, not per folder.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub rating: RatingFilter,
    /// The flags shown; empty shows every one.
    pub flags: BTreeSet<FlagFilter>,
    pub edits: EditsFilter,
    /// Words that must all be in the file or folder name, the camera, the
    /// lens or the date.
    pub text: String,
    pub camera: Option<String>,
    pub lens: Option<String>,
}

/// A part of the sheet's sentence: words, then an underlined one that
/// opens the filter menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterWord {
    pub lead: String,
    pub word: String,
}

impl Filter {
    pub fn active(&self) -> bool {
        *self != Filter::default()
    }

    /// Looks at the photograph's file, not only at its ratings and edits.
    pub fn searches(&self) -> bool {
        !self.text.trim().is_empty() || self.camera.is_some() || self.lens.is_some()
    }

    /// Whether the file is one it searches for. Until its `facts` are read
    /// it's found by name only.
    pub fn finds(&self, file: &PhotoFile, facts: Option<&Facts>) -> bool {
        let is = |wanted: &Option<String>, has: Option<&String>| wanted.as_ref().is_none_or(|w| has == Some(w));
        if !is(&self.camera, facts.map(|f| &f.camera)) || !is(&self.lens, facts.map(|f| &f.lens)) {
            return false;
        }
        if self.text.trim().is_empty() {
            return true;
        }
        let folder = file.path.parent().and_then(|p| p.file_name()).unwrap_or_default().to_string_lossy();
        let (camera, lens) = facts.map_or(("", ""), |f| (&f.camera, &f.lens));
        let day = facts.and_then(|f| f.taken).map(day).unwrap_or_default();
        let hay = format!("{}\n{folder}\n{camera}\n{lens}\n{day}", file.name).to_lowercase();
        self.text.to_lowercase().split_whitespace().all(|word| hay.contains(word))
    }

    pub fn includes(&self, summary: &Summary) -> bool {
        match self.rating {
            RatingFilter::Any => {}
            RatingFilter::AtLeast(stars) => {
                if summary.rating < stars {
                    return false;
                }
            }
            RatingFilter::Unrated => {
                if summary.rating != 0 {
                    return false;
                }
            }
        }
        if !self.flags.is_empty() {
            let flag = match summary.flag {
                Some(Flag::Pick) => FlagFilter::Pick,
                Some(Flag::Reject) => FlagFilter::Reject,
                None => FlagFilter::Unflagged,
            };
            if !self.flags.contains(&flag) {
                return false;
            }
        }
        match self.edits {
            EditsFilter::Any => true,
            EditsFilter::Edited => summary.edited,
            EditsFilter::Unedited => !summary.edited,
        }
    }

    /// The menu's flag items turn on and off.
    pub fn toggle_flag(&mut self, flag: FlagFilter) {
        if !self.flags.remove(&flag) {
            self.flags.insert(flag);
        }
    }

    /// Edited and Unedited exclude each other; choosing the one that's on
    /// turns it off.
    pub fn toggle_edits(&mut self, choice: EditsFilter) {
        self.edits = if self.edits == choice { EditsFilter::Any } else { choice };
    }

    /// What the filter lets through, as the sheet's sentence says it:
    /// "rated *★★★ or more*", "*picks or rejected*", "*edited*".
    pub fn words(&self) -> Vec<FilterWord> {
        let mut parts = Vec::new();
        let part = |lead: &str, word: String| FilterWord { lead: lead.into(), word };
        match self.rating {
            RatingFilter::Any => {}
            RatingFilter::AtLeast(5) => parts.push(part("rated ", "★★★★★".into())),
            RatingFilter::AtLeast(stars) => parts.push(part("rated ", format!("{} or more", "★".repeat(stars as usize)))),
            RatingFilter::Unrated => parts.push(part("", "unrated".into())),
        }
        let flags: Vec<String> = FlagFilter::CHOICES.iter().filter(|(f, _)| self.flags.contains(f)).map(|(_, t)| t.to_lowercase()).collect();
        if !flags.is_empty() {
            parts.push(part("", flags.join(" or ")));
        }
        match self.edits {
            EditsFilter::Any => {}
            EditsFilter::Edited => parts.push(part("", "edited".into())),
            EditsFilter::Unedited => parts.push(part("", "unedited".into())),
        }
        if let Some(camera) = &self.camera {
            parts.push(part("taken with ", camera.clone()));
        }
        if let Some(lens) = &self.lens {
            parts.push(part("through ", lens.clone()));
        }
        if !self.text.trim().is_empty() {
            parts.push(part("", format!("“{}”", self.text.trim())));
        }
        parts
    }

    /// The rating items of the filter menu, in order, with what each sets.
    pub fn rating_choices() -> Vec<(RatingFilter, String)> {
        let mut out = vec![(RatingFilter::Any, "Any Rating".to_string())];
        for stars in 1..=5u8 {
            let title = if stars == 5 { "★★★★★".to_string() } else { format!("≥ {}", "★".repeat(stars as usize)) };
            out.push((RatingFilter::AtLeast(stars), title));
        }
        out.push((RatingFilter::Unrated, "Unrated Only".into()));
        out
    }

    /// As macOS keeps it in its settings (`LibraryFilter`'s Codable form).
    pub fn to_json(&self) -> Json {
        let rating = match self.rating {
            RatingFilter::Any => Json::from_pairs([("any", Json::object())]),
            RatingFilter::AtLeast(n) => Json::from_pairs([("atLeast", Json::from_pairs([("_0", Json::from(n as i64))]))]),
            RatingFilter::Unrated => Json::from_pairs([("unrated", Json::object())]),
        };
        let edits = match self.edits {
            EditsFilter::Any => "any",
            EditsFilter::Edited => "edited",
            EditsFilter::Unedited => "unedited",
        };
        let mut pairs = vec![
            ("rating", rating),
            ("flags", Json::Array(self.flags.iter().map(|f| Json::string(f.key())).collect())),
            ("edits", Json::string(edits)),
        ];
        let text = Some(&self.text).filter(|t| !t.trim().is_empty());
        for (key, value) in [("text", text), ("camera", self.camera.as_ref()), ("lens", self.lens.as_ref())] {
            pairs.extend(value.map(|v| (key, Json::string(v.as_str()))));
        }
        Json::from_pairs(pairs)
    }

    /// Reads `to_json`'s form, and filters saved before Unedited, which had
    /// only `editedOnly`. Anything unreadable is no filter.
    pub fn from_json(json: &Json) -> Filter {
        let mut filter = Filter::default();
        let rating = json.get("rating");
        if rating.as_object().is_some_and(|o| o.contains_key("unrated")) {
            filter.rating = RatingFilter::Unrated;
        } else if let Some(n) = rating.at("atLeast._0").as_integer().filter(|n| (1..=5).contains(n)) {
            filter.rating = RatingFilter::AtLeast(n as u8);
        }
        for flag in json.get("flags").as_array().into_iter().flatten() {
            if let Some((f, _)) = FlagFilter::CHOICES.iter().find(|(f, _)| Some(f.key()) == flag.as_str()) {
                filter.flags.insert(*f);
            }
        }
        filter.edits = match json.get("edits").as_str() {
            Some("edited") => EditsFilter::Edited,
            Some("unedited") => EditsFilter::Unedited,
            Some(_) => EditsFilter::Any,
            None if json.get("editedOnly") == &Json::Bool(true) => EditsFilter::Edited,
            None => EditsFilter::Any,
        };
        let text = |key| json.get(key).as_str().map(str::to_string);
        filter.text = text("text").unwrap_or_default();
        filter.camera = text("camera");
        filter.lens = text("lens");
        filter
    }
}

/// "1 photograph", "12 photographs".
pub fn photographs(count: usize) -> String {
    if count == 1 { "1 photograph".into() } else { format!("{count} photographs") }
}

/// The grid foot's count: "12 photographs · 1 selected", or "4 of 12
/// photographs" while filtered.
pub fn count_words(shown: usize, total: usize, selected: usize, filtered: bool) -> String {
    if filtered {
        return format!("{shown} of {}", photographs(total));
    }
    if selected > 0 { format!("{} · {selected} selected", photographs(total)) } else { photographs(total) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_rules() {
        let unrated = Summary::default();
        let three = Summary { rating: 3, ..Summary::default() };
        let five_pick = Summary { rating: 5, flag: Some(Flag::Pick), ..Summary::default() };
        let reject = Summary { rating: 4, flag: Some(Flag::Reject), ..Summary::default() };
        let edited = Summary { edited: true, ..Summary::default() };
        let all = [&unrated, &three, &five_pick, &reject, &edited];
        let mut filter = Filter::default();
        assert!(!filter.active());
        assert!(all.iter().all(|s| filter.includes(s)), "everything shows by default, rejects too");
        filter.rating = RatingFilter::AtLeast(3);
        assert_eq!(all.map(|s| filter.includes(s)), [false, true, true, true, false]);
        filter.rating = RatingFilter::AtLeast(5);
        assert_eq!(all.map(|s| filter.includes(s)), [false, false, true, false, false]);
        filter.rating = RatingFilter::Unrated;
        assert_eq!(all.map(|s| filter.includes(s)), [true, false, false, false, true]);
        let filter = Filter { flags: BTreeSet::from([FlagFilter::Pick, FlagFilter::Unflagged]), ..Filter::default() };
        assert_eq!(all.map(|s| filter.includes(s)), [true, true, true, false, true]);
        let filter = Filter { edits: EditsFilter::Edited, ..Filter::default() };
        assert_eq!(all.map(|s| filter.includes(s)), [false, false, false, false, true]);
        let filter = Filter { edits: EditsFilter::Unedited, ..Filter::default() };
        assert_eq!(all.map(|s| filter.includes(s)), [true, true, true, true, false]);
    }

    #[test]
    fn a_search_reads_names_dates_and_the_camera() {
        assert_eq!([0, 951_782_400_000, 1_797_811_200_000, -1].map(day), ["1970-01-01", "2000-02-29", "2026-12-21", "1969-12-31"]);
        let file = PhotoFile::new("/photos/Québec/IMG_0412.CR3".into(), None);
        let facts = Facts { taken: Some(1_797_811_200_000), camera: "Canon EOS R5".into(), lens: "RF50mm F1.2 L USM".into() };
        let finds = |text: &str| Filter { text: text.into(), ..Filter::default() }.finds(&file, Some(&facts));
        for text in ["", "  ", "0412", "QUÉBEC", "r5 rf50", "2026-12", "img canon 1.2"] {
            assert!(finds(text), "{text}");
        }
        assert!(!finds("photos"), "only the folder it's in");
        assert!(!finds("0412 nikon"), "every word");
        assert!(!Filter { text: "canon".into(), ..Filter::default() }.finds(&file, None));
        assert!(Filter { text: "0412".into(), ..Filter::default() }.finds(&file, None), "the name needs no reading");

        let mut filter = Filter { camera: Some("Canon EOS R5".into()), ..Filter::default() };
        assert!(filter.active() && filter.searches() && filter.finds(&file, Some(&facts)) && !filter.finds(&file, None));
        filter.lens = Some("EF50mm".into());
        filter.text = "beach".into();
        assert!(!filter.finds(&file, Some(&facts)));
        assert_eq!(Filter::from_json(&filter.to_json()), filter);
        let words: Vec<String> = filter.words().into_iter().map(|w| w.lead + &w.word).collect();
        assert_eq!(words, ["taken with Canon EOS R5", "through EF50mm", "“beach”"]);
    }

    #[test]
    fn words_as_the_sheet_says_them() {
        let filter = Filter { rating: RatingFilter::AtLeast(3), flags: BTreeSet::from([FlagFilter::Reject, FlagFilter::Pick]), edits: EditsFilter::Edited, ..Filter::default() };
        let words: Vec<(String, String)> = filter.words().into_iter().map(|w| (w.lead, w.word)).collect();
        assert_eq!(
            words,
            [("rated ".into(), "★★★ or more".into()), ("".into(), "picks or rejected".into()), ("".into(), "edited".into())] as [(String, String); 3]
        );
        assert_eq!(Filter { rating: RatingFilter::AtLeast(5), ..Filter::default() }.words()[0].word, "★★★★★");
        assert_eq!(count_words(4, 12, 0, true), "4 of 12 photographs");
        assert_eq!(count_words(12, 12, 1, false), "12 photographs · 1 selected");
        assert_eq!(count_words(1, 1, 0, false), "1 photograph");
        let titles: Vec<String> = Filter::rating_choices().into_iter().map(|(_, t)| t).collect();
        assert_eq!(titles, ["Any Rating", "≥ ★", "≥ ★★", "≥ ★★★", "≥ ★★★★", "★★★★★", "Unrated Only"]);
    }

    #[test]
    fn the_filter_is_remembered_in_the_macs_form() {
        let filter = Filter { rating: RatingFilter::AtLeast(2), flags: BTreeSet::from([FlagFilter::Reject]), edits: EditsFilter::Unedited, ..Filter::default() };
        assert_eq!(filter.to_json().to_compact_sorted(), r#"{"edits":"unedited","flags":["reject"],"rating":{"atLeast":{"_0":2}}}"#);
        assert_eq!(Filter::from_json(&filter.to_json()), filter);
        let old = Json::parse(br#"{"rating":{"any":{}},"flags":["pick"],"editedOnly":true}"#).unwrap();
        assert_eq!(Filter::from_json(&old), Filter { flags: BTreeSet::from([FlagFilter::Pick]), edits: EditsFilter::Edited, ..Filter::default() });
        let mut toggled = Filter::default();
        toggled.toggle_edits(EditsFilter::Edited);
        toggled.toggle_edits(EditsFilter::Edited);
        toggled.toggle_flag(FlagFilter::Pick);
        toggled.toggle_flag(FlagFilter::Pick);
        assert!(!toggled.active());
    }
}
