//! The film and paper tray (IMPLEMENTATION.md §4.5, §5.1; `EditorModel`'s
//! tray in `EditorModel.swift`): a click on a tile tries its stock and the
//! tray stays open; Return, Done, a click outside, a command or any other
//! edit keep it, as one undo step for the whole visit; Esc goes back to the
//! stock from before. The rules are in `tray_rules.rs`; the window in
//! `ui/tray.rs`.

use super::*;
use crate::previews::{Trial, TrayVisit};
use crate::tray_rules::{self as rules, Cancel, Ending, Entry, Section, Submit};

impl Model {
    /// The tray, while it's open.
    pub fn tray(&self) -> Option<&TrayVisit> {
        self.previews.tray.as_ref()
    }

    /// The film's or the output/paper tray can open whenever tiles are on,
    /// a photograph is open and not being cropped (lab scanners live in the
    /// output tray alongside papers).
    /// The output waits for a film.
    pub fn can_open_tray(&self, paper: bool) -> bool {
        if self.state.developer.is_some() {
            return self.prefs.previews && !paper && self.source.is_some() && self.active_plugin_catalog().is_some() && !self.cropping();
        }
        self.prefs.previews && !(paper && self.state.undeveloped) && self.source.is_some() && self.has_catalog() && !self.cropping()
    }

    /// The open tray, film (false) or paper (true), while its tiles are on
    /// screen and may be made.
    pub fn tray_shown(&self) -> Option<bool> {
        self.tray().map(|t| t.paper).filter(|&paper| self.can_open_tray(paper))
    }

    /// Opens the film or paper tray on the current stock, keeping whatever
    /// the other tray was trying.
    pub fn open_tray(&mut self, paper: bool) {
        if self.browsing() || !self.can_open_tray(paper) {
            return;
        }
        if let Some(tray) = &self.previews.tray {
            if tray.paper == paper {
                return;
            }
            self.end_tray(true);
        }
        let id = self.tray_current(paper, false);
        let mut visit = TrayVisit::new(paper, self.state.clone(), id);
        visit.opens_on_scan = !paper && (self.is_negative() || self.looks_like_a_negative());
        self.previews.tray = Some(visit);
        if !paper {
            self.check_looks_negative();
        }
        self.mark(dirty::TRAY | dirty::LAYOUT | dirty::PREVIEWS | dirty::CANVAS | dirty::INSPECTOR);
    }

    /// The tile the tray rings: for output (`paper == true`), the active lab
    /// scanner, Raw negative, or paper stock; for film, Your negative while
    /// read as one, else the film (or the film it's read as). None ("")
    /// before there's a film.
    pub fn tray_current(&self, paper: bool, read_as: bool) -> String {
        if let Some(dev) = &self.state.developer {
            return if paper { String::new() } else { dev.profile.clone() };
        }
        if paper {
            if state::lab_scan_active(&self.state.params) {
                rules::tile_for_scanner(state::lab_scanner_id(&self.state.params)).into()
            } else if json::boolean(self.value("io.scan_film")) && !self.film_is_positive() {
                rules::SCANNER_RAW.into()
            } else {
                self.state.paper.clone()
            }
        } else if self.state.undeveloped {
            String::new()
        } else if self.is_negative() && !read_as {
            crate::negative::STOCK_ID.into()
        } else {
            self.state.film.clone()
        }
    }

    /// The negative's "read as" name: the colour negatives it can be read
    /// as, in the film tray; a second click keeps the one tried.
    pub fn toggle_read_as_tray(&mut self) {
        if self.tray().is_some_and(|t| !t.paper && t.read_as) {
            return self.end_tray(true);
        }
        if !self.is_negative() || !self.can_open_tray(false) {
            return;
        }
        self.end_tray(true);
        let mut visit = TrayVisit::new(false, self.state.clone(), self.state.film.clone());
        visit.read_as = true;
        self.previews.tray = Some(visit);
        self.mark(dirty::TRAY | dirty::LAYOUT | dirty::PREVIEWS | dirty::CANVAS | dirty::INSPECTOR);
    }

