//! The lens list beside Prep › Lens: the Lensfun database's lenses for one
//! photograph, the ones most like its own first. A lens without contacts
//! names itself at most by what was typed into the camera, so its corrections
//! are picked by hand, or a similar lens's stand in.
//!
//! DIPs; y from the top of the list's content.

use spektrafilm_io::lens::database::Choice;

pub const WIDTH: f64 = 304.0;
/// Search above the categories.
pub const HEADER: f64 = 78.0;
pub const FOOT: f64 = 34.0;
/// A group's title, and a lens: its name over what it corrects.
pub const HEAD: f64 = 30.0;
pub const ROW: f64 = 42.0;
pub const PAD_BOTTOM: f64 = 10.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Category {
    #[default]
    Closest,
    Primes,
    Zooms,
    All,
}

impl Category {
    pub fn title(self) -> &'static str {
        match self {
            Self::Closest => "Closest",
            Self::Primes => "Primes",
            Self::Zooms => "Zooms",
            Self::All => "All",
        }
    }

    /// The ones offered: nothing is close to an unknown focal length.
    pub fn shown(focal: bool) -> &'static [Category] {
        const ALL: [Category; 4] = [Category::Closest, Category::Primes, Category::Zooms, Category::All];
        if focal { &ALL } else { &ALL[1..] }
    }

    pub fn or_all(self, focal: bool) -> Self {
        if self == Self::Closest && !focal { Self::All } else { self }
    }
}

/// The lenses for the open photograph.
#[derive(Clone, Debug, Default)]
pub struct Lenses {
    /// By name.
    pub all: Vec<Choice>,
    /// What the file itself has corrections for: the lens's name, or empty
    /// for data its camera recorded.
    pub own: Option<String>,
    pub focal: Option<f64>,
    /// The file or the edit has an aperture.
    pub aperture: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// The file's own corrections, or none.
    Own,
    /// A place in `Lenses::all`.
    Lens(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Empty for the file's own.
    pub title: String,
    pub rows: Vec<Row>,
}

/// Letters and digits, without case or accents ("Voigtländer").
fn plain(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|c| match c {
            'ä' | 'á' | 'à' => 'a',
            'ö' | 'ó' | 'ø' => 'o',
            'ü' | 'ú' => 'u',
            'é' | 'è' => 'e',
            c => c,
        })
        .collect()
}

/// A millimetre or f-number without a needless ".0".
pub fn number(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 { format!("{rounded:.0}") } else { format!("{rounded:.1}") }
}

/// The groups shown. `own`: the file's own corrections (or having none) can
/// be gone back to; `recent` are the lenses picked last.
pub fn groups(lenses: &Lenses, own: bool, query: &str, category: Category, recent: &[String]) -> Vec<Group> {
    let all = &lenses.all;
    let words: Vec<String> = plain(query).split_whitespace().map(str::to_string).collect();
    let kind = |c: &Choice| match category {
        Category::Primes => !c.zoom(),
        Category::Zooms => c.zoom(),
        _ => true,
    };
    let by_likeness = |mut found: Vec<usize>| {
        found.sort_by(|&a, &b| all[a].unlike.total_cmp(&all[b].unlike).then(a.cmp(&b)));
        found
    };
    let which = |keep: &dyn Fn(&Choice) -> bool| (0..all.len()).filter(|&i| kind(&all[i]) && keep(&all[i])).collect::<Vec<_>>();
    let mut out: Vec<Group> = Vec::new();
    let mut add = |title: String, found: Vec<usize>| {
        if !found.is_empty() {
            out.push(Group { title, rows: found.into_iter().map(Row::Lens).collect() });
        }
    };
    if !words.is_empty() {
        let found = (0..all.len()).filter(|&i| {
            let name = plain(&all[i].name);
            words.iter().all(|w| name.contains(w.as_str()))
        });
        let found = found.collect();
        add("Found".into(), if lenses.focal.is_some() { by_likeness(found) } else { found });
        return out;
    }
    add("Recent".into(), recent.iter().filter_map(|name| all.iter().position(|c| c.name == *name && kind(c))).collect());
    match lenses.focal.filter(|_| category != Category::All) {
        None => add("All lenses".into(), which(&|_| true)),
        Some(focal) => {
            if category != Category::Zooms {
                let mut near = by_likeness(which(&|c| !c.zoom() && (c.focal[0] / focal - 1.0).abs() < 0.08));
                // None made for it: the nearest there are.
                if near.is_empty() {
                    near = by_likeness(which(&|c| !c.zoom()));
                    near.truncate(8);
                }
                add(format!("Primes near {} mm", number(focal)), near);
            }
            if category != Category::Primes {
                add(format!("Zooms that reach {} mm", number(focal)), by_likeness(which(&|c| c.zoom() && c.focal[0] <= focal && c.focal[1] >= focal)));
            }
        }
    }
    if own {
        out.insert(0, Group { title: String::new(), rows: vec![Row::Own] });
    }
    out
}

