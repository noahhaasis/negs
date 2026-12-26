//! The stock list's geometry (the GPUI app): the film or paper list that
//! opens beside the inspector's cards, in place of the tray under the
//! photograph. The same groups, tiles and visit as the tray
//! (`tray_rules`), laid out down two compact columns that scroll, with
//! Search above a single-row category bar at its top.
//!
//! DIPs; y from the top of the list's content (add the scroll's offset to
//! get the screen's), x from the left edge of the scrolling column.

use crate::tray_rules::{self as rules, Place, Section};

/// Compact 9:5 tiles so the open list stays narrow beside the photograph.
pub const TILE: f64 = 186.0;
pub const PICTURE: f64 = 104.0;
/// A tile with its name: the picture, the gap and the name's line.
pub const TILE_HEIGHT: f64 = PICTURE + rules::NAME_GAP + rules::NAME_LINE;
pub const COLUMNS: usize = 2;
/// Between the columns, and between rows (room for the pencil ring, 7 out
/// at the sides and 6 above).
pub const COLUMN_GAP: f64 = 14.0;
pub const ROW_GAP: f64 = 16.0;
/// A group's title over its tiles, and the gap after its last row.
pub const HEAD: f64 = 30.0;
pub const GROUP_GAP: f64 = 10.0;
/// Round the tiles in the scrolling column.
pub const PAD_X: f64 = 14.0;
pub const PAD_TOP: f64 = 6.0;
pub const PAD_BOTTOM: f64 = 16.0;
/// The top bar: Search above a single horizontal row of category tabs.
pub const HEADER: f64 = 78.0;
/// The foot: the hint, the paper lock and Done.
pub const FOOT: f64 = 38.0;
/// The scrolling column's width, and the list's.
pub const COLUMN: f64 = PAD_X * 2.0 + TILE * COLUMNS as f64 + COLUMN_GAP;
pub const WIDTH: f64 = COLUMN;
/// The list's height: its content's, within these and the window's room.
pub const MIN_HEIGHT: f64 = 320.0;
/// Between the list and the inspector, and from the window's foot.
pub const GAP: f64 = 10.0;
pub const MARGIN: f64 = 12.0;
/// The tip pointing at the card the list belongs to.
pub const TIP: f64 = 7.0;

/// Concise label for a group in the compact single-row category bar.
pub fn tab_label(title: &str) -> &str {
    crate::i18n::tr_ref(match title {
        "Color Negative" => "Negative",
        "Color Slide" => "Slide",
        "Motion Picture" => "Cinema",
        "Black & White" => "B&W",
        "Lab Scanners" => "Scanners",
        "Motion Picture Print" => "Cine Print",
        other => other,
    })
}

/// How many rows of tiles `count` makes.
pub fn rows(count: usize) -> usize {
    count.div_ceil(COLUMNS)
}

/// A group's height: its title and its rows.
pub fn section_height(section: &Section) -> f64 {
    let rows = rows(section.stocks.len()) as f64;
    HEAD + rows * TILE_HEIGHT + (rows - 1.0).max(0.0) * ROW_GAP
}

/// Where each group's title starts.
pub fn tops(sections: &[Section]) -> Vec<f64> {
    let mut y = PAD_TOP;
    sections
        .iter()
        .map(|s| {
            let top = y;
            y += section_height(s) + GROUP_GAP;
            top
        })
        .collect()
}

/// The whole column's height.
pub fn content_height(sections: &[Section]) -> f64 {
    let groups: f64 = sections.iter().map(section_height).sum();
    PAD_TOP + groups + sections.len().saturating_sub(1) as f64 * GROUP_GAP + PAD_BOTTOM
}

/// The `index`th tile's top left in the group whose title is at `top`.
pub fn tile_origin(top: f64, index: usize) -> (f64, f64) {
    let (row, column) = (index / COLUMNS, index % COLUMNS);
    (PAD_X + column as f64 * (TILE + COLUMN_GAP), top + HEAD + row as f64 * (TILE_HEIGHT + ROW_GAP))
}