    /// A click on a name: opens its tray, or closes it keeping the stock.
    pub fn toggle_tray(&mut self, paper: bool) {
        if self.previews.open(paper) && !self.tray().is_some_and(|t| t.read_as) {
            self.end_tray(true);
        } else {
            self.open_tray(paper);
        }
    }

    /// Tries a stock on the photograph; the tray stays open. Tries aren't
    /// undo steps: keeping one is (`end_tray`). The stock's tile, if it
    /// shows exactly the edit tried, stands in on the canvas until that
    /// edit's develop is in.
    pub fn try_stock(&mut self, id: &str) {
        let Some((paper, read_as)) = self.tray().map(|t| (t.paper, t.read_as)) else { return };
        let Some(source) = self.source.clone() else { return };
        if self.state.developer.is_some() && !paper {
            let mut next = self.state.clone();
            let Some(dev) = next.developer.as_mut() else { return };
            if dev.profile == id || self.active_plugin_catalog().and_then(|c| c.profile(id)).is_none() {
                return;
            }
            dev.profile = id.to_owned();
            let generation = self.source_generation;
            let key = self.external_tile_command(id, &source, generation).map(|cmd| previews::Key::new(generation, &cmd));
            self.replace_state(next);
            self.mark(dirty::TRAY | dirty::INSPECTOR);
            if self.preview_current {
                return;
            }
            if let Some(picture) = self.cached_profile_picture() {
                self.previews.trial = Some(Trial { picture, revision: self.revision, generation });
                self.mark(dirty::CANVAS);
            } else if let Some(key) = key {
                let target = Target::Stock { id: id.to_owned(), paper: false };
                let picture = self.previews.thumb(&target).filter(|t| t.shows(&key)).and_then(|t| t.image.as_ref()).and_then(|b| b.source.as_ref()).map(|s| {
                    let mut picture = crate::picture::Picture::new(s.rgba.clone(), s.width, s.height);
                    picture.wide = s.wide;
                    picture
                });
                if let Some(picture) = picture {
                    self.previews.trial = Some(Trial { picture, revision: self.revision, generation });
                    self.mark(dirty::CANVAS);
                }
            }
            return;
        }
        if id == crate::negative::STOCK_ID && !paper && !read_as {
            return self.try_negative();
        }
        if paper && rules::is_scanner_tile(id) {
            let next = if let Some(model) = rules::scanner_model_for_tile(id) {
                state::choosing_lab_scanner(&self.state, model)
            } else {
                state::choosing_raw_negative(&self.state)
            };
            if next == self.state {
                return;
            }
            let generation = self.source_generation;
            let key = previews::Key::new(generation, &previews::scanner_command(&self.render_state(), id, &source, generation));
            self.replace_state(next);
            self.mark(dirty::TRAY);
            if self.preview_current {
                return;
            }
            let target = Target::Stock { id: id.to_owned(), paper: true };
            let picture = self.previews.thumb(&target).filter(|t| t.shows(&key)).and_then(|t| t.image.as_ref()).and_then(|b| b.source.as_ref()).map(|s| {
                let mut picture = crate::picture::Picture::new(s.rgba.clone(), s.width, s.height);
                picture.wide = s.wide;
                picture
            });
            if let Some(picture) = picture {
                self.previews.trial = Some(Trial { picture, revision: self.revision, generation });
                self.mark(dirty::CANVAS);
            }
            return;
        }
        // Only the tray's own kind: a film is never printed on as a paper.
        let Some(stock) = self.stocks.iter().find(|s| s.paper == paper && s.id == id) else { return };
        if read_as && !crate::negative::readable(stock) {
            return;
        }
        let next = self.choosing_stock(&self.state, id, paper, read_as);
        if next == self.state {
            return;
        }
        // The tile shows this edit if it was made from the request it would
        // be made from before the change.
        let generation = self.source_generation;
        let key = previews::Key::new(generation, &self.tile_command(&self.render_state(), stock, &source, generation));
        self.replace_state(next);
        self.mark(dirty::TRAY);
        if self.preview_current {
            return;
        }
        let target = Target::Stock { id: id.to_owned(), paper };
        let picture = self.previews.thumb(&target).filter(|t| t.shows(&key)).and_then(|t| t.image.as_ref()).and_then(|b| b.source.as_ref()).map(|s| {
            let mut picture = crate::picture::Picture::new(s.rgba.clone(), s.width, s.height);
            picture.wide = s.wide;
            picture
        });
        if let Some(picture) = picture {
            self.previews.trial = Some(Trial { picture, revision: self.revision, generation });
            self.mark(dirty::CANVAS);
        }
    }