/// Under a lens's name: what it corrects on this photograph.
pub fn words(choice: &Choice, lenses: &Lenses, decimal: char) -> String {
    if lenses.focal.is_none() && choice.zoom() {
        return "Needs the focal length".into();
    }
    let one = |v: f64| format!("{v:.1}").replace('.', &decimal.to_string());
    let mut out = Vec::new();
    if let Some(bend) = choice.distortion.map(|d| d * 100.0) {
        out.push(match bend {
            b if b.abs() < 0.25 => "almost no distortion".to_string(),
            b if b < 0.0 => format!("barrel {}%", one(-b)),
            b => format!("pincushion {}%", one(b)),
        });
    }
    if let Some(stops) = choice.vignetting {
        let at = if lenses.aperture { String::new() } else { format!(" at f/{}", number(choice.at).replace('.', &decimal.to_string())) };
        out.push(format!("corners {} stops darker{at}", one(stops)));
    }
    if out.is_empty() { "colour fringing only".into() } else { out.join(" \u{b7} ") }
}

/// The file's own entry: its name, and the words under it.
pub fn own_words(lenses: &Lenses) -> (String, &'static str) {
    match lenses.own.as_deref() {
        Some("") => ("The camera\u{2019}s corrections".into(), "From the file"),
        Some(name) => (name.into(), "From the file"),
        None => ("None".into(), "The lens as it is"),
    }
}

/// Each row with its top, and each title with its.
pub fn layout(groups: &[Group]) -> (Vec<(f64, &str)>, Vec<(f64, Row)>, f64) {
    let (mut titles, mut rows, mut y) = (vec![], vec![], 0.0);
    for group in groups {
        if group.title.is_empty() {
            y += 6.0;
        } else {
            titles.push((y, group.title.as_str()));
            y += HEAD;
        }
        for &row in &group.rows {
            rows.push((y, row));
            y += ROW;
        }
    }
    (titles, rows, y + PAD_BOTTOM)
}

/// The row after (`down`) or before the one at `at`, among all shown.
pub fn step(groups: &[Group], at: Option<usize>, down: bool) -> Option<(usize, Row)> {
    let rows: Vec<Row> = groups.iter().flat_map(|g| g.rows.iter().copied()).collect();
    let to = match at {
        None => 0,
        Some(at) if down => (at + 1).min(rows.len().saturating_sub(1)),
        Some(at) => at.saturating_sub(1),
    };
    rows.get(to).map(|&row| (to, row))
}

/// The scroll that shows a row whose top is `y`.
pub fn reveal(scroll: f64, y: f64, viewport: f64, content: f64) -> f64 {
    let scroll = scroll.min(y - HEAD).max(y + ROW + 8.0 - viewport);
    scroll.clamp(0.0, (content - viewport).max(0.0))
}

/// In place of the lenses, when none shows.
pub fn no_match(lenses: &Lenses) -> &'static str {
    if lenses.all.is_empty() {
        "The size of this camera\u{2019}s sensor isn\u{2019}t known, and measurements can\u{2019}t be fitted to it without."
    } else {
        "No lens by that name. A similar one is often close enough for the corners."
    }
}

