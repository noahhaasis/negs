//! The library's behaviours, one at a time (`LibraryTests.swift`), on
//! copies in a temporary folder.

use negs_library::edits::EditGroup;
use negs_library::sidecar::{self, sidecar_path};
use negs_library::{Config, EditState, Flag, FolderBin, Item, Json, Library, Order, PhotoFile};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str, photos: &[&str]) -> Folder {
        let dir = std::env::temp_dir().join(format!("negs-library-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("photos")).unwrap();
        for name in photos {
            std::fs::write(dir.join("photos").join(name), name.as_bytes()).unwrap();
        }
        Folder(dir)
    }

    fn photos(&self) -> PathBuf {
        self.0.join("photos")
    }

    fn photo(&self, name: &str) -> PathBuf {
        self.photos().join(name)
    }

    fn library(&self) -> Library {
        Library::new(
            self.photos(),
            Config {
                data: root().join("data"),
                app: "test".into(),
                bin: Box::new(FolderBin::new(self.0.join("bin"))),
                pairing: true,
                sidecars: true,
                id_seed: Some(7),
            },
        )
        .unwrap()
    }

    fn sidecar(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(sidecar_path(&self.photo(name))).ok()
    }

    fn raw(&self, name: &str) -> Option<Json> {
        sidecar::read_raw(&self.photo(name)).unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn with_contrast(state: &EditState, value: f64) -> EditState {
    let mut next = state.clone();
    next.params.set_at("prep.contrast", Json::Number(value));
    next
}

#[test]
fn ratings_and_flags_are_written_and_undone_byte_for_byte() {
    let folder = Folder::new("ratings", &["a.jpg", "b.jpg"]);
    let mut library = folder.library();
    let a = Item::photo(folder.photo("a.jpg"));
    let b = Item::photo(folder.photo("b.jpg"));
    let outcome = library.set_rating(&[a.clone()], 4);
    assert_eq!(outcome.note.unwrap().text, "★★★★");
    assert_eq!(library.summary(&a).rating, 4);
    let raw = folder.raw("a.jpg").unwrap();
    assert_eq!(raw.at("variants.0.rating").as_integer(), Some(4));
    assert_eq!(raw.get("negs").as_integer(), Some(1));
    assert_eq!(raw.get("defaultsVersion").as_integer(), Some(sidecar::LATEST_DEFAULTS as i64));
    assert_eq!(raw.get("app").as_str(), Some("test"));
    assert!(folder.sidecar("a.jpg").unwrap().contains("\"rating\" : 4"), "the Mac's spacing");

    let note = library.change_rating(&[a.clone(), b.clone()], 1).note.unwrap();
    assert_eq!((note.text.as_str(), note.count), ("Rating Raised", 2));
    assert_eq!((library.summary(&a).rating, library.summary(&b).rating), (5, 1));
    assert_eq!(library.undo_name(), Some("Rating"));
    let before = folder.sidecar("a.jpg");
    library.set_flag(&[a.clone()], Some(Flag::Reject));
    assert_eq!(library.rejected(), [a.clone()]);
    library.undo();
    assert_eq!(folder.sidecar("a.jpg"), before);
    library.undo();
    library.undo();
    assert_eq!(folder.sidecar("a.jpg"), None, "back to no sidecar at all");
    assert_eq!(folder.sidecar("b.jpg"), None);
    assert_eq!(library.summary(&a).rating, 0);
    library.redo();
    assert_eq!(library.summary(&a).rating, 4);
    assert_eq!(folder.raw("a.jpg").unwrap().at("variants.0.rating").as_integer(), Some(4));
}

/// Undone after another app changed the same file, a rating is merged
/// with what is there now rather than writing old bytes over it.
#[test]
fn undo_merges_with_another_apps_write() {
    let folder = Folder::new("merge", &["a.jpg"]);
    let mut library = folder.library();
    let a = Item::photo(folder.photo("a.jpg"));
    library.set_rating(&[a.clone()], 2);
    let mut raw = folder.raw("a.jpg").unwrap();
    raw.set_at("variants.0.flag", Json::string("pick"));
    raw.set_at("lightroom", Json::Bool(true));
    sidecar::write_raw(&folder.photo("a.jpg"), Some(&raw)).unwrap();
    let (changed, _) = library.refresh(false);
    assert_eq!(changed, [folder.photo("a.jpg")]);
    assert_eq!(library.summary(&a).flag, Some(Flag::Pick));
    library.undo();
    let raw = folder.raw("a.jpg").unwrap();
    assert_eq!(raw.at("variants.0.rating"), &Json::Null);
    assert_eq!(raw.at("variants.0.flag").as_str(), Some("pick"));
    assert_eq!(raw.get("lightroom"), &Json::Bool(true));
}

#[test]
fn thumbnails_read_stored_edits_without_opening() {
    let folder = Folder::new("thumbs", &["a.jpg", "b.jpg"]);
    let mut library = folder.library();
    let (a, b) = (Item::photo(folder.photo("a.jpg")), Item::photo(folder.photo("b.jpg")));
    assert_eq!(library.thumbnail_state(&a), None, "no sidecar: it develops unedited");
    library.open(&a);
    let state = library.state().unwrap().clone();
    library.edit(with_contrast(&state, 0.25));
    library.save().unwrap();
    library.open(&b);
    let before = folder.sidecar("a.jpg");
    let (stored, solved) = library.thumbnail_state(&a).unwrap();
    assert_eq!(stored.params.at("prep.contrast").as_f64(), Some(0.25));
    assert_eq!(stored, with_contrast(&state, 0.25), "as opening it shows it");
    assert!(!solved);
    assert_eq!(library.open_item(), Some(&b), "the open photograph stays");
    assert_eq!(folder.sidecar("a.jpg"), before, "nothing is written");
    // The unedited look ignores what follows the photograph before.
    let plain = library.unedited_state();
    let mut sized = plain.clone();
    sized.params.set_at("io.photo_long_side_px", Json::from(1200i64));
    let look = negs_library::thumbnail::unedited_look(&plain);
    assert_eq!(look, negs_library::thumbnail::unedited_look(&sized));
    assert_ne!(look, negs_library::thumbnail::unedited_look(&with_contrast(&plain, 0.25)));
    assert_eq!(look.len(), 32);
}

#[test]
fn the_open_photograph_saves_only_what_changed() {
    let folder = Folder::new("open", &["a.jpg", "b.jpg"]);
    let mut library = folder.library();
    let a = Item::photo(folder.photo("a.jpg"));
    let opened = library.open(&a);
    assert_eq!(opened.problem, None);
    assert!(!library.unsaved());
    library.save().unwrap();
    assert_eq!(folder.sidecar("a.jpg"), None, "opening writes nothing");
    let state = library.state().unwrap().clone();
    library.edit(with_contrast(&state, 0.25));
    assert!(library.unsaved());
    library.save().unwrap();
    let raw = folder.raw("a.jpg").unwrap();
    assert_eq!(raw.at("variants.0.edits.params.prep.contrast").as_f64(), Some(0.25));
    assert_eq!(raw.at("variants.0.edits.film").as_str(), Some("kodak_gold_200"));
    assert!(library.look(&a).is_some());
    let (changed, _) = library.refresh(false);
    assert!(changed.is_empty(), "its own write isn't another app's");
    // Back where it started: the edits go again.
    library.edit(state.clone());
    library.save().unwrap();
    assert_eq!(folder.sidecar("a.jpg"), None);
    // Leaving with edits makes them Paste from Previous's.
    library.edit(with_contrast(&state, 0.5));
    let b = Item::photo(folder.photo("b.jpg"));
    library.open(&b);
    assert_eq!(library.previous_edits().unwrap().params.at("prep.contrast").as_f64(), Some(0.5));
    library.paste_from_previous(&[b.clone()]);
    assert_eq!(library.state().unwrap().params.at("prep.contrast").as_f64(), Some(0.5));
    assert_eq!(folder.raw("b.jpg").unwrap().at("variants.0.edits.params.prep.contrast").as_f64(), Some(0.5));
    assert_eq!(library.undo_name(), Some("Paste from Previous"));
    let outcome = library.undo().unwrap();
    assert!(outcome.open_changed);
    assert_eq!(folder.sidecar("b.jpg"), None);
    assert_eq!(library.state().unwrap().params.at("prep.contrast").as_f64(), Some(0.0));
}

#[test]
fn paste_takes_the_chosen_parts_and_reset_removes_them() {
    let folder = Folder::new("paste", &["a.jpg", "b.jpg", "c.jpg"]);
    let mut library = folder.library();
    let [a, b, c] = ["a.jpg", "b.jpg", "c.jpg"].map(|n| Item::photo(folder.photo(n)));
    library.open(&a);
    let mut state = with_contrast(library.state().unwrap(), 0.3);
    state.film = "kodak_portra_400".into();
    state.params.set_at("io.rotate_cw", Json::Number(1.0));
    library.edit(state);
    library.set_rating(&[c.clone()], 3);
    assert_eq!(library.copy_edits(&a, BTreeSet::from([EditGroup::FilmAndPaper])).note.unwrap().text, "Edits Copied");
    let c_before = folder.sidecar("c.jpg");
    let outcome = library.paste_edits(&[b.clone(), c.clone()]);
    assert_eq!(outcome.note.unwrap().text, "Edits Pasted");
    let b_edits = folder.raw("b.jpg").unwrap().at("variants.0.edits").clone();
    assert_eq!(b_edits.get("film").as_str(), Some("kodak_portra_400"));
    assert_eq!(b_edits.at("params.prep.contrast"), &Json::Null, "only the chosen part");
    assert_eq!(folder.raw("c.jpg").unwrap().at("variants.0.rating").as_integer(), Some(3), "the rating stays");
    assert_eq!(library.undo_name(), Some("Paste Edits"));
    library.undo();
    assert_eq!(folder.sidecar("b.jpg"), None);
    assert_eq!(folder.sidecar("c.jpg"), c_before);
    library.redo();
    assert!(library.summary(&b).edited && library.summary(&c).edited);
    library.reset_edits(&[c.clone(), a.clone()]);
    assert!(!library.summary(&c).edited);
    assert_eq!(library.summary(&c).rating, 3);
    assert_eq!(folder.raw("c.jpg").unwrap().at("variants.0.edits"), &Json::Null);
    assert!(!library.open_edited());
    assert_eq!(folder.sidecar("a.jpg"), None);
    assert_eq!(library.state().unwrap().params.at("io.rotate_cw").as_f64(), Some(0.0), "rotation goes too");
}

/// Copied from a photograph without edits, a paste takes its edits away
/// from those it lands on, in the parts chosen, and leaves the others.
#[test]
fn pasting_from_an_unedited_photograph() {
    let folder = Folder::new("unedited", &["a.jpg", "b.jpg", "c.jpg"]);
    let mut library = folder.library();
    let [a, b, c] = ["a.jpg", "b.jpg", "c.jpg"].map(|n| Item::photo(folder.photo(n)));
    library.open(&b);
    let mut state = library.state().unwrap().clone();
    state.film = "kodak_portra_400".into();
    library.edit(state);
    library.open(&c);
    let mut state = with_contrast(library.state().unwrap(), 0.2);
    state.params.set_at("io.rotate_cw", Json::Number(1.0));
    library.edit(state);
    library.open(&a);
    library.copy_edits(&a, EditGroup::standard());
    assert!(!library.copied().unwrap().edited);
    library.paste_edits(&[b.clone(), c.clone()]);
    assert_eq!(folder.sidecar("b.jpg"), None, "its only edit was the film");
    assert!(!library.summary(&b).edited);
    let c_edits = folder.raw("c.jpg").unwrap().at("variants.0.edits").clone();
    assert_eq!(c_edits.at("params.prep.contrast"), &Json::Null, "its Prep went");
    assert_eq!(c_edits.at("params.io.rotate_cw").as_f64(), Some(1.0), "its rotation, not pasted, stays");
}

#[test]
fn duplicates_are_named_and_removed_as_on_the_mac() {
    let folder = Folder::new("duplicates", &["IMG_1.CR3", "IMG_1.JPG", "b.jpg"]);
    let mut library = folder.library();
    let raw = Item::photo(folder.photo("IMG_1.CR3"));
    assert_eq!(library.items().len(), 2, "the camera JPEG goes with its RAW");
    assert_eq!(library.companion(&raw.photo), Some(folder.photo("IMG_1.JPG").as_path()));
    library.set_rating(&[raw.clone()], 2);
    let made = library.duplicate(&[raw.clone()]).select;
    assert_eq!(made.len(), 1);
    assert_eq!(library.name(&made[0]), "IMG_1.CR3 (2)");
    assert_eq!(library.summary(&made[0]).rating, 2, "with its rating");
    let again = library.duplicate(&[raw.clone()]).select;
    assert_eq!(library.name(&again[0]), "IMG_1.CR3 (3)");
    assert_eq!(library.undo_name(), Some("Duplicate"));
    assert_eq!(library.items().len(), 4);
    library.set_rating(&[made[0].clone()], 5);
    assert_eq!(library.summary(&raw).rating, 2, "a duplicate's own");

    let plan = library.delete_plan(&[made[0].clone()]);
    let question = library.delete_question(&plan);
    assert_eq!(question.message, "Remove the duplicate “IMG_1.CR3 (2)”?");
    let before = folder.sidecar("IMG_1.CR3");
    library.delete(&plan);
    assert_eq!(library.name(&again[0]), "IMG_1.CR3 (2)");
    assert_eq!(library.undo_name(), Some("Remove Duplicate"));
    let outcome = library.undo().unwrap();
    assert_eq!(outcome.select, [made[0].clone()]);
    assert_eq!(folder.sidecar("IMG_1.CR3"), before);

    // The photograph alone leaves its sidecar: its first duplicate takes its place.
    let plan = library.delete_plan(&[raw.clone()]);
    assert!(plan.files.is_empty());
    assert_eq!(library.delete_question(&plan).message, "Remove “IMG_1.CR3”?");
    let outcome = library.delete(&plan);
    assert!(outcome.error.is_none());
    assert!(folder.photo("IMG_1.CR3").exists() && folder.photo("IMG_1.JPG").exists());
    assert_eq!(library.items().len(), 3);
    assert_eq!(library.summary(&raw).rating, 5, "the duplicate's own rating");
    assert_eq!(library.name(&again[0]), "IMG_1.CR3 (2)");
    assert_eq!(library.undo_name(), Some("Remove Photograph"));
    library.undo();
    assert_eq!(folder.sidecar("IMG_1.CR3"), before);
    assert_eq!(library.summary(&raw).rating, 2);
    assert_eq!(library.items().len(), 4);

    // With all its duplicates, the photograph goes with its sidecar and camera JPEG.
    let plan = library.delete_plan(&[raw.clone(), made[0].clone(), again[0].clone()]);
    assert_eq!(plan.following, 2);
    let question = plan.question(|i| library.name(i), false, "Trash");
    assert_eq!(question.message, "Move “IMG_1.CR3” to the Trash?");
    assert!(question.information.contains("its camera JPEG") && question.information.contains("with its 2 duplicates"));
    library.delete(&plan);
    assert_eq!(library.items(), [Item::photo(folder.photo("b.jpg"))]);
    assert!(!folder.photo("IMG_1.JPG").exists() && !sidecar_path(&folder.photo("IMG_1.CR3")).exists());
    library.undo();
    assert_eq!(folder.sidecar("IMG_1.CR3"), before);
    assert!(folder.photo("IMG_1.JPG").exists());
    assert_eq!(library.items().len(), 4);
    library.redo();
    assert_eq!(library.items().len(), 1);
}

#[test]
fn another_apps_edits_replace_saved_ones_only() {
    let folder = Folder::new("outside", &["a.jpg"]);
    let mut library = folder.library();
    let a = Item::photo(folder.photo("a.jpg"));
    library.open(&a);
    library.edit(with_contrast(library.state().unwrap(), 0.1));
    library.save().unwrap();
    let mut raw = folder.raw("a.jpg").unwrap();
    raw.set_at("variants.0.edits.params.prep.contrast", Json::Number(0.7));
    raw.set_at("variants.0.edits.params.prep.shadows", Json::Number(0.2));
    // A different size, whatever the clock's resolution.
    sidecar::write_raw(&folder.photo("a.jpg"), Some(&raw)).unwrap();
    let (_, outcome) = library.refresh(false);
    assert!(outcome.open_changed);
    assert_eq!(library.state().unwrap().params.at("prep.contrast").as_f64(), Some(0.7));
    // With edits of its own unsaved, the open photograph keeps them, and
    // they are merged with the file when saved.
    library.edit(with_contrast(library.state().unwrap(), 0.4));
    raw.set_at("variants.0.rating", Json::from(3i64));
    sidecar::write_raw(&folder.photo("a.jpg"), Some(&raw)).unwrap();
    let (_, outcome) = library.refresh(false);
    assert!(!outcome.open_changed);
    library.save().unwrap();
    let raw = folder.raw("a.jpg").unwrap();
    assert_eq!(raw.at("variants.0.edits.params.prep.contrast").as_f64(), Some(0.4));
    assert_eq!(raw.at("variants.0.rating").as_integer(), Some(3));
}

#[test]
fn a_newer_or_unreadable_sidecar_is_never_written() {
    let folder = Folder::new("newer", &["a.jpg", "b.jpg"]);
    let newer = std::fs::read(root().join("docs/sidecar-fixtures/newer-schema.negs")).unwrap();
    std::fs::write(sidecar_path(&folder.photo("a.jpg")), &newer).unwrap();
    std::fs::write(sidecar_path(&folder.photo("b.jpg")), b"{ not json").unwrap();
    let mut library = folder.library();
    let a = Item::photo(folder.photo("a.jpg"));
    let b = Item::photo(folder.photo("b.jpg"));
    assert!(library.summary(&a).problem.unwrap().contains("newer version of Negs"));
    assert!(library.summary(&b).problem.is_some());
    let note = library.set_rating(&[a.clone(), b.clone()], 3).note.unwrap();
    assert_eq!(note.detail.as_deref(), Some("Not saved: its .negs file can’t be changed"));
    let opened = library.open(&a);
    assert!(opened.problem.is_some());
    library.edit(with_contrast(library.state().unwrap(), 0.5));
    library.save().unwrap();
    library.reset_edits(&[a.clone(), b.clone()]);
    library.duplicate(&[a.clone()]);
    assert_eq!(std::fs::read(sidecar_path(&folder.photo("a.jpg"))).unwrap(), newer);
    assert_eq!(std::fs::read(sidecar_path(&folder.photo("b.jpg"))).unwrap(), b"{ not json");
}

#[test]
fn a_new_photo_film_follows_into_an_unedited_open_photograph() {
    let folder = Folder::new("follow", &["a.jpg"]);
    let mut library = folder.library();
    library.open(&Item::photo(folder.photo("a.jpg")));
    let mut defaults = library.defaults().clone();
    defaults.new_photo_film = "kodak_portra_400".into();
    assert!(library.set_defaults(defaults).open_changed);
    assert_eq!(library.state().unwrap().film, "kodak_portra_400");
    library.save().unwrap();
    assert_eq!(folder.sidecar("a.jpg"), None, "not an edit");
}

#[test]
fn with_sidecars_off_nothing_is_written() {
    let folder = Folder::new("off", &["a.jpg"]);
    let mut library = folder.library();
    library.set_sidecars(false);
    let a = Item::photo(folder.photo("a.jpg"));
    let note = library.set_rating(&[a.clone()], 2).note.unwrap();
    assert!(note.detail.unwrap().contains("Settings"));
    assert_eq!(library.summary(&a).rating, 2, "kept for the session");
    library.open(&a);
    library.edit(with_contrast(library.state().unwrap(), 0.5));
    library.save().unwrap();
    assert_eq!(library.duplicate(&[a.clone()]).note.unwrap().text, "Not Duplicated");
    assert_eq!(folder.sidecar("a.jpg"), None);
}

/// A batch reads each photograph's stored edits as opening it would, names
/// a film this version lacks instead of replacing it, and stores a match it
/// solved only while the edits are still the ones it was solved for.
#[test]
fn a_batch_reads_stored_edits_and_stores_the_match_it_solved() {
    let folder = Folder::new("batch", &["a.jpg", "b.jpg"]);
    let mut library = folder.library();
    let (a, b) = (Item::photo(folder.photo("a.jpg")), Item::photo(folder.photo("b.jpg")));
    assert_eq!(library.export_edits(&a), None, "no sidecar: it exports as a new photograph");
    library.open(&a);
    let mut state = with_contrast(&library.state().unwrap().clone(), 0.25);
    state.brightness_match = Some(negs_library::BrightnessMatch::default());
    library.edit(state.clone());
    library.save().unwrap();
    library.open(&b);
    let stored = library.export_edits(&a).unwrap();
    assert_eq!(stored.state, state);
    assert!(!stored.match_solved && stored.missing.is_empty());
    assert_eq!(Some(stored.look.as_str()), library.look(&a));

    let mut solved = stored.state.clone();
    solved.brightness_match = Some(negs_library::BrightnessMatch { ev: Some(0.7), highlight_limited: false, solved: true });
    assert!(!library.store_solved_match(&a, "another look", &solved), "edited since: not stored");
    assert!(library.store_solved_match(&a, &stored.look, &solved));
    let again = library.export_edits(&a).unwrap();
    assert!(again.match_solved);
    assert_eq!(again.state.brightness_match.as_ref().and_then(|m| m.ev), Some(0.7));
    assert_eq!(again.state.params.at("prep.contrast").as_f64(), Some(0.25));
    assert_eq!(Some(again.look.as_str()), library.look(&a), "the library shows the new look");
    // The open photograph's own state is saved, never this.
    library.open(&a);
    assert!(!library.store_solved_match(&a, &again.look, &solved));
    library.open(&b);

    // With the catalog known: a film it lacks is named.
    let mut defaults = library.defaults().clone();
    defaults.films.insert(state.film.clone(), false);
    defaults.papers.insert(state.paper.clone());
    library.set_defaults(defaults);
    assert!(library.export_edits(&a).unwrap().missing.is_empty());
    let mut raw = folder.raw("a.jpg").unwrap();
    raw.set_at("variants.0.edits.film", Json::string("no_such_film"));
    sidecar::write_raw(&folder.photo("a.jpg"), Some(&raw)).unwrap();
    let missing = library.export_edits(&a).unwrap();
    assert_eq!(missing.missing, ["the film “no_such_film”"]);
    assert_eq!(missing.state.film, "no_such_film", "not replaced");
}

#[test]
fn fast_lookups_match_full_item_lists_and_unedited_look_tracks_defaults() {
    let folder = Folder::new("fast", &["a.jpg", "b.jpg", "c.jpg"]);
    let mut library = folder.library();
    let (a, b, c) = (Item::photo(folder.photo("a.jpg")), Item::photo(folder.photo("b.jpg")), Item::photo(folder.photo("c.jpg")));
    assert_eq!(library.item_count(), library.items().len());
    assert_eq!(library.unedited_look(), Some(negs_library::thumbnail::unedited_look(&library.unedited_state()).as_str()));

    // Create two duplicates of b so we test duplicate ordering & frame numbers.
    let dup1 = library.duplicate(&[b.clone()]).select.into_iter().next().unwrap();
    let dup2 = library.duplicate(&[b.clone()]).select.into_iter().next().unwrap();
    let items = library.items();
    assert_eq!(library.item_count(), items.len());
    assert_eq!(items.len(), 5);

    // Order keys strictly follow `items()`.
    let keys: Vec<(usize, usize)> = items.iter().map(|i| library.item_order_key(i).unwrap()).collect();
    assert!(keys.windows(2).all(|w| w[0] < w[1]));
    let ghost = Item::photo(folder.photo("missing.jpg"));
    let stale_dup_b = Item::duplicate(folder.photo("b.jpg"), "stale");
    let stale_dup_a = Item::duplicate(folder.photo("a.jpg"), "stale");
    assert_eq!(library.item_order_key(&ghost), None);
    assert_eq!(library.item_order_key(&stale_dup_b), None);

    // Frame numbers match `compare::frame_number(&items, item)` semantics.
    assert_eq!(library.frame_number(&a), "1");
    assert_eq!(library.frame_number(&b), "2");
    assert_eq!(library.frame_number(&dup1), "2b");
    assert_eq!(library.frame_number(&dup2), "2c");
    assert_eq!(library.frame_number(&c), "3");
    assert_eq!(library.frame_number(&stale_dup_b), "2a");
    assert_eq!(library.frame_number(&stale_dup_a), "1");
    assert_eq!(library.frame_number(&ghost), "");

    // `is_shown` matches `shown(current)` with and without an active filter.
    library.set_flag(&[c.clone()], Some(Flag::Pick));
    let mut filter = negs_library::Filter::default();
    filter.toggle_flag(negs_library::FlagFilter::Pick);
    library.set_filter(filter);
    let shown_b = library.shown(Some(&b));
    for item in items.iter().chain([&ghost, &stale_dup_b]) {
        assert_eq!(library.is_shown(item, Some(&b)), shown_b.contains(item), "item {item:?}");
    }

    // Cached `unedited_look` updates when defaults change.
    let before_look = library.unedited_look().map(str::to_string);
    let mut defaults = library.defaults().clone();
    defaults.new_photo_film = "ilford_hp5_plus_400".into();
    library.set_defaults(defaults);
    assert_eq!(library.unedited_look(), Some(negs_library::thumbnail::unedited_look(&library.unedited_state()).as_str()));
    assert_ne!(library.unedited_look(), before_look.as_deref());
}

// MARK: Without a film

/// Settings › New photographs › Film: None.
fn without_film(library: &mut Library) {
    let mut defaults = library.defaults().clone();
    defaults.without_film = true;
    library.set_defaults(defaults);
}

/// `state` with `film` chosen.
fn on_film(state: &EditState, film: &str) -> EditState {
    let mut next = state.clone();
    next.film = film.into();
    next.undeveloped = false;
    next
}

#[test]
fn a_photograph_without_a_film_is_edited_by_choosing_one() {
    let folder = Folder::new("no-film", &["a.jpg", "b.jpg"]);
    let mut library = folder.library();
    let (a, b) = (Item::photo(folder.photo("a.jpg")), Item::photo(folder.photo("b.jpg")));
    without_film(&mut library);
    assert_eq!(library.unedited_look(), None, "nothing to develop");
    let opened = library.open(&a).state;
    assert!(opened.undeveloped);
    library.open(&b);
    assert_eq!(folder.sidecar("a.jpg"), None, "opening saves nothing");
    // The very film that holds the place is an edit like any other.
    let place = library.open(&a).state;
    library.edit(on_film(&place, &place.film));
    assert!(library.open_edited());
    library.save().unwrap();
    assert_eq!(folder.raw("a.jpg").unwrap().at("variants.0.edits.film").as_str(), Some(place.film.as_str()));
    library.open(&b);
    assert!(!library.open(&a).state.undeveloped);
    // Reset: without a film again, and without a sidecar.
    library.reset_edits(&[a.clone()]);
    assert!(library.state().unwrap().undeveloped);
    assert_eq!(folder.sidecar("a.jpg"), None);
}

#[test]
fn taking_the_film_back_removes_the_edits() {
    let folder = Folder::new("no-film-undo", &["a.jpg"]);
    let mut library = folder.library();
    without_film(&mut library);
    let before = library.open(&Item::photo(folder.photo("a.jpg"))).state;
    library.edit(on_film(&before, "kodak_portra_400"));
    library.save().unwrap();
    assert!(folder.sidecar("a.jpg").is_some());
    library.edit(before);
    library.save().unwrap();
    assert_eq!(folder.sidecar("a.jpg"), None);
}

#[test]
fn an_open_photograph_follows_the_film_of_new_ones_to_none_and_back() {
    let folder = Folder::new("no-film-follow", &["a.jpg", "b.jpg"]);
    let mut library = folder.library();
    let (a, b) = (Item::photo(folder.photo("a.jpg")), Item::photo(folder.photo("b.jpg")));
    library.open(&a);
    let with_film = library.defaults().clone();
    without_film(&mut library);
    assert!(library.state().unwrap().undeveloped);
    assert!(!library.open_edited());
    assert!(library.set_defaults(with_film).open_changed);
    assert!(!library.state().unwrap().undeveloped);
    // One with edits keeps its film.
    library.open(&b);
    let edited = with_contrast(library.state().unwrap(), 0.3);
    library.edit(edited.clone());
    without_film(&mut library);
    assert_eq!(library.state(), Some(&edited));
}

#[test]
fn only_a_film_pasted_develops_a_photograph() {
    let folder = Folder::new("no-film-paste", &["a.jpg", "b.jpg", "c.jpg"]);
    let mut library = folder.library();
    let [a, b, c] = ["a.jpg", "b.jpg", "c.jpg"].map(|n| Item::photo(folder.photo(n)));
    without_film(&mut library);
    let state = library.open(&a).state;
    // One without a film has nothing to copy.
    let note = library.copy_edits(&a, EditGroup::standard()).note.unwrap();
    assert_eq!((note.text.as_str(), library.copied().is_some()), ("Edits Not Copied", false));
    library.edit(with_contrast(&on_film(&state, "kodak_portra_400"), 0.4));
    library.copy_edits(&a, BTreeSet::from([EditGroup::Prep]));
    library.open(&b);
    let note = library.paste_edits(&[b.clone(), c.clone()]).note.unwrap();
    assert_eq!(note.detail.as_deref(), Some("Not changed: it has no film yet"));
    assert!(library.state().unwrap().undeveloped);
    assert_eq!((folder.sidecar("b.jpg"), folder.sidecar("c.jpg")), (None, None));
    library.copy_edits(&a, EditGroup::standard());
    library.paste_edits(&[b.clone(), c.clone()]);
    let pasted = library.state().unwrap();
    assert_eq!((pasted.film.as_str(), pasted.undeveloped), ("kodak_portra_400", false));
    assert!(folder.sidecar("b.jpg").is_some() && folder.sidecar("c.jpg").is_some());
}

#[test]
fn a_new_photographs_film_pasted_while_there_is_none_is_an_edit() {
    let folder = Folder::new("no-film-from-new", &["a.jpg", "b.jpg"]);
    let mut library = folder.library();
    let (a, b) = (Item::photo(folder.photo("a.jpg")), Item::photo(folder.photo("b.jpg")));
    library.open(&a);
    library.copy_edits(&a, EditGroup::standard());
    without_film(&mut library);
    library.paste_edits(&[a.clone(), b.clone()]);
    assert!(!library.state().unwrap().undeveloped);
    assert!(folder.sidecar("a.jpg").is_some() && folder.sidecar("b.jpg").is_some());
}

// MARK: Order

#[test]
fn photographs_go_by_date_then_name_and_new_ones_find_their_place() {
    let folder = Folder::new("order", &["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
    let mut library = folder.library();
    let names = |l: &Library| l.files().iter().map(|f| f.name.clone()).collect::<Vec<_>>();
    let dates = |files: Vec<PhotoFile>, of: &[(&str, i64)]| -> Vec<(PhotoFile, i64)> {
        files.into_iter().map(|f| { let t = of.iter().find(|(n, _)| *n == f.name).unwrap().1; (f, t) }).collect()
    };
    assert!(library.undated().is_empty(), "by name no date is needed");
    library.set_order(Order::OldestFirst);
    assert_eq!(library.undated().len(), 4);
    let undated = library.undated();
    // b and c in the same second: by name.
    library.set_taken(dates(undated, &[("a.jpg", 300), ("b.jpg", 200), ("c.jpg", 200), ("d.jpg", 100)]));
    assert_eq!(names(&library), ["d.jpg", "b.jpg", "c.jpg", "a.jpg"]);
    assert!(library.undated().is_empty());

    // What looks a photograph up follows, duplicates beside theirs.
    let b = Item::photo(folder.photo("b.jpg"));
    let duplicate = library.duplicate(&[b.clone()]).select[0].clone();
    assert_eq!(library.items()[1..3], [b.clone(), duplicate]);
    assert_eq!(library.frame_number(&b), "2");
    assert_eq!(library.file(&b).unwrap().name, "b.jpg");

    library.set_order(Order::NewestFirst);
    assert_eq!(names(&library), ["a.jpg", "c.jpg", "b.jpg", "d.jpg"]);

    // A new photograph, and one written again, are asked for; the rest keep
    // their dates over a listing.
    std::fs::write(folder.photo("e.jpg"), b"e").unwrap();
    std::fs::write(folder.photo("a.jpg"), b"longer than before").unwrap();
    library.refresh(false);
    let undated = library.undated();
    assert_eq!(undated.iter().map(|f| f.name.as_str()).collect::<std::collections::BTreeSet<_>>(), ["a.jpg", "e.jpg"].into());
    library.set_taken(dates(undated, &[("a.jpg", 50), ("e.jpg", 250)]));
    assert_eq!(names(&library), ["e.jpg", "c.jpg", "b.jpg", "d.jpg", "a.jpg"]);

    library.set_order(Order::Name);
    assert_eq!(names(&library), ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"]);
    for (order, _) in Order::CHOICES {
        assert_eq!(Order::from_key(order.key()), order);
    }
    assert_eq!(Order::from_key("from a later version"), Order::Name);
}

/// The lens a test photograph was made with, by its name.
fn lens_of(photo: &Path) -> Option<String> {
    let name = photo.file_name()?.to_str()?;
    name.starts_with("old").then(|| "OLD 28".to_string())
}

/// A lens picked by hand is what every other photograph made with the same
/// one starts with, without that being an edit of theirs.
#[test]
fn a_lens_is_remembered_for_the_photographs_made_with_it() {
    use negs_library::{LensNames, RememberedLenses};
    const LENS: &str = "io.lens_correction.lens";
    let folder = Folder::new("lenses", &["new.dng", "old1.dng", "old2.dng"]);
    let [new, old1, old2] = ["new.dng", "old1.dng", "old2.dng"].map(|n| Item::photo(folder.photo(n)));
    let mut library = folder.library();
    let names = Some(LensNames { read: lens_of, known: |p| if p.ends_with("old2.dng") { None } else { Some(lens_of(p)) } });
    let remember = |library: &mut Library, lens: Option<&str>| {
        let by_name = lens.map(|lens| ("OLD 28".to_string(), Json::parse(format!(r#"{{"lens": "{lens}", "vignetting": 120}}"#).as_bytes()).unwrap()));
        let defaults = negs_library::EditDefaults { lenses: RememberedLenses { by_name: by_name.into_iter().collect(), names }, ..library.defaults().clone() };
        assert!(!library.set_defaults(defaults).open_changed);
    };
    remember(&mut library, None);
    let plain = library.unedited_look().unwrap().to_owned();
    assert!([&new, &old1, &old2].iter().all(|i| library.unedited_look_of(&i.photo) == Some(plain.as_str())));

    // Picked on one: an edit there, and what the others start with.
    let mut state = library.open(&old1).state;
    state.params.set_at(LENS, Json::string("Similar 28mm"));
    state.params.set_at("io.lens_correction.vignetting", Json::Number(120.0));
    library.edit(state);
    remember(&mut library, Some("Similar 28mm"));
    library.save().unwrap();
    assert!(folder.sidecar("old1.dng").unwrap().contains("Similar 28mm"));
    let state = library.open(&old2).state;
    assert_eq!((state.params.at(LENS), state.params.at("io.lens_correction.vignetting")), (&Json::string("Similar 28mm"), &Json::Number(120.0)));
    assert_eq!(state.params.at("io.lens_correction.enabled"), &Json::Bool(true));
    assert!(!library.open_edited() && !library.unsaved());
    let state = library.open(&new).state;
    assert_eq!(state.params.at(LENS), library.defaults().params.at(LENS));

    // Each one's thumbnail: a name not read yet leaves it to the camera's picture.
    assert_eq!(library.unedited_look_of(&new.photo), Some(plain.as_str()));
    assert_eq!(library.unedited_look_of(&old2.photo), None);
    let look = library.unedited_look_of(&old1.photo).unwrap().to_owned();
    assert_ne!(look, plain);
    assert_eq!(look, negs_library::thumbnail::unedited_look(&library.unedited_state_of(&old2.photo)));

    // Reset goes back to it; nothing pasted from an unedited one is an edit.
    library.reset_edits(&[old1.clone()]);
    assert!(!folder.sidecar("old1.dng").is_some_and(|s| s.contains("Similar")));
    assert_eq!(library.opening_state(&old1).unwrap().params.at(LENS), &Json::string("Similar 28mm"));

    // Kept for the open one alone, it becomes an edit of its own.
    library.open(&old2);
    remember(&mut library, None);
    library.keep_lens_as_edit();
    library.save().unwrap();
    assert!(folder.sidecar("old2.dng").unwrap().contains("Similar 28mm"));
    assert_eq!(library.opening_state(&old1).unwrap().params.at(LENS), library.defaults().params.at(LENS));
}