    /// The stand-in on the canvas: the tile of the stock just tried, until
    /// a frame of that edit is shown, unless the original is.
    pub fn shown_trial(&self) -> Option<&Trial> {
        let trial = self.previews.trial.as_ref()?;
        let current = (trial.revision, trial.generation) == (self.revision, self.source_generation);
        let developed = self.shown_frame.is_some_and(|f| (f.revision, f.generation) == (self.revision, self.source_generation));
        (current && !developed && self.original.is_none() && !self.cropping() && !self.render_failed).then_some(trial)
    }

    /// ← →: the previous or next stock, in the tray's order, through the
    /// favourites and on into the groups; among the matches while searching.
    pub fn step_tray(&mut self, offset: i32) {
        let Some(tray) = self.tray() else { return };
        let current = self.tray_current(tray.paper, tray.read_as);
        let places = rules::places(&self.tray_sections());
        let Some(place) = rules::step(&current, tray.in_favourites, offset, &places) else { return };
        if let Some(tray) = &mut self.previews.tray {
            tray.in_favourites = place.favourite;
        }
        self.try_stock(&place.stock);
        // The row follows the stock stepped to, even when it was already tried.
        self.mark(dirty::TRAY);
    }

    /// ↑ ↓ in the GPUI app's list: the stock above or below, in the same
    /// column (`stock_list::step_row`).
    pub fn step_tray_row(&mut self, down: bool) {
        let Some(tray) = self.tray() else { return };
        let current = self.tray_current(tray.paper, tray.read_as);
        let Some(place) = crate::stock_list::step_row(&current, tray.in_favourites, down, &self.tray_sections()) else { return };
        if let Some(tray) = &mut self.previews.tray {
            tray.in_favourites = place.favourite;
        }
        self.try_stock(&place.stock);
        self.mark(dirty::TRAY);
    }

    /// A tile clicked: its stock, from its copy among the favourites or in its group.
    pub fn choose_tile(&mut self, id: &str, favourites: bool) {
        if let Some(tray) = &mut self.previews.tray {
            tray.in_favourites = favourites;
        }
        self.try_stock(id);
    }

    /// A vendor develop can occupy the worker for seconds. Give the user a
    /// chance to pick another look once they can actually see this one.
    pub(super) fn defer_profile_refinement(&mut self) {
        let frame = (self.revision, self.source_generation);
        self.deferred_profile = Some(frame);
        host::after(Duration::from_millis(600), move |model| {
            if model.deferred_profile == Some(frame) {
                model.resume_profile_refinement();
            }
        });
    }

    pub(super) fn resume_profile_refinement(&mut self) {
        if self.deferred_profile.take() == Some((self.revision, self.source_generation)) {
            self.settle_quick_frame();
        }
    }

    /// Return, Done, a click outside, a command or another edit keep the
    /// stock being tried, as one undo step from the stock before the tray
    /// opened; Esc puts that one back (§5.1). Either closes the tray.
    pub fn end_tray(&mut self, keep: bool) {
        self.end_lens_list(keep);
        let Some(tray) = self.previews.tray.take() else { return };
        if self.uses_external_developer() {
            // A warm SDK session can hold hundreds of MB per process. Keep
            // completed tiles, but ignore cancellations from the retired workers.
            self.previews.external_epoch += 1;
            self.plugins.clear_thumbnail_clients();
        }
        let before = self.with_preferences(tray.before.clone());
        match rules::ending(keep, before, &self.state, tray.action()) {
            Ending::Nothing => {}
            Ending::Step(before, action) => {
                self.register_undo(before, action);
                // The kept stock reaches the sidecar now, once.
                self.library_edited();
            }
            Ending::Restore(before) => self.replace_state(before),
        }
        self.negative_tray_ended();
        self.resume_profile_refinement();
        self.mark(dirty::TRAY | dirty::LAYOUT | dirty::PREVIEWS | dirty::CANVAS | dirty::INSPECTOR | dirty::CHROME);
    }