/// The apertures to say one was used at: the widest it has, then whole stops.
pub fn apertures(widest: Option<f64>) -> Vec<f64> {
    let widest = widest.unwrap_or(1.0);
    let mut out = vec![widest];
    out.extend([1.4, 2.0, 2.8, 4.0, 5.6, 8.0, 11.0, 16.0].into_iter().filter(|&n| n > widest * 1.05));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lens(name: &str, focal: [f64; 2], unlike: f64) -> Choice {
        Choice { name: name.into(), focal, widest: Some(2.0), distortion: Some(-0.009), vignetting: Some(2.66), at: 2.0, unlike }
    }

    fn lenses(focal: Option<f64>) -> Lenses {
        let all = vec![
            lens("Canon 24-70mm", [24.0, 70.0], 0.5),
            lens("Nikkor 28mm f/2.8", [28.0; 2], 2.0),
            lens("Sigma 85mm", [85.0; 2], 64.0),
            lens("Voigtländer Nokton 28mm", [28.0; 2], 0.2),
        ];
        Lenses { all, own: None, focal, aperture: true }
    }

    fn shown(groups: &[Group]) -> Vec<(&str, Vec<Row>)> {
        groups.iter().map(|g| (g.title.as_str(), g.rows.clone())).collect()
    }

    #[test]
    fn the_likest_come_first() {
        use Row::{Lens, Own};
        let l = lenses(Some(28.0));
        assert_eq!(shown(&groups(&l, false, "", Category::Closest, &[])), [("Primes near 28 mm", vec![Lens(3), Lens(1)]), ("Zooms that reach 28 mm", vec![Lens(0)])]);
        let recent = ["Sigma 85mm".to_string(), "Gone 1mm".into()];
        assert_eq!(shown(&groups(&l, true, "", Category::Primes, &recent)), [("", vec![Own]), ("Recent", vec![Lens(2)]), ("Primes near 28 mm", vec![Lens(3), Lens(1)])]);
        assert_eq!(shown(&groups(&l, false, "", Category::All, &[])), [("All lenses", vec![Lens(0), Lens(1), Lens(2), Lens(3)])]);
        // Without a focal length, nothing is closest.
        assert_eq!(shown(&groups(&lenses(None), false, "", Category::Closest.or_all(false), &[])), [("All lenses", vec![Lens(0), Lens(1), Lens(2), Lens(3)])]);
        // Nothing near 300 mm: the likest primes.
        assert_eq!(groups(&lenses(Some(300.0)), false, "", Category::Closest, &[])[0].rows, [Lens(3), Lens(1), Lens(2)]);
    }

    #[test]
    fn search_ignores_accents_and_looks_through_every_kind() {
        let l = lenses(Some(28.0));
        assert_eq!(shown(&groups(&l, true, "28 voigtlander", Category::Zooms, &[])), [("Found", vec![Row::Lens(3)])]);
        assert!(groups(&l, true, "thypoch", Category::All, &[]).is_empty());
    }

    #[test]
    fn a_lens_says_what_it_corrects() {
        let mut l = lenses(Some(28.0));
        assert_eq!(words(&l.all[3], &l, '.'), "barrel 0.9% \u{b7} corners 2.7 stops darker");
        l.aperture = false;
        assert_eq!(words(&l.all[3], &l, ','), "barrel 0,9% \u{b7} corners 2,7 stops darker at f/2");
        assert_eq!(words(&l.all[0], &lenses(None), '.'), "Needs the focal length");
        assert!(no_match(&l).starts_with("No lens by that name") && no_match(&Lenses::default()).contains("sensor"));
        assert_eq!(own_words(&l), ("None".into(), "The lens as it is"));
    }

    #[test]
    fn keys_step_and_the_row_is_kept_in_view() {
        let l = lenses(Some(28.0));
        let g = groups(&l, false, "", Category::Closest, &[]);
        assert_eq!(step(&g, None, true), Some((0, Row::Lens(3))));
        assert_eq!(step(&g, Some(1), true), Some((2, Row::Lens(0))));
        assert_eq!(step(&g, Some(2), true), Some((2, Row::Lens(0))));
        assert_eq!(step(&g, Some(0), false), Some((0, Row::Lens(3))));
        assert_eq!(step(&[], None, true), None);
        let (titles, rows, height) = layout(&g);
        assert_eq!((titles.len(), rows.len()), (2, 3));
        assert_eq!(height, 2.0 * HEAD + 3.0 * ROW + PAD_BOTTOM);
        assert_eq!(reveal(0.0, rows[2].0, 100.0, height), rows[2].0 + ROW + 8.0 - 100.0);
        assert_eq!(reveal(100.0, rows[0].0, 100.0, height), 0.0);
    }

    #[test]
    fn apertures_start_at_the_widest() {
        assert_eq!(apertures(Some(1.5)), [1.5, 2.0, 2.8, 4.0, 5.6, 8.0, 11.0, 16.0]);
        assert_eq!(apertures(Some(2.8))[..2], [2.8, 4.0]);
    }
}