/// `stock`'s tile's top in `section`.
pub fn tile_y(stock: &str, section: usize, sections: &[Section]) -> Option<f64> {
    let index = sections.get(section)?.stocks.iter().position(|e| e.id == stock)?;
    Some(tile_origin(tops(sections)[section], index).1)
}

pub fn clamp(y: f64, visible: f64, content: f64) -> f64 {
    y.max(0.0).min((content - visible).max(0.0))
}

/// The group in view, marked in the rail: the last whose title is within
/// 40 of the column's top.
pub fn current(scrolled_to: f64, tops: &[f64]) -> usize {
    tops.iter().rposition(|&t| t <= scrolled_to + 40.0).unwrap_or(0)
}

/// The group the rail marks: the one it jumped to (`jumped`: the group and
/// the offset the jump rests at) while the list glides there or rests
/// there, since the last groups can't scroll their titles to the top;
/// otherwise the group in view.
pub fn marked(scrolled_to: f64, tops: &[f64], jumped: Option<(usize, f64)>, gliding: bool) -> usize {
    match jumped {
        Some((group, rest)) if gliding || (scrolled_to - rest).abs() < 0.5 => group,
        _ => current(scrolled_to, tops),
    }
}

/// The offset that puts a group's title at the column's top, as the rail's index jumps.
pub fn jump(top: f64, visible: f64, content: f64) -> f64 {
    clamp(top - PAD_TOP, visible, content)
}

/// The offset after scrolling `offset` to show `stock`'s tile: centred
/// (as the list opens), or moved only if it's partly out of view.
pub fn reveal(offset: f64, stock: &str, in_favourites: bool, centre: bool, sections: &[Section], visible: f64) -> f64 {
    let Some(section) = rules::section_of(stock, sections, in_favourites) else { return offset };
    let Some(y) = tile_y(stock, section, sections) else { return offset };
    let content = content_height(sections);
    // Its ring reaches 6 above the picture; its name ends the tile.
    if !centre && y - 8.0 >= offset && y + TILE_HEIGHT + 4.0 <= offset + visible {
        return offset;
    }
    let target = if centre { y - (visible - TILE_HEIGHT) / 2.0 } else if y - 8.0 < offset { y - 8.0 - HEAD } else { y + TILE_HEIGHT + 8.0 - visible };
    clamp(target, visible, content)
}

/// The offset after a wheel or touchpad scroll of `dy` (positive down the list).
pub fn scrolled(offset: f64, dy: f64, visible: f64, content: f64) -> f64 {
    clamp(offset + dy, visible, content)
}

/// The tiles in view (with a tile's margin): their group, index and top
/// left, y on screen (the scroll taken off).
pub fn visible_tiles(sections: &[Section], scroll: f64, visible: f64) -> Vec<(usize, usize, f64, f64)> {
    let mut out = vec![];
    for (si, (section, top)) in sections.iter().zip(tops(sections)).enumerate() {
        if top - scroll > visible + TILE_HEIGHT || top + section_height(section) - scroll < -TILE_HEIGHT {
            continue;
        }
        for i in 0..section.stocks.len() {
            let (x, y) = tile_origin(top, i);
            let y = y - scroll;
            if y + TILE_HEIGHT + ROW_GAP < 0.0 || y - ROW_GAP > visible {
                continue;
            }
            out.push((si, i, x, y));
        }
    }
    out
}

/// The list's height: its header, content and foot, at least `MIN_HEIGHT`,
/// at most the `room` the window has (from the inspector's top down).
pub fn height(sections: &[Section], room: f64) -> f64 {
    let wanted = (HEADER + content_height(sections) + FOOT).max(MIN_HEIGHT);
    wanted.min(room.max(1.0))
}