    /// The tray's groups as shown (`StockTray.sections`): the favourites
    /// first, then each group; while searching only the matches.
    pub fn tray_sections(&self) -> Vec<Section> {
        let Some(tray) = self.tray() else { return vec![] };
        if let Some(catalog) = self.active_plugin_catalog() {
            let matched = catalog.profile_sections(&tray.query);
            let favourites: Vec<Entry> = catalog
                .profiles
                .iter()
                .filter(|p| self.prefs.is_favorite(&p.id, false))
                .map(|p| Entry::new(p.id.clone(), p.name.clone()))
                .collect();
            return rules::sections(matched, favourites, &tray.query);
        }
        let (paper, read_as) = (tray.paper, tray.read_as);
        let (mut films, papers) = (self.listed_films(), self.listed_papers());
        // Reading a negative: the colour negatives only.
        if read_as {
            films.retain(|s| crate::negative::readable(s));
        }
        let groups = if paper { state::matching(&tray.query, state::paper_groups(&papers)) } else { state::matching(&tray.query, state::film_groups(&films, &papers)) };
        let entry = |s: &Stock| Entry::new(s.id.clone(), s.name.clone());
        let matched = groups.into_iter().map(|g| Section::group(g.title, g.stocks.into_iter().map(entry).collect())).collect();
        // Films listed only (Settings › Fotufilm films).
        let listed = if paper { &papers } else { &films };
        let favourites = self.favorite_stocks(paper).into_iter().filter(|s| listed.iter().any(|f| f.id == s.id)).map(entry).collect();
        let rows = rules::sections(matched, favourites, &tray.query);
        let rows = rules::with_scan(rows, paper, read_as, &tray.query, crate::negative::NAME);
        rules::with_scanners(rows, paper, self.film_is_positive(), &tray.query)
    }

    /// The name of the stock the tray opened on, once another is tried.
    pub fn tray_before_name(&self) -> Option<String> {
        let tray = self.tray()?;
        let current = self.tray_current(tray.paper, tray.read_as);
        if let Some(catalog) = self.active_plugin_catalog() {
            return tray.tried(&current).then(|| catalog.profile_name(&tray.before_id));
        }
        if tray.before_id == crate::negative::STOCK_ID {
            return tray.tried(&current).then(|| crate::negative::NAME.into());
        }
        if tray.before_id.is_empty() {
            return tray.tried(&current).then(|| super::NO_FILM.to_lowercase());
        }
        if let Some(name) = rules::scanner_tile_name(&tray.before_id) {
            return tray.tried(&current).then(|| name.into());
        }
        tray.tried(&current).then(|| self.stocks.iter().find(|s| s.paper == tray.paper && s.id == tray.before_id).map_or_else(|| tray.before_id.clone(), |s| s.name.clone()))
    }

    /// Typing in Search filters the film tray (and the GPUI app's paper
    /// list) at once, and never edits the photograph.
    pub fn set_tray_query(&mut self, query: &str) {
        let papers_too = self.scan_tab;
        let Some(tray) = self.previews.tray.as_mut().filter(|t| (!t.paper || papers_too) && t.query != query) else { return };
        tray.query = query.to_owned();
        // The thumbnails asked for follow the matches.
        self.mark(dirty::TRAY | dirty::PREVIEWS);
    }

    /// Return in Search tries the first match; with nothing typed it keeps.
    pub fn tray_submit(&mut self) {
        let Some(tray) = self.tray() else { return };
        match rules::submit(&tray.query) {
            Submit::Keep => self.end_tray(true),
            Submit::TryFirst => {
                let first = self.tray_sections().into_iter().find(|s| !s.favourites).and_then(|s| s.stocks.into_iter().next());
                if let Some(first) = first {
                    self.choose_tile(&first.id, false);
                }
            }
        }
    }

    /// Esc in Search clears it; in an empty Search it goes back, as anywhere in the tray.
    pub fn tray_cancel_search(&mut self) {
        let Some(tray) = self.tray() else { return };
        match rules::cancel(&tray.query) {
            Cancel::Clear => self.set_tray_query(""),
            Cancel::GoBack => self.end_tray(false),
        }
    }
}