/// ↑ ↓: the tile above or below `current` (its favourites' copy if
/// `in_favourites`), in the same column, on into the next or previous
/// group; held at either end. A copy of the same stock is passed over.
pub fn step_row(current: &str, in_favourites: bool, down: bool, sections: &[Section]) -> Option<Place> {
    let place = |si: usize, i: usize| Place { stock: sections[si].stocks[i].id.clone(), favourite: sections[si].favourites };
    let Some(mut si) = rules::section_of(current, sections, in_favourites) else {
        return sections.iter().position(|s| !s.stocks.is_empty()).map(|si| place(si, 0));
    };
    let mut i = sections[si].stocks.iter().position(|e| e.id == current)?;
    for _ in 0..sections.iter().map(|s| s.stocks.len()).sum::<usize>() {
        let len = sections[si].stocks.len();
        let column = i % COLUMNS;
        let next = if down {
            if i + COLUMNS < len {
                Some((si, i + COLUMNS))
            } else if i / COLUMNS + 1 < rows(len) {
                // The last row is short: its last tile.
                Some((si, len - 1))
            } else {
                (si + 1..sections.len()).find(|&n| !sections[n].stocks.is_empty()).map(|n| (n, column.min(sections[n].stocks.len() - 1)))
            }
        } else if i >= COLUMNS {
            Some((si, i - COLUMNS))
        } else {
            (0..si).rev().find(|&n| !sections[n].stocks.is_empty()).map(|n| {
                let len = sections[n].stocks.len();
                (n, ((rows(len) - 1) * COLUMNS + column).min(len - 1))
            })
        };
        let (nsi, ni) = next?;
        (si, i) = (nsi, ni);
        if sections[si].stocks[i].id != current {
            return Some(place(si, i));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_rules::Entry;

    fn group(title: &str, ids: &[&str]) -> Section {
        Section::group(title, ids.iter().map(|id| Entry::new(*id, *id)).collect())
    }

    fn favourites(ids: &[&str]) -> Section {
        Section { favourites: true, ..group(rules::FAVOURITES, ids) }
    }

    fn sample() -> Vec<Section> {
        vec![group("Scan", &["neg"]), favourites(&["gold", "portra"]), group("Color Negative", &["gold", "portra", "ektar"]), group("Black & White", &["trix", "hp5"])]
    }

    #[test]
    fn groups_stack_down_two_columns() {
        let s = sample();
        let t = tops(&s);
        let row = TILE_HEIGHT + ROW_GAP;
        assert_eq!(t[0], PAD_TOP);
        assert_eq!(t[1], PAD_TOP + HEAD + TILE_HEIGHT + GROUP_GAP);
        // Three tiles: two rows.
        assert_eq!(section_height(&s[2]), HEAD + 2.0 * TILE_HEIGHT + ROW_GAP);
        assert_eq!(tile_origin(t[2], 0), (PAD_X, t[2] + HEAD));
        assert_eq!(tile_origin(t[2], 1), (PAD_X + TILE + COLUMN_GAP, t[2] + HEAD));
        assert_eq!(tile_origin(t[2], 2), (PAD_X, t[2] + HEAD + row));
        let last = s.len() - 1;
        assert_eq!(content_height(&s), t[last] + section_height(&s[last]) + PAD_BOTTOM);
        assert_eq!(WIDTH, 14.0 * 2.0 + 186.0 * 2.0 + 14.0);
    }

    #[test]
    fn the_rail_follows_the_scroll_and_jumps() {
        let s = sample();
        let t = tops(&s);
        assert_eq!(current(0.0, &t), 0);
        assert_eq!(current(t[2] - 30.0, &t), 2);
        assert_eq!(current(t[2] - 50.0, &t), 1);
        let content = content_height(&s);
        assert_eq!(jump(t[2], 300.0, content), t[2] - PAD_TOP);
        // Never past the end.
        assert_eq!(jump(t[3], 600.0, content), (content - 600.0).max(0.0));
    }

    #[test]
    fn reveal_centres_on_opening_and_moves_only_to_show() {
        let s = sample();
        let visible = 400.0;
        let content = content_height(&s);
        let y = tile_y("trix", 3, &s).unwrap();
        let centred = reveal(0.0, "trix", false, true, &s, visible);
        assert_eq!(centred, clamp(y - (visible - TILE_HEIGHT) / 2.0, visible, content));
        // In view already: stays.
        assert_eq!(reveal(centred, "hp5", false, false, &s, visible), centred);
        // The favourites' copy, or the group's.
        let fav = tile_y("gold", 1, &s).unwrap();
        let own = tile_y("gold", 2, &s).unwrap();
        assert!(fav < own);
        assert_eq!(reveal(0.0, "gold", true, false, &s, visible), 0.0);
        let below = reveal(0.0, "gold", false, false, &s, 200.0);
        assert!(below > 0.0 && own + TILE_HEIGHT <= below + 200.0);
    }

    #[test]
    fn a_jump_to_a_last_group_marks_it() {
        let s = sample();
        let t = tops(&s);
        let visible = 400.0;
        let content = content_height(&s);
        let last = s.len() - 1;
        let rest = jump(t[last], visible, content);
        // Its title can't reach the top, so the group in view is an earlier one.
        assert!(current(rest, &t) < last, "the sample's last group should be short");
        assert_eq!(marked(rest, &t, Some((last, rest)), false), last);
        assert_eq!(marked(0.0, &t, Some((last, rest)), true), last);
        // Scrolled away: the group in view again.
        assert_eq!(marked(rest - 50.0, &t, Some((last, rest)), false), current(rest - 50.0, &t));
        assert_eq!(marked(rest, &t, None, false), current(rest, &t));
    }

    #[test]
    fn only_tiles_in_view_are_drawn() {
        let s = sample();
        let all: usize = s.iter().map(|g| g.stocks.len()).sum();
        assert_eq!(visible_tiles(&s, 0.0, 5000.0).len(), all);
        let some = visible_tiles(&s, 0.0, 200.0);
        assert!(some.iter().all(|&(si, ..)| si <= 1), "{some:?}");
        let end = visible_tiles(&s, content_height(&s) - 200.0, 200.0);
        assert!(end.iter().any(|&(si, i, ..)| (si, i) == (3, 0)));
        assert!(end.iter().all(|&(si, ..)| si >= 2));
    }

    #[test]
    fn up_and_down_keep_the_column_across_groups() {
        let s = sample();
        let down = |id: &str, fav: bool| step_row(id, fav, true, &s).map(|p| (p.stock, p.favourite));
        let up = |id: &str, fav: bool| step_row(id, fav, false, &s).map(|p| (p.stock, p.favourite));
        // Your negative → the first favourite.
        assert_eq!(down("neg", false), Some(("gold".into(), true)));
        // The favourites' Portra (right column) → the group's Portra's
        // copy is passed over: Color Negative's right column is Portra too,
        // so on down to Ektar's row… which has only the left tile.
        assert_eq!(down("portra", true), Some(("ektar".into(), false)));
        assert_eq!(down("gold", false), Some(("ektar".into(), false)));
        // A short last row: from the right column to its one tile.
        assert_eq!(down("portra", false), Some(("ektar".into(), false)));
        assert_eq!(down("ektar", false), Some(("trix".into(), false)));
        // Held at the end.
        assert_eq!(down("hp5", false), None);
        assert_eq!(up("trix", false), Some(("ektar".into(), false)));
        assert_eq!(up("hp5", false), Some(("ektar".into(), false)));
        // Up from the group's Gold: the favourites' Gold is passed over.
        assert_eq!(up("gold", false), Some(("neg".into(), false)));
        assert_eq!(up("neg", false), None);
        // Not in the list: the first tile.
        assert_eq!(down("velvia", false), Some(("neg".into(), false)));
    }

    #[test]
    fn the_list_fits_the_window() {
        let s = sample();
        let h = height(&s, 2000.0);
        assert_eq!(h, (HEADER + content_height(&s) + FOOT).max(MIN_HEIGHT));
        assert_eq!(height(&s, 250.0), 250.0);
    }

    #[test]
    fn compact_tab_labels_shorten_long_group_names() {
        assert_eq!(tab_label("Color Negative"), "Negative");
        assert_eq!(tab_label("Color Slide"), "Slide");
        assert_eq!(tab_label("Motion Picture"), "Cinema");
        assert_eq!(tab_label("Black & White"), "B&W");
        assert_eq!(tab_label("Lab Scanners"), "Scanners");
        assert_eq!(tab_label("Motion Picture Print"), "Cine Print");
        assert_eq!(tab_label("Favourites"), "Favourites");
        assert_eq!(tab_label("Color Paper"), "Color Paper");
        assert_eq!(tab_label("Scan"), "Scan");
    }
}
