//! The render and brightness lifecycle through the real helper, with the
//! harness (`model::harness`). Each test runs in a process of its own; see
//! there. These record the lifecycle as it is before the held frame (B1) and
//! quick frames (B2) of docs/windows-nov5-port.

use super::harness::{self, Harness, lifecycle_test};
use super::{FrameKind, FrameTag, RenderRequest};
use crate::state;

const GOLD: &str = "kodak_gold_200";
const PORTRA: &str = "kodak_portra_400";

fn settled(revision: u64, generation: u64) -> RenderRequest {
    RenderRequest { kind: FrameKind::Settled, revision, generation, interactive_scale: None }
}

/// The other film of the pair.
fn other(film: &str) -> &'static str {
    if film == GOLD { PORTRA } else { GOLD }
}

/// Fast export reports either GPU completion or the CPU fallback note when no
/// hardware GPU is available (as on headless Linux CI).
fn is_exported(status: &str, name: &str) -> bool {
    status == format!("Exported {name}")
        || status == format!("Exported {name} on the CPU (32-bit): no GPU was available for Fast export")
}

lifecycle_test! {
    /// A film change renders the new revision once, at export size, and
    /// shows it: one settled render, one frame, the preview current. With no
    /// canvas there's no quick frame (B2): `a_film_click_shows_a_quick_frame_
    /// then_the_same_settled_frame` has one at a quarter of the pixels.
    fn a_film_change_renders_once_and_settles() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        crate::host::testing::set_fixed_scale(Some(0.0));
        let photo = h.photo.clone();
        h.open(&photo);
        let m = h.model();
        let (revision, generation) = (m.revision, m.source_generation);
        assert!(m.preview_current && m.image.is_some() && m.render_at_export_size, "{:?}", h.errors);
        assert_eq!(h.renders().last(), Some(&settled(revision, generation)), "the photograph's first render");
        assert!(h.renders().iter().all(|r| r.kind == FrameKind::Settled));
        assert_eq!(h.model().image_size, crate::crop::Size::new(3072.0, 2048.0));

        h.clear_logs();
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        let revision = h.model().revision;
        // The 400 ms activity timer, run now: the badge shows while the
        // render runs (its answer runs only when the harness steps).
        assert!(crate::host::testing::next_timer().is_some());
        assert!(h.fire_timers(std::time::Duration::from_millis(400)) >= 1);
        assert!(h.model().shows_activity && !h.model().preview_current);
        h.idle();
        assert!(!h.model().shows_activity);
        assert_eq!(h.renders(), [settled(revision, generation)]);
        assert_eq!(h.command_names(), ["render"], "nothing else asks the helper");
        let shown = h.model().shown_frame.unwrap();
        assert_eq!((shown.revision, shown.generation, shown.kind), (revision, generation, FrameKind::Settled));
        assert_eq!(h.frames, [shown], "the canvas changes once");
        let m = h.model();
        assert!(m.preview_current && !m.showing_interactive_frame && m.render_at_export_size && m.state.film == film);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// With matching on, a pending match is solved before anything renders
    /// (ticket 39): a decode alone, the solve, then the one render, of the
    /// matched exposure. The canvas goes from the previous frame straight to
    /// the matched one, and the old exposure never renders.
    fn the_match_solves_before_the_render_and_renders_once() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        let opened = h.model().revision;
        h.edit(|m| m.open(&photo));
        let generation = h.model().source_generation;
        // The solve starts before anything renders.
        h.run_until("the solve", |m| m.matching_brightness);
        assert!(h.renders().is_empty() && h.model().held_frame().is_none() && h.model().image.is_none());
        h.idle();
        let m = h.model();
        let ev = m.state.brightness_match.as_ref().and_then(|b| b.ev).expect("matched");
        assert!(!m.brightness_match_pending() && m.preview_current && m.held_frame().is_none(), "{:?} {:?}", m.brightness_match_note(), h.errors);
        assert!(ev.abs() > 1e-9, "the match moved the exposure ({ev})");
        assert!((crate::json::number(m.value(state::PREP_EXPOSURE)) - ev).abs() < 1e-6, "Exposure holds the match");
        let solved = m.revision;
        assert_eq!(solved, opened + 2, "the match is one more edit");
        assert_eq!(m.source_size, (3072, 2048));
        assert_eq!(h.renders(), [settled(solved, generation)]);
        assert_eq!(h.command_names(), ["catalog", "thumbnail", "place_exposure", "render"]);
        let last = h.model().shown_frame.unwrap();
        assert_eq!((last.revision, last.kind), (solved, FrameKind::Settled));
        assert_eq!(h.frames, [last], "only the matched frame is shown");
        eprintln!("opened: matched at {ev:+.3} EV");

        // A film change. Gold 200 and Portra 400 match this photograph at the
        // same exposure, so the solve only marks the match current, and the
        // edit renders once it's back.
        h.clear_logs();
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        let changed = h.model().revision;
        h.run_until("the solve", |m| m.matching_brightness);
        assert!(h.renders().is_empty(), "nothing renders during the solve");
        assert_eq!(h.model().shown_frame, Some(last), "the previous frame stays on screen");
        h.idle();
        let m = h.model();
        let film_ev = m.state.brightness_match.as_ref().and_then(|b| b.ev).unwrap();
        eprintln!("{film}: matched at {film_ev:+.4} EV");
        assert!((film_ev - ev).abs() < 0.05, "under 0.05 EV apart, the match keeps its value");
        assert!(!m.brightness_match_pending() && m.preview_current && m.revision == changed);
        assert_eq!(h.renders(), [settled(changed, generation)]);
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render"]);
        assert_eq!(h.frames.iter().map(|f| (f.revision, f.kind)).collect::<Vec<_>>(), [(changed, FrameKind::Settled)]);

        // Turning off the print exposure's normalisation needs another
        // exposure (camera exposure compensation doesn't: the normalised print
        // takes it back). Only the matched exposure renders.
        h.clear_logs();
        h.edit(|m| m.set("enlarger.normalize_print_exposure", serde_json::json!(false)));
        let compensated = h.model().revision;
        h.run_until("the solve", |m| m.matching_brightness);
        assert!(h.renders().is_empty() && h.model().held_frame().is_none());
        h.idle();
        let m = h.model();
        let new_ev = m.state.brightness_match.as_ref().and_then(|b| b.ev).unwrap();
        eprintln!("print exposure not normalized: matched at {new_ev:+.4} EV");
        assert!((new_ev - film_ev).abs() >= 0.05, "the match moved ({film_ev} to {new_ev})");
        assert!(!m.brightness_match_pending() && m.preview_current && m.held_frame().is_none());
        assert_eq!(m.revision, compensated + 1);
        assert_eq!(h.renders(), [settled(compensated + 1, generation)]);
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render"]);
        assert_eq!(h.frames.iter().map(|f| f.revision).collect::<Vec<_>>(), [compensated + 1], "the canvas changes once");

        // Back to normalised: solved before for this very request, so the
        // match cache answers, with no decode and no solve.
        h.clear_logs();
        h.edit(|m| m.set("enlarger.normalize_print_exposure", serde_json::json!(true)));
        let back = h.model().revision;
        h.idle();
        let m = h.model();
        assert!((matched_ev(m) - film_ev).abs() < 0.05, "the kept solve: {} against {film_ev}", matched_ev(m));
        assert_eq!(m.revision, back + 1);
        assert_eq!(h.command_names(), ["render"], "the match cache answered");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The canvas-scale hook: a drag renders at the fixed scale, and letting
    /// go renders the photograph at export size.
    fn a_drag_renders_at_the_fixed_canvas_scale() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let photo = h.photo.clone();
        h.open(&photo);
        crate::host::testing::set_fixed_scale(Some(0.25));
        h.clear_logs();
        h.edit(|m| m.begin_interaction());
        h.edit(|m| m.set("prep.shadows", serde_json::json!(20)));
        let dragged = h.model().revision;
        h.idle();
        let generation = h.model().source_generation;
        assert_eq!(h.renders(), [RenderRequest { kind: FrameKind::Drag, revision: dragged, generation, interactive_scale: Some(0.25) }]);
        assert!(h.model().showing_interactive_frame && !h.model().preview_current);
        assert_eq!(h.model().shown_frame.map(|f| f.kind), Some(FrameKind::Drag));
        h.edit(|m| m.end_interaction("Change Adjustment"));
        h.idle();
        assert_eq!(h.renders().last(), Some(&settled(dragged, generation)));
        assert_eq!(h.renders().len(), 2);
        let m = h.model();
        assert!(m.preview_current && !m.showing_interactive_frame && m.render_at_export_size);
        assert_eq!(m.undo_title(), Some("Change Adjustment"));
    }
}

lifecycle_test! {
    /// A catalog cache saved by an older helper (fewer films) under the
    /// current helper's key is shown at launch, then replaced by the helper's
    /// own catalog, in the model and in the file. (A cache from another helper
    /// binary has another key and isn't read at all.)
    fn a_stale_catalog_cache_is_replaced_by_the_helpers() {
        let paths = match crate::engine::EnginePaths::locate() {
            Ok(paths) => paths,
            Err(_) => {
                assert!(std::env::var_os("NEGS_REQUIRE_HELPER").is_none(), "NEGS_REQUIRE_HELPER is set and the release helper isn't built");
                return eprintln!("lifecycle harness skipped: build the release helper first");
            }
        };
        // The current catalog, cut to the films from before the Fotufilm port.
        let current = {
            let h = Harness::start(harness::prefs(false)).unwrap();
            h.app.model.catalog.clone()
        };
        let mut stale = current.clone();
        let old: Vec<serde_json::Value> = current["profiles"].as_array().unwrap().iter()
            .filter(|p| p["paper"].as_bool() == Some(true) || (!FOTUFILM.contains(&p["id"].as_str().unwrap()) && p["negs_built"].as_bool() != Some(true)))
            .cloned().collect();
        stale["profiles"] = serde_json::Value::Array(old);
        crate::session::CatalogCache::save(&stale, &paths.helper, &paths.data);
        let film_count = |catalog: &serde_json::Value| catalog["profiles"].as_array().unwrap().iter().filter(|p| p["paper"].as_bool() != Some(true)).count();
        assert_eq!(film_count(&stale), 23);
        assert!(crate::session::CatalogCache::load(&paths.helper, &paths.data).is_some_and(|c| film_count(&c) == 23));

        let mut model = super::Model::new(harness::prefs(false));
        model.launch();
        assert_eq!(model.films().len(), 23, "the cached catalog fills in the stocks at launch");
        model.shutdown();
        let mut h = Harness::start(harness::prefs(false)).unwrap();
        assert_eq!(h.model().films().len(), 75);
        assert_eq!(h.model().papers().len(), 15);
        let saved = crate::session::CatalogCache::load(&paths.helper, &paths.data).unwrap();
        assert_eq!(film_count(&saved), 75, "the helper's catalog replaced the file");
    }
}

/// The 29 films of the Fotufilm port (`9fa749b`).
const FOTUFILM: [&str; 29] = [
    "agfa_agfachrome_100", "agfa_agfachrome_200", "agfa_agfachrome_50", "cinestill_400d", "cinestill_800t",
    "fotufilm_infrared_color", "fujifilm_acros_100_ii", "fujifilm_astia_100f", "fujifilm_eterna_500",
    "fujifilm_eterna_vivid_500", "fujifilm_f64d", "fujifilm_pro_160ns", "fujifilm_reala_100", "fujifilm_reala_500d",
    "fujifilm_superia_200", "fujifilm_velvia_50", "harman_phoenix_200", "ilford_delta_3200", "ilford_fp4_plus",
    "ilford_hp5_plus", "kodak_aerochrome_1443", "kodak_aerocolor_2460", "kodak_kodachrome_200", "kodak_kodachrome_25",
    "kodak_kodacolor_100", "kodak_tmax_100", "lomography_color_100", "lomography_lomochrome_metropolis",
    "lomography_lomochrome_turquoise",
];

lifecycle_test! {
    /// Fotufilm: the helper lists 75 films (52 + the 5 datasheet Eternas + 5 Data Guide negatives + 7 Fujifilm slides + Reala Ace + 2 E-190 Portras + EXR 100T + Agfa Portrait XPS 160 + Konica Minolta Professional 160) and 15 papers (10 + the 4 Eterna-CP prints + Agfa Print CP30); every film lands in
    /// exactly one grid group; the 29 new films are there with their own 35mm
    /// strips (full and half frame), and every film's strip loads.
    fn the_catalog_has_the_fotufilm_films_grouped_with_their_borders() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let m = h.model();
        let (films, papers) = (m.films(), m.papers());
        assert_eq!((films.len(), papers.len()), (75, 15));
        let groups = state::film_groups(&films, &papers);
        let grouped: Vec<&str> = groups.iter().flat_map(|g| g.stocks.iter().map(|s| s.id.as_str())).collect();
        let mut sorted = grouped.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!((grouped.len(), sorted.len()), (75, 75), "each film in exactly one group");
        for g in &groups {
            eprintln!("{}: {}", g.title, g.stocks.len());
        }
        let data = m.paths.as_ref().unwrap().data.clone();
        for id in FOTUFILM {
            assert!(films.iter().any(|f| f.id == id), "{id} is missing from the catalog");
            for format in ["full", "half"] {
                assert!(data.join("borders/35mm").join(format).join(format!("{id}.png")).exists(), "{id} has no {format} strip");
            }
        }
        let generic: Vec<&str> = films.iter().filter(|f| !data.join("borders/35mm/full").join(format!("{}.png", f.id)).exists()).map(|f| f.id.as_str()).collect();
        eprintln!("films on the generic strip: {generic:?}");
        for film in &films {
            for format in [crate::border::FilmFormat::Full, crate::border::FilmFormat::Half] {
                assert!(crate::border::FilmStripTexture::load(&data, &film.id, format).is_some(), "{}", film.id);
            }
        }
    }
}
/// Asks the harness's helper directly and waits for the answer.
fn ask(h: &Harness, command: serde_json::Value) -> serde_json::Value {
    let (sender, receiver) = std::sync::mpsc::channel();
    h.app.model.engine.as_ref().unwrap().request(command, std::time::Duration::from_secs(600), move |result| {
        let _ = sender.send(result);
    });
    receiver.recv().unwrap().unwrap().1
}

lifecycle_test! {
    /// The shared pipeline cache (ticket 29) through the persistent helper:
    /// a film's thumbnail builds the pipeline its main render then reuses;
    /// the main render's last films stay cached through more thumbnails than
    /// the cache holds and through `release_thumbnails`; and turning the
    /// previews off in Settings sends `release_thumbnails` and still renders.
    fn the_pipeline_cache_keeps_the_main_renders_films() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let photo = h.photo.clone();
        h.open(&photo);
        let m = h.model();
        let (state, stocks, generation) = (m.render_state(), m.stocks.clone(), m.source_generation);
        let preview = m.engine.as_ref().unwrap().directory().join("probe.rgba");
        let thumbnail = |h: &Harness, id: &str| {
            let stock = stocks.iter().find(|s| s.id == id).unwrap();
            let mut command = crate::previews::stock_command(&state, stock, &stocks, false, &photo, generation);
            command["preview_path"] = serde_json::json!(h.app.model.engine.as_ref().unwrap().directory().join("probe-thumb.rgba"));
            ask(h, command)
        };
        let render = |h: &Harness, id: &str| {
            let chosen = state::choosing(&state, id, false, false, &stocks);
            let reply = ask(h, serde_json::json!({"command": "render", "input": photo, "source_generation": generation,
                "film": chosen.film, "paper": chosen.paper, "params": chosen.params, "limit_preview": false, "preview_path": preview}));
            (reply["cached_pipeline"].as_bool().unwrap(), reply["pipeline_ms"].as_f64().unwrap(), reply["elapsed_ms"].as_f64().unwrap())
        };
        let x = "kodak_ektar_100";
        let first = thumbnail(&h, x);
        assert_eq!(first["cached_pipeline"], serde_json::json!(false), "{x}'s pipeline is new");
        let (cached, pipeline_ms, _) = render(&h, x);
        assert!(cached, "the main render reuses the thumbnail's pipeline");
        eprintln!("{x}: thumbnail built its pipeline; main render cached, pipeline {pipeline_ms:.1} ms");

        let (a, b) = (GOLD, PORTRA);
        for round in 0..3 {
            for film in [a, b] {
                let (cached, pipeline_ms, elapsed) = render(&h, film);
                eprintln!("A/B round {round}: {film} cached {cached} pipeline {pipeline_ms:.1} ms render {elapsed:.0} ms");
                if round > 0 {
                    assert!(cached, "{film} round {round}");
                }
            }
        }
        // More thumbnails than the cache's 40 entries.
        let others: Vec<String> = stocks.iter().filter(|s| !s.paper && ![a, b, x].contains(&s.id.as_str())).map(|s| s.id.clone()).collect();
        assert!(others.len() > 40);
        for id in &others {
            thumbnail(&h, id);
        }
        for film in [a, b, x] {
            let (cached, pipeline_ms, _) = render(&h, film);
            eprintln!("after {} thumbnails: {film} cached {cached} pipeline {pipeline_ms:.1} ms", others.len());
            assert!(cached, "{film}: one of the main render's last films");
        }
        assert_eq!(ask(&h, serde_json::json!({"command": "release_thumbnails"})), serde_json::json!({}));
        for film in [a, b] {
            let (cached, _, _) = render(&h, film);
            assert!(cached, "{film} stays cached through release_thumbnails");
        }
        // A thumbnail's pipeline that no main render used is gone.
        let evicted = thumbnail(&h, &others[others.len() / 2]);
        assert_eq!(evicted["cached_pipeline"], serde_json::json!(false));

        // Settings › previews off, end to end: thumbnails made, then turned off.
        h.clear_logs();
        h.edit(|m| m.set_previews(true));
        h.edit(|m| m.open_tray(false));
        let started = std::time::Instant::now();
        h.idle();
        let thumbnails = h.command_names().iter().filter(|c| *c == "thumbnail").count();
        eprintln!("{thumbnails} film thumbnails in {:.1} s (debug or release test build, 3072 × 2048 photograph)", started.elapsed().as_secs_f64());
        // Settings › Show Negs-built films is off: their 23 films get no tile.
        assert_eq!(thumbnails, 52);
        h.clear_logs();
        h.edit(|m| m.set_previews(false));
        h.idle();
        assert_eq!(h.command_names(), ["release_thumbnails"]);
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        h.idle();
        assert_eq!(h.command_names(), ["release_thumbnails", "render"]);
        assert!(h.model().preview_current && h.errors.is_empty(), "{:?}", h.errors);
    }
}

// MARK: The held frame (B1)

/// Matched at another exposure than Gold 200, on the test photograph
/// (−0.18 against −0.46 EV) and on the 33 MP ARW (−0.05 against −0.33): a
/// film change between them moves the match. The tests check that it does.
const SUPERIA: &str = "fujifilm_superia_200";

fn matched_ev(m: &super::Model) -> f64 {
    m.state.brightness_match.as_ref().and_then(|b| b.ev).expect("matched")
}

/// Opens `photo` and leaves it on Gold 200, matched, idle and shown.
fn open_matched(h: &mut Harness, photo: &std::path::Path) {
    h.open(photo);
    if h.model().state.film != GOLD {
        h.edit(|m| m.choose_film(GOLD));
        h.idle();
    }
    let m = h.model();
    assert!(m.matches_brightness() && !m.brightness_match_pending() && m.preview_current && m.held_frame().is_none(), "{:?} {:?}", m.brightness_match_note(), h.errors);
    assert!(h.errors.is_empty(), "{:?}", h.errors);
}

/// A copy of the test photograph under another name: another photograph to
/// the model.
fn second_photo(h: &Harness, name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("negs-harness-{name}-{}.png", std::process::id()));
    std::fs::copy(&h.photo, &path).unwrap();
    path
}

/// Waits until the current edit's solve runs (before anything renders for
/// it, ticket 39), and checks that nothing was rendered or held for it.
fn until_solving(h: &mut Harness) {
    let revision = h.model().revision;
    h.run_until("the solve", |m| m.matching_brightness);
    let m = h.model();
    assert!(m.held_frame().is_none() && !m.render_log.iter().any(|r| r.revision == revision), "{:?}", m.render_log);
}

/// Waits until the current edit's frame is held, and returns it.
fn until_held(h: &mut Harness) -> FrameTag {
    h.run_until("the held frame", |m| m.held_frame().is_some_and(|f| f.revision == m.revision));
    h.model().held_frame().unwrap()
}

/// The trace's events as JSON objects.
fn trace_events(path: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path).unwrap().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

lifecycle_test! {
    /// A film change that moves the match: the solve runs first, so the old
    /// exposure never renders (ticket 39). The previous frame and the
    /// activity badge stay up meanwhile; the canvas changes once, to the
    /// matched frame. The trace records solve → render(new) → shown.
    fn a_moved_match_never_shows_the_old_exposure() {
        let trace = std::env::temp_dir().join(format!("negs-held-trace-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&trace);
        // SAFETY: the child process runs this test alone, before any thread
        // reads the environment.
        unsafe { std::env::set_var("NEGS_RENDER_TRACE", &trace) };
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        let (gold_ev, previous) = (matched_ev(h.model()), h.model().shown_frame.unwrap());
        let previous_picture = h.model().image.as_ref().unwrap().id;
        let generation = h.model().source_generation;

        h.clear_logs();
        h.edit(|m| m.choose_film(SUPERIA));
        let edited = h.model().revision;
        until_solving(&mut h);
        let m = h.model();
        assert!(!m.preview_current && m.shown_frame == Some(previous) && m.image.as_ref().unwrap().id == previous_picture, "the previous frame stays");
        // The activity timer, run now: the badge shows while it solves.
        h.fire_timers(std::time::Duration::from_millis(400));
        assert_eq!(h.model().badge(), Some("Updating"));
        h.idle();

        let m = h.model();
        let ev = matched_ev(m);
        eprintln!("{SUPERIA}: matched at {ev:+.3} EV, {GOLD} at {gold_ev:+.3}");
        assert!((ev - gold_ev).abs() >= 0.05, "the film change moves the match ({gold_ev} to {ev})");
        assert_eq!(m.revision, edited + 1, "the matched exposure is one more edit");
        assert!(m.preview_current && !m.brightness_match_pending() && m.held_frame().is_none() && m.badge().is_none());
        assert_eq!(h.renders(), [settled(edited + 1, generation)]);
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render"]);
        let shown = h.model().shown_frame.unwrap();
        assert_eq!((shown.revision, shown.kind), (edited + 1, FrameKind::Settled));
        assert_eq!(h.frames, [shown], "the canvas changes once, to the matched frame");
        assert!(h.errors.is_empty(), "{:?}", h.errors);

        // The trace of the film change, from its edit on.
        drop(h);
        let events = trace_events(&trace);
        let _ = std::fs::remove_file(&trace);
        let from = events.iter().position(|e| e["event"] == "edit" && e["revision"] == edited).expect("the edit is traced");
        let lifecycle: Vec<String> = events[from..]
            .iter()
            .filter(|e| ["edit", "render_request", "render_finished", "match_start", "match_solved", "held_shown", "held_dropped"].contains(&e["event"].as_str().unwrap()))
            .map(|e| {
                let mut line = format!("{} r{}", e["event"].as_str().unwrap(), e["revision"]);
                if e["event"] == "render_finished" {
                    line += if e["held"] == true { " held" } else if e["shown"] == true { " shown" } else { " dropped" };
                }
                if e["event"] == "held_dropped" {
                    line += &format!(" {}", e["why"].as_str().unwrap());
                }
                line
            })
            .collect();
        eprintln!("trace:\n  {}", lifecycle.join("\n  "));
        let (old, new) = (edited, edited + 1);
        assert_eq!(lifecycle, [
            format!("edit r{old}"),
            format!("match_start r{old}"),
            "match_solved rnull".to_owned(),
            format!("edit r{new}"),
            format!("render_request r{new}"),
            format!("render_finished r{new} shown"),
        ]);
    }
}

lifecycle_test! {
    /// A match that leaves the exposure as it is (Gold 200 to Portra 400):
    /// the edit renders once the solve answers, once, and the preview is
    /// current.
    fn an_unchanged_match_renders_once_after_the_solve() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        let (gold_ev, previous) = (matched_ev(h.model()), h.model().shown_frame);
        h.clear_logs();
        h.edit(|m| m.choose_film(PORTRA));
        let edited = h.model().revision;
        until_solving(&mut h);
        assert_eq!(h.model().shown_frame, previous, "the previous frame stays during the solve");
        h.idle();
        let m = h.model();
        assert!((matched_ev(m) - gold_ev).abs() < 0.05);
        assert!(m.preview_current && !m.brightness_match_pending() && m.held_frame().is_none() && m.revision == edited);
        assert!(m.render_at_export_size && m.status.contains("developed in"), "{}", m.status);
        assert_eq!(h.frames.iter().map(|f| (f.revision, f.kind)).collect::<Vec<_>>(), [(edited, FrameKind::Settled)]);
        assert_eq!(h.renders(), [settled(edited, h.app.model.source_generation)]);
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render"]);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// A failed match renders the edit as it is, with its note: for the
    /// photograph (a transparent PNG can't be matched) and for the look (one
    /// that would need more than ±3 EV).
    fn a_failed_match_renders_the_edit_with_its_note() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        // For the photograph: the match is refused once the frame is held.
        let transparent = std::env::temp_dir().join(format!("negs-harness-transparent-{}.png", std::process::id()));
        let (w, h_) = (1536u32, 1024u32);
        let pixels: Vec<u8> = (0..w * h_).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            [(x * 255 / w) as u8, (y * 255 / h_) as u8, 128, 200]
        }).collect();
        image::save_buffer(&transparent, &pixels, w, h_, image::ExtendedColorType::Rgba8).unwrap();
        h.edit(|m| m.open(&transparent));
        let generation = h.model().source_generation;
        until_solving(&mut h);
        assert!(h.model().shown_frame.is_none() && h.model().brightness_match_pending());
        h.idle();
        let _ = std::fs::remove_file(&transparent);
        let m = h.model();
        assert_eq!(m.brightness_match_note().as_deref(), Some("Transparent images can’t be matched."));
        assert!(m.brightness_match_unavailable().is_some() && !m.brightness_match_pending());
        assert!(m.preview_current && m.held_frame().is_none());
        assert_eq!(h.frames.iter().map(|f| (f.generation, f.kind)).collect::<Vec<_>>(), [(generation, FrameKind::Settled)], "the edit renders");
        assert_eq!(h.renders().iter().filter(|r| r.generation == generation).count(), 1);
        assert!(h.errors.is_empty(), "a refused match is a note: {:?}", h.errors);

        // For the look: with the print exposure not normalized, five stops
        // under need more than the match's ±3 EV.
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        h.edit(|m| m.set("enlarger.normalize_print_exposure", serde_json::json!(false)));
        h.idle();
        assert!(!h.model().brightness_match_pending() && h.model().preview_current);
        let previous = h.model().shown_frame;
        h.clear_logs();
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(-5.0)));
        let edited = h.model().revision;
        until_solving(&mut h);
        assert_eq!(h.model().shown_frame, previous);
        h.idle();
        let m = h.model();
        let note = m.brightness_match_note();
        assert_eq!(note.as_deref(), Some("Matching would take more than ±3 EV."));
        assert!(m.brightness_match_unavailable().is_none() && !m.brightness_match_active(), "a failure for this look, not the photograph");
        assert!(m.preview_current && m.held_frame().is_none() && m.revision == edited);
        assert_eq!(h.frames.iter().map(|f| (f.revision, f.kind)).collect::<Vec<_>>(), [(edited, FrameKind::Settled)]);
        assert_eq!(h.renders(), [settled(edited, h.app.model.source_generation)]);
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render"]);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// A panic inside the brightness-match worker thread must not leave
    /// `matching_brightness` stuck true or block the photograph from
    /// developing (issue #62).
    fn panic_in_brightness_solve_still_develops_the_photo() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                super::BRIGHTNESS_SOLVE_PANIC_ONCE.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _reset = Reset;
        super::BRIGHTNESS_SOLVE_PANIC_ONCE.store(true, std::sync::atomic::Ordering::SeqCst);
        h.edit(|m| m.open(&photo));
        h.idle();
        let m = h.model();
        assert!(!m.matching_brightness, "matching_brightness must clear after a worker panic");
        assert!(m.preview_current && m.image.is_some(), "photo must still develop and settle");
        assert!(m.brightness_match_note().is_some(), "a failure note should explain the failed match");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Matching turned off while the solve runs: the exposure stays where it
    /// was, and the edit renders once, at once; the superseded solve's
    /// answer, if it is still asked for, isn't applied. Nothing is held.
    fn turning_the_match_off_mid_solve_leaves_nothing_held() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        let gold_exposure = crate::json::number(h.model().value(state::PREP_EXPOSURE));
        h.clear_logs();
        h.edit(|m| m.choose_film(SUPERIA));
        let edited = h.model().revision;
        until_solving(&mut h);
        // The solve sends its decode from its own thread: wait for it, or
        // on a busy machine the render below goes out first.
        h.run_until("the solve's decode", |m| {
            m.engine.as_ref().is_some_and(|e| e.commands.lock().unwrap().iter().any(|c| c["command"] == "thumbnail"))
        });
        h.edit(|m| m.set_matches_brightness(false));
        assert_eq!(h.model().revision, edited, "turning the match off doesn't change the render");
        assert!(!h.model().brightness_match_pending());
        h.idle();
        let m = h.model();
        assert!(!m.matches_brightness() && m.held_frame().is_none() && m.preview_current);
        assert!((crate::json::number(m.value(state::PREP_EXPOSURE)) - gold_exposure).abs() < 1e-9, "the solve's answer isn't applied");
        assert_eq!(h.frames.iter().map(|f| (f.revision, f.kind)).collect::<Vec<_>>(), [(edited, FrameKind::Settled)]);
        assert_eq!(h.renders(), [settled(edited, h.app.model.source_generation)]);
        let names = h.command_names();
        assert_eq!(names[0], "thumbnail", "{names:?}");
        assert_eq!(names.iter().filter(|c| *c == "render").count(), 1, "{names:?}");
        assert!(names.iter().filter(|c| *c == "place_exposure").count() <= 1, "{names:?}");
        assert_eq!(h.model().undo_title(), Some("Stop Matching Camera Brightness"));
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Edits while the solve runs: film changes in a row, Undo, and opening
    /// another photograph. Only frames of the latest edit and photograph are
    /// shown, once matched.
    fn edits_during_the_solve_never_show_a_stale_frame() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        let (gold_ev, gold_frame) = (matched_ev(h.model()), h.model().shown_frame.unwrap());

        // Two more film changes while the first one's solve runs.
        h.clear_logs();
        h.edit(|m| m.choose_film(SUPERIA));
        until_solving(&mut h);
        h.edit(|m| m.choose_film(PORTRA));
        assert!(h.model().held_frame().is_none());
        h.edit(|m| m.choose_film("harman_phoenix_200"));
        let last = h.model().revision;
        h.idle();
        let m = h.model();
        assert!(m.preview_current && m.held_frame().is_none() && !m.brightness_match_pending());
        assert!(m.revision >= last);
        let shown = m.shown_frame.unwrap();
        assert_eq!(shown.revision, m.revision);
        assert_eq!(h.frames, [shown], "only the latest edit's matched frame shows");
        assert!(h.renders().iter().all(|r| r.revision >= last), "Superia and Portra never rendered: {:?}", h.renders());
        assert!(h.errors.is_empty(), "{:?}", h.errors);

        // Undo while the solve runs: back to a state whose match is solved.
        h.edit(|m| m.choose_film(GOLD));
        h.idle();
        assert!((matched_ev(h.model()) - gold_ev).abs() < 1e-9);
        h.clear_logs();
        // Superia's solve is in the match cache now; it answers as a solve.
        h.edit(|m| m.choose_film(SUPERIA));
        until_solving(&mut h);
        h.edit(|m| m.perform_undo());
        assert!(h.model().held_frame().is_none());
        h.idle();
        let m = h.model();
        assert_eq!(m.state.film, GOLD);
        assert!((matched_ev(m) - gold_ev).abs() < 1e-9, "the Superia solve's answer isn't applied to Gold");
        assert!(m.preview_current && m.held_frame().is_none() && !m.brightness_match_pending());
        let shown = m.shown_frame.unwrap();
        assert_eq!(shown.revision, m.revision);
        assert_eq!(h.frames, [shown], "the undone state's frame, and nothing of Superia");
        assert_eq!(h.renders().iter().map(|r| r.revision).collect::<Vec<_>>(), [shown.revision], "Superia never rendered");
        assert_eq!(h.command_names().iter().filter(|c| *c == "render").count(), 1);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        let _ = gold_frame;

        // Opening another photograph while the solve runs.
        let other_photo = second_photo(&h, "held-other");
        h.clear_logs();
        h.edit(|m| m.choose_film(SUPERIA));
        let old_generation = h.model().source_generation;
        until_solving(&mut h);
        h.edit(|m| m.open(&other_photo));
        let generation = h.model().source_generation;
        assert_ne!(generation, old_generation);
        assert!(h.model().held_frame().is_none() && h.model().shown_frame.is_none());
        // Every frame held from here on is the new photograph's.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
        loop {
            if let Some(held) = h.model().held_frame() {
                assert_eq!(held.generation, generation, "a held frame of the previous photograph");
            }
            if !h.step() {
                if h.quiescent() {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "not idle");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        h.idle();
        let _ = std::fs::remove_file(&other_photo);
        let m = h.model();
        assert!(m.preview_current && m.held_frame().is_none() && !m.brightness_match_pending());
        assert!(h.frames.iter().all(|f| f.generation == generation), "nothing of the previous photograph: {:?}", h.frames);
        assert_eq!(h.frames.len(), 1, "{:?}", h.frames);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Closing during a solve: nothing renders or is held, and the previous
    /// frame stays.
    fn closing_during_a_solve_renders_nothing() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        let previous = h.model().shown_frame;
        h.clear_logs();
        h.edit(|m| m.choose_film(SUPERIA));
        until_solving(&mut h);
        h.edit(|m| m.shutdown());
        assert!(!h.model().matching_brightness);
        assert!(h.model().held_frame().is_none() && h.model().shown_frame == previous && h.renders().is_empty());
    }
}

lifecycle_test! {
    /// The one case left for the held frame (ticket 39): matching turned on,
    /// at exposure 0 (no edit), while a settled frame renders. That frame is
    /// held while the solve runs, and only the matched frame shows.
    fn matching_turned_on_during_a_render_holds_its_frame_for_the_solve() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        crate::host::testing::set_fixed_scale(Some(0.0));
        let photo = h.photo.clone();
        h.open(&photo);
        let previous = h.model().shown_frame;
        h.clear_logs();
        h.edit(|m| m.choose_film(SUPERIA));
        let edited = h.model().revision;
        h.run_until("the render", |m| m.rendering);
        h.edit(|m| m.set_matches_brightness(true));
        assert_eq!(h.model().revision, edited, "no edit at exposure 0");
        let held = until_held(&mut h);
        assert_eq!((held.revision, held.kind), (edited, FrameKind::Settled));
        assert_eq!(h.model().shown_frame, previous);
        h.idle();
        let m = h.model();
        assert!(m.preview_current && !m.brightness_match_pending() && m.held_frame().is_none());
        let shown = m.shown_frame.unwrap();
        assert!(shown.revision == edited || shown.revision == edited + 1, "{shown:?}");
        assert_eq!(h.frames, [shown], "only the matched frame shows");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

/// The Fast exporter's file for `state` of the open photograph, made apart
/// from the preview, as `check_native_macos.py` checks a saved preview.
fn fast_render(h: &Harness, state: &crate::state::EditState, destination: &std::path::Path, save: super::SaveSettings) -> Vec<u8> {
    let m = &h.app.model;
    let paths = m.paths.clone().unwrap();
    let mut params = state.params.clone();
    crate::json::set(&mut params, "settings.serial_grain", serde_json::Value::Bool(m.prefs.low_memory_export));
    let photo = m.photo_size();
    let request = crate::engine::ExportRequest {
        executable: paths.fast_exporter.clone().expect("the Fast exporter is built"),
        engine: crate::engine::ExportEngine::Fast,
        data: paths.data.clone(),
        scratch: m.engine.as_ref().unwrap().directory().to_path_buf(),
        source: m.source.clone().unwrap(),
        destination: destination.to_path_buf(),
        film: state.film.clone(),
        paper: state.paper.clone(),
        params,
        scan_film: crate::json::boolean(state.value("io.scan_film")),
        repairs: state.repairs.clone(),
        dodge_burn: state.dodge_burn.clone(),
        crop: state.crop.cropped().then_some(state.crop),
        border: state.border.exported(photo.width as u32, photo.height as u32),
        size_arguments: vec![],
        save_arguments: save.arguments(),
    };
    crate::engine::run_export(&request, &crate::engine::ExportHandle::default()).unwrap();
    std::fs::read(destination).unwrap()
}

lifecycle_test! {
    /// Save Preview and Fast Export asked for while the match is solved wait
    /// for the matched frame, also past the 30 s check while the lifecycle is
    /// still getting there, and write it: the same bytes as the Fast
    /// exporter's file of the matched state, not the unmatched state's. The
    /// second (Gold again) is answered by the match cache.
    fn save_and_export_wait_for_the_matched_frame() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        let dir = std::env::temp_dir().join(format!("negs-held-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let save = super::SaveSettings { bit_depth: 16, color_space: 0, jpeg_quality: 95 };

        // Save Preview.
        h.clear_logs();
        h.edit(|m| m.choose_film(SUPERIA));
        let edited = h.model().revision;
        until_solving(&mut h);
        let held_state = h.model().state.clone();
        let saved = dir.join("saved.tif");
        h.edit(|m| m.save_preview(saved.clone(), super::ExportSize::FULL, save));
        assert!(h.model().waiting_output.is_some() && h.model().status == "Matching camera brightness…");
        // The 30 s check fires while the solve and the matched render are
        // still to come: it keeps waiting.
        let patience = super::OUTPUT_PATIENCE;
        h.model().waiting_output.as_mut().unwrap().0 -= patience;
        assert!(h.fire_timers(patience) >= 1);
        assert!(h.model().waiting_output.is_some() && !saved.exists() && h.errors.is_empty(), "{:?}", h.errors);
        h.idle();
        let m = h.model();
        assert!(m.waiting_output.is_none() && m.status == "Saved saved.tif", "{}", m.status);
        assert_eq!(m.revision, edited + 1, "the match moved");
        let matched_state = m.state.clone();
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render", "save"]);
        assert_eq!(h.frames.iter().map(|f| f.revision).collect::<Vec<_>>(), [edited + 1]);
        let saved_bytes = std::fs::read(&saved).unwrap();
        assert_eq!(saved_bytes, fast_render(&h, &matched_state, &dir.join("matched-fast.tif"), save), "the saved preview is the matched state's");
        assert_ne!(saved_bytes, fast_render(&h, &held_state, &dir.join("held-fast.tif"), save), "and not the held frame's");

        // Fast Export: the matched preview at export size is saved.
        h.clear_logs();
        h.edit(|m| m.choose_film(GOLD));
        let edited = h.model().revision;
        until_solving(&mut h);
        let exported = dir.join("exported.tif");
        h.edit(|m| m.export(exported.clone(), crate::engine::ExportEngine::Fast, super::ExportSize::FULL, save));
        assert!(h.model().waiting_output.is_some());
        h.idle();
        let m = h.model();
        assert!(m.waiting_output.is_none() && is_exported(&m.status, "exported.tif"), "{}", m.status);
        assert_eq!(m.revision, edited + 1, "the match moved back");
        let matched_state = m.state.clone();
        assert_eq!(h.command_names(), ["render", "save"], "the kept solve, then exported from the matched preview");
        assert_eq!(
            std::fs::read(&exported).unwrap(),
            fast_render(&h, &matched_state, &dir.join("matched-fast-2.tif"), save),
            "the export is the matched state's"
        );
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// A Save waiting for a match that nothing will finish (the render of
    /// the edit failed) gives up at once and says so, instead of saving
    /// nothing silently after 30 s.
    fn a_waiting_save_gives_up_when_the_render_failed() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        h.clear_logs();
        // A value the helper can't read fails the render; it's a match input,
        // so the match is pending.
        h.edit(|m| m.set("enlarger.y_filter_shift", serde_json::json!("not a number")));
        h.idle();
        assert!(h.model().render_failed && h.model().brightness_match_pending() && h.model().held_frame().is_none());
        // The render's own error is said on the canvas, not in an alert.
        assert!(h.errors.is_empty() && h.model().develop_error.is_some(), "{:?}", h.errors);
        let saved = std::env::temp_dir().join(format!("negs-held-failed-{}.tif", std::process::id()));
        h.edit(|m| m.save_preview(saved.clone(), super::ExportSize::FULL, super::SaveSettings { bit_depth: 8, color_space: 0, jpeg_quality: 95 }));
        assert!(h.model().waiting_output.is_none() && !saved.exists());
        assert_eq!(h.errors.last().map(String::as_str), Some("Couldn’t save: the preview didn’t develop, so the camera brightness couldn’t be matched."));
    }
}

lifecycle_test! {
    /// A drag with the match on: drag frames show live, as before (a solve
    /// would freeze the slider), and the solve waits for the release. The
    /// release then solves before it renders, like any other edit.
    fn a_drag_with_the_match_on_shows_its_frames() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let photo = h.photo.clone();
        open_matched(&mut h, &photo);
        crate::host::testing::set_fixed_scale(Some(0.25));
        h.clear_logs();
        h.edit(|m| m.begin_interaction());
        for shift in [0.1, 0.2, 0.3] {
            // The filter shift is a match input: the match is pending.
            h.edit(|m| m.set("enlarger.y_filter_shift", serde_json::json!(shift)));
            h.idle();
            let m = h.model();
            assert!(m.brightness_match_pending() && !m.matching_brightness && m.held_frame().is_none());
            assert_eq!(m.shown_frame.map(|f| (f.revision, f.kind)), Some((m.revision, FrameKind::Drag)), "the drag frame shows");
        }
        let dragged = h.model().revision;
        assert_eq!(h.frames.len(), 3);
        assert!(h.frames.iter().all(|f| f.kind == FrameKind::Drag));
        assert!(h.command_names().iter().all(|c| c == "render"), "no solve during the drag");
        h.clear_logs();
        h.edit(|m| m.end_interaction("Change Adjustment"));
        until_solving(&mut h);
        h.idle();
        let m = h.model();
        assert!(m.preview_current && !m.showing_interactive_frame && m.held_frame().is_none() && !m.brightness_match_pending());
        assert_eq!(m.undo_title(), Some("Change Adjustment"));
        let (generation, revision) = (m.source_generation, m.revision);
        assert!(revision == dragged || revision == dragged + 1, "an unchanged or a moved match");
        assert_eq!(h.renders(), [settled(revision, generation)]);
        assert_eq!(h.frames.iter().map(|f| (f.revision, f.kind)).collect::<Vec<_>>(), [(revision, FrameKind::Settled)], "only the matched frame shows");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}


/// Matched far from Gold 200 on the test photograph (−0.07 against −0.46 EV).
const PHOENIX: &str = "harman_phoenix_200";

/// How the blocked solve is let go: a slider pressed and released without
/// a change, or Crop entered and cancelled.
#[derive(Clone, Copy)]
enum Blocker {
    Slider,
    Crop,
}

/// Review S1 (scenario L1): a film change during a solve for an earlier
/// edit; the solve comes back stale while `blocker` keeps the next one from
/// starting. Nothing renders (the exposure is the old one) and a Save waits,
/// until the blocker lets go: then the solve runs, only the matched frame
/// shows and the Save writes it.
fn a_stale_solve_waits_for(blocker: Blocker) {
    let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
    let photo = h.photo.clone();
    open_matched(&mut h, &photo);
    let (gold_ev, previous) = (matched_ev(h.model()), h.model().shown_frame.unwrap());
    h.clear_logs();
    // Superia's solve (S1) starts with its edit.
    h.edit(|m| m.choose_film(SUPERIA));
    until_solving(&mut h);
    // Phoenix during S1: it waits for S1, unrendered.
    h.edit(|m| m.choose_film(PHOENIX));
    let phoenix = h.model().revision;
    assert!(h.model().matching_brightness, "S1 still runs");
    let dir = std::env::temp_dir().join(format!("negs-held-blocked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let saved = dir.join("saved.tif");
    let save = super::SaveSettings { bit_depth: 16, color_space: 0, jpeg_quality: 95 };
    h.edit(|m| m.save_preview(saved.clone(), super::ExportSize::FULL, save));
    match blocker {
        Blocker::Slider => h.edit(|m| m.begin_interaction()),
        Blocker::Crop => h.edit(|m| m.begin_crop()),
    }
    // S1 comes back stale; nothing can start S2 yet.
    h.idle();
    let m = h.model();
    assert!(m.held_frame().is_none() && m.render_log.is_empty(), "nothing renders while its match is pending: {:?}", m.render_log);
    assert!(m.brightness_match_pending() && !m.matching_brightness);
    assert_eq!(m.shown_frame, Some(previous), "the old exposure isn't shown");
    assert!(h.frames.is_empty(), "{:?}", h.frames);
    assert!(h.model().waiting_output.is_some() && !saved.exists());
    let solves = h.command_names().iter().filter(|c| *c == "place_exposure").count();
    assert_eq!(solves, 1, "only S1");
    match blocker {
        Blocker::Slider => h.edit(|m| m.end_interaction("Change Adjustment")),
        Blocker::Crop => h.edit(|m| m.end_crop(false)),
    }
    assert!(h.model().matching_brightness, "letting go starts S2");
    h.idle();
    let m = h.model();
    let ev = matched_ev(m);
    assert!((ev - gold_ev).abs() >= 0.05, "Phoenix moves the match ({gold_ev} to {ev})");
    assert_eq!(m.revision, phoenix + 1);
    assert!(m.preview_current && m.held_frame().is_none() && !m.brightness_match_pending());
    assert_eq!(h.frames.iter().map(|f| f.revision).collect::<Vec<_>>(), [phoenix + 1], "only the matched frame shows");
    let generation = h.model().source_generation;
    assert_eq!(h.renders(), [settled(phoenix + 1, generation)]);
    assert_eq!(h.command_names().iter().filter(|c| *c == "place_exposure").count(), 2);
    assert!(h.model().waiting_output.is_none() && h.model().status == "Saved saved.tif", "{}", h.model().status);
    let matched_state = h.model().state.clone();
    assert_eq!(std::fs::read(&saved).unwrap(), fast_render(&h, &matched_state, &dir.join("fast.tif"), save), "the Save wrote the matched frame");
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    let _ = std::fs::remove_dir_all(&dir);
}

lifecycle_test! {
    /// Review S1 with a slider pressed and released without a change
    /// (`end_interaction`'s release, and `release_held`'s pending check).
    fn a_stale_solve_back_while_a_slider_is_pressed_waits_for_the_release() {
        a_stale_solve_waits_for(Blocker::Slider);
    }
}

lifecycle_test! {
    /// Review S1 with Crop entered and cancelled (`end_crop`'s release, and
    /// `release_held`'s pending check).
    fn a_stale_solve_back_while_cropping_waits_for_the_crop_to_end() {
        a_stale_solve_waits_for(Blocker::Crop);
    }
}

// MARK: Quick frames (B2, ticket 28)

/// The canvas in these tests: a quarter of the photograph's pixels per side.
const SCALE: f64 = 0.25;

fn quick(revision: u64, generation: u64) -> RenderRequest {
    RenderRequest { kind: FrameKind::Quick, revision, generation, interactive_scale: Some(SCALE) }
}

fn drag(revision: u64, generation: u64) -> RenderRequest {
    RenderRequest { kind: FrameKind::Drag, revision, generation, interactive_scale: Some(SCALE) }
}

/// Every frame presented since the logs were cleared, as (revision, kind).
fn presented(h: &Harness) -> Vec<(u64, FrameKind)> {
    h.app.model.frame_log.iter().map(|f| (f.revision, f.kind)).collect()
}

/// Opens the test photograph on a canvas at `SCALE`, matched or not, and
/// leaves it settled and idle with the logs cleared. The open itself has no
/// quick frame: there's no frame of the photograph to replace yet.
fn open_quick(h: &mut Harness, matched: bool) {
    crate::host::testing::set_fixed_scale(Some(SCALE));
    let photo = h.photo.clone();
    if matched {
        open_matched(h, &photo);
    } else {
        h.open(&photo);
    }
    let m = h.model();
    assert!(m.preview_current && m.shown_frame.is_some_and(|f| f.kind == FrameKind::Settled));
    assert!(h.errors.is_empty(), "{:?}", h.errors);
    h.clear_logs();
}

/// Waits until the current edit's quick frame is shown, and returns it.
fn until_quick(h: &mut Harness) -> FrameTag {
    h.run_until("the quick frame", |m| m.shown_frame.is_some_and(|f| f.kind == FrameKind::Quick && f.revision == m.revision));
    h.model().shown_frame.unwrap()
}

fn pixels(m: &super::Model) -> Vec<u8> {
    m.image.as_ref().unwrap().with_pixels(|p| p.to_vec()).expect("the frame keeps its pixels")
}

/// The helper's time in the status ("… · developed in 0.25 s …"), in ms.
fn developed_ms(status: &str) -> f64 {
    let after = status.split("developed in ").nth(1).unwrap_or_else(|| panic!("{status}"));
    after.split(" s").next().unwrap().parse::<f64>().unwrap() * 1000.0
}

/// The films of `candidates` in the catalog, other than the current one.
fn films_other_than(m: &super::Model, candidates: &[&'static str]) -> Vec<&'static str> {
    let films = m.films();
    candidates.iter().copied().filter(|id| *id != m.state.film && films.iter().any(|f| f.id == *id)).collect()
}

lifecycle_test! {
    /// The Mac's `testFilmClickShowsAQuickFrameThenTheSameSettledFrame`: a
    /// film click shows a canvas-size frame marked Preview, then at once the
    /// export-size frame, byte-identical to one rendered without the quick
    /// frame. The quick frame isn't the edit's preview: Save waits, the
    /// render id and the export-size flag stay, the preview cache doesn't
    /// keep it, and the photograph's size and preview scale (the canvas's
    /// fit and its 1:1 stop) stay as they were.
    fn a_film_click_shows_a_quick_frame_then_the_same_settled_frame() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        let cache = crate::session::cache_dir().join("rendered-preview.cache");
        h.model().preview_cache.flush();
        assert!(cache.exists(), "the open's settled frame is cached");
        let m = h.model();
        let (generation, render_id, image_size, preview_scale) = (m.source_generation, m.render_id, m.image_size, m.preview_scale);
        let film = other(&m.state.film);
        h.edit(|m| m.choose_film(film));
        let edited = h.model().revision;
        let shown = until_quick(&mut h);
        assert_eq!((shown.revision, shown.generation), (edited, generation));
        let m = h.model();
        let picture = m.image.as_ref().unwrap();
        eprintln!("quick frame {} × {}: {}", picture.width, picture.height, m.status);
        assert!(picture.width < 1000, "a canvas-size frame");
        assert!(!m.preview_current && !m.can_save() && m.showing_interactive_frame);
        assert!(m.status.starts_with("Preview · ") && m.status.contains("developed in"), "{}", m.status);
        assert_eq!((m.render_id, m.render_at_export_size), (render_id, true));
        assert_eq!((m.image_size, m.preview_scale), (image_size, preview_scale));
        assert!(m.pending_render, "the settled render is due at once, with no delay");
        m.preview_cache.flush();
        assert!(!cache.exists(), "the quick frame isn't cached");
        h.idle();
        assert_eq!(h.renders(), [quick(edited, generation), settled(edited, generation)]);
        assert_eq!(presented(&h), [(edited, FrameKind::Quick), (edited, FrameKind::Settled)]);
        assert_eq!(h.command_names(), ["render", "render"]);
        let m = h.model();
        assert!(m.preview_current && !m.showing_interactive_frame && !m.status.starts_with("Preview"), "{}", m.status);
        assert_eq!(m.image.as_ref().unwrap().width, 3072);
        assert!(m.render_id > render_id && m.render_at_export_size);
        m.preview_cache.flush();
        assert!(cache.exists(), "the settled frame is cached");
        let after_quick = pixels(m);

        // The same film again without quick frames (no canvas).
        crate::host::testing::set_fixed_scale(Some(0.0));
        h.edit(|m| m.choose_film(other(film)));
        h.idle();
        h.clear_logs();
        h.edit(|m| m.choose_film(film));
        let direct = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [settled(direct, generation)]);
        assert!(pixels(h.model()) == after_quick, "the settled frame is byte-identical");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The Mac's `testRapidFilmSwitchingDoesNotPileUpRenders`. Films clicked
    /// as soon as the previous quick frame shows: a quick frame each, and one
    /// settled render, of the last. Films clicked while a quick render runs:
    /// that quick frame still shows although its edit is superseded (as with
    /// Ctrl+Z held), the edits in between coalesce, the last one settles.
    fn fast_film_switching_ends_on_the_last_film_settled() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        let generation = h.model().source_generation;
        let films = films_other_than(h.model(), &[PORTRA, "kodak_ektar_100", SUPERIA, "kodak_ultramax_400", GOLD]);
        let films = &films[..4];
        let mut revisions = vec![];
        for film in films {
            h.edit(|m| m.choose_film(film));
            revisions.push(h.model().revision);
            until_quick(&mut h);
        }
        h.idle();
        let last = *revisions.last().unwrap();
        let mut expected: Vec<RenderRequest> = revisions.iter().map(|&r| quick(r, generation)).collect();
        expected.push(settled(last, generation));
        assert_eq!(h.renders(), expected, "a quick frame per film, one settled render");
        let mut frames: Vec<(u64, FrameKind)> = revisions.iter().map(|&r| (r, FrameKind::Quick)).collect();
        frames.push((last, FrameKind::Settled));
        assert_eq!(presented(&h), frames);
        let m = h.model();
        assert!(m.state.film == films[3] && m.preview_current && !m.status.starts_with("Preview"), "{}", m.status);

        h.clear_logs();
        h.edit(|m| m.choose_film(films[0]));
        let first = h.model().revision;
        h.run_until("the quick render", |m| m.rendering);
        h.edit(|m| m.choose_film(films[1]));
        h.edit(|m| m.choose_film(films[2]));
        let last = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [quick(first, generation), quick(last, generation), settled(last, generation)]);
        assert_eq!(
            presented(&h),
            [(first, FrameKind::Quick), (last, FrameKind::Quick), (last, FrameKind::Settled)],
            "the superseded edit's quick frame shows"
        );
        assert!(h.model().state.film == films[2] && h.model().preview_current);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The Mac's `testUndoBeforeTheSettledFrameSettlesTheRestoredFilm`: Undo
    /// while a film's quick frame shows settles the restored film, and the
    /// undone film never renders at export size.
    fn undo_right_after_a_quick_frame_settles_the_restored_film() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        let (film, generation) = (h.model().state.film.clone(), h.model().source_generation);
        h.edit(|m| m.choose_film(other(&film)));
        let edited = h.model().revision;
        until_quick(&mut h);
        h.edit(|m| m.perform_undo());
        assert_eq!(h.model().state.film, film);
        let undone = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [quick(edited, generation), quick(undone, generation), settled(undone, generation)]);
        assert_eq!(presented(&h), [(edited, FrameKind::Quick), (undone, FrameKind::Quick), (undone, FrameKind::Settled)]);
        let m = h.model();
        assert!(m.preview_current && m.state.film == film && m.revision == undone);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The Mac's `testPostOnlyEditsSkipTheQuickFrame`: post adjustments alone
    /// reuse the helper's kept output, in milliseconds, with no quick frame;
    /// also right after a film change settled (its settled render is the
    /// kept output again). The helper answers a reuse with its kept reply,
    /// so its `pipeline_ms` is the kept render's to the last digit; the
    /// trace shows it (times alone vary with the machine's load).
    fn post_only_edits_skip_the_quick_frame() {
        let trace = std::env::temp_dir().join(format!("negs-quick-post-trace-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&trace);
        // SAFETY: the child process runs this test alone, before any thread
        // reads the environment.
        unsafe { std::env::set_var("NEGS_RENDER_TRACE", &trace) };
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        assert!(!h.model().value("post.contrast").is_null());
        let generation = h.model().source_generation;
        h.edit(|m| m.set("post.contrast", serde_json::json!(20)));
        let post = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [settled(post, generation)]);
        let reused_ms = developed_ms(&h.model().status);

        h.clear_logs();
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        let changed = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [quick(changed, generation), settled(changed, generation)]);
        let film_ms = developed_ms(&h.model().status);

        h.clear_logs();
        h.edit(|m| m.set("post.contrast", serde_json::json!(-20)));
        let after_film = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [settled(after_film, generation)], "no quick frame right after a film change");
        let after_film_ms = developed_ms(&h.model().status);
        eprintln!("post-only: {reused_ms:.0} ms; film change settled: {film_ms:.0} ms; post-only after it: {after_film_ms:.0} ms");
        assert!(h.model().preview_current && h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let events = trace_events(&trace);
        let _ = std::fs::remove_file(&trace);
        let settled_replies: Vec<&serde_json::Value> =
            events.iter().filter(|e| e["event"] == "render_reply" && e["kind"] == "settled").map(|e| &e["pipeline_ms"]).collect();
        let [opened, post_only, film_changed, after] = settled_replies[settled_replies.len() - 4..] else { unreachable!() };
        assert!(post_only.is_number() && post_only == opened, "the first post-only edit reused the open's output: {settled_replies:?}");
        assert!(film_changed != opened, "the film change rendered: {settled_replies:?}");
        assert_eq!(after, film_changed, "the post-only edit after the film change reused its output");
    }
}

lifecycle_test! {
    /// The Mac's `testAFailingEditReportsOnceAndStops`: the helper refuses
    /// the edit; its quick frame fails silently, the settled render reports
    /// the error once, and nothing renders again.
    fn a_failing_edit_reports_once_and_stops() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        assert!(!h.model().value("io.upscale_factor").is_null());
        let (previous, generation) = (h.model().shown_frame, h.model().source_generation);
        h.edit(|m| m.set("io.upscale_factor", serde_json::json!(5)));
        let edited = h.model().revision;
        h.idle();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
        while std::time::Instant::now() < deadline {
            h.step();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.idle();
        assert_eq!(h.renders(), [quick(edited, generation), settled(edited, generation)], "no retry");
        // Said once, on the canvas ("couldn't be developed"), not in an alert.
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        let m = h.model();
        eprintln!("error: {:?}", m.develop_error);
        assert!(m.render_failed && !m.preview_current && m.develop_error.is_some());
        assert!(m.shown_frame == previous, "the quick frame failed, silently");
        assert!(presented(&h).is_empty());
    }
}

lifecycle_test! {
    /// The Mac's `testADragRightAfterAQuickFrameSettlesOnRelease`: a slider
    /// grabbed while a quick frame shows renders drag frames, and letting go
    /// renders at export size, with no second quick frame.
    fn a_drag_right_after_a_quick_frame_settles_on_release() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        let generation = h.model().source_generation;
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        let edited = h.model().revision;
        until_quick(&mut h);
        h.edit(|m| m.begin_interaction());
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(0.5)));
        let dragged = h.model().revision;
        h.idle();
        assert!(!h.model().preview_current);
        h.edit(|m| m.end_interaction("Change Adjustment"));
        h.idle();
        assert_eq!(h.renders(), [quick(edited, generation), drag(dragged, generation), settled(dragged, generation)]);
        assert!(h.model().preview_current && h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The Mac's `testADragSettlesWithoutAQuickFrame`: letting go of a
    /// slider renders at export size at once; the drag frames were
    /// canvas-size already.
    fn a_drag_settles_without_a_quick_frame() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        let generation = h.model().source_generation;
        h.edit(|m| m.begin_interaction());
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(0.5)));
        let first = h.model().revision;
        h.idle();
        assert!(h.model().status.starts_with("Preview"), "{}", h.model().status);
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(0.7)));
        let second = h.model().revision;
        h.edit(|m| m.end_interaction("Change Adjustment"));
        h.idle();
        // The second value coalesces into the release's render.
        assert_eq!(h.renders(), [drag(first, generation), settled(second, generation)]);
        assert!(h.model().preview_current && h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The Mac's `testTheMatchRunsBeforeTheSettledRender` (ticket 39): with
    /// the match on, a film change solves first, on a decode alone, before
    /// any frame renders. A match that moves is an edit with a quick frame
    /// of its own, then the one settled render, of the matched exposure; the
    /// old exposure never renders. One that doesn't move renders the edit's
    /// quick frame, then settles. The trace records the order.
    fn the_match_runs_before_the_quick_and_settled_frames() {
        let trace = std::env::temp_dir().join(format!("negs-quick-trace-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&trace);
        // SAFETY: the child process runs this test alone, before any thread
        // reads the environment.
        unsafe { std::env::set_var("NEGS_RENDER_TRACE", &trace) };
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        open_quick(&mut h, true);
        let (gold_ev, previous, generation) = (matched_ev(h.model()), h.model().shown_frame, h.model().source_generation);

        h.edit(|m| m.choose_film(SUPERIA));
        let edited = h.model().revision;
        until_solving(&mut h);
        assert_eq!(h.model().shown_frame, previous);
        h.idle();
        let m = h.model();
        let ev = matched_ev(m);
        assert!((ev - gold_ev).abs() >= 0.05, "the film change moves the match ({gold_ev} to {ev})");
        assert!(m.preview_current && m.held_frame().is_none() && !m.brightness_match_pending() && m.revision == edited + 1);
        let matched = edited + 1;
        assert_eq!(h.renders(), [quick(matched, generation), settled(matched, generation)]);
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render", "render"]);
        assert_eq!(presented(&h), [(matched, FrameKind::Quick), (matched, FrameKind::Settled)], "previous, matched quick, matched settled");
        assert!(h.errors.is_empty(), "{:?}", h.errors);

        // Back to Gold, then Portra 400, which Gold matches within 0.05 EV.
        // (Portra may be the film it opened on, solved then and kept.)
        h.edit(|m| m.choose_film(GOLD));
        h.idle();
        h.clear_logs();
        h.edit(|m| m.choose_film(PORTRA));
        let unchanged = h.model().revision;
        until_solving(&mut h);
        h.idle();
        let m = h.model();
        assert!(m.preview_current && m.held_frame().is_none() && m.revision == unchanged);
        assert_eq!(h.renders(), [quick(unchanged, generation), settled(unchanged, generation)]);
        let names = h.command_names();
        assert!(names == ["thumbnail", "place_exposure", "render", "render"] || names == ["render", "render"], "{names:?}");
        assert_eq!(presented(&h), [(unchanged, FrameKind::Quick), (unchanged, FrameKind::Settled)], "its quick frame, then settled");
        assert!(h.errors.is_empty(), "{:?}", h.errors);

        drop(h);
        let events = trace_events(&trace);
        let _ = std::fs::remove_file(&trace);
        let from = events.iter().position(|e| e["event"] == "edit" && e["revision"] == edited).expect("the edit is traced");
        let to = events.iter().position(|e| e["event"] == "edit" && e["revision"] == matched + 1).expect("the next edit is traced");
        let lifecycle: Vec<String> = events[from..to]
            .iter()
            .filter(|e| ["edit", "render_request", "render_finished", "match_start", "match_solved", "held_shown", "held_dropped"].contains(&e["event"].as_str().unwrap()))
            .map(|e| {
                let mut line = format!("{} r{}", e["event"].as_str().unwrap(), e["revision"]);
                if let Some(kind) = e["kind"].as_str() {
                    line += &format!(" {kind}");
                }
                if let Some(why) = e["why"].as_str() {
                    line += &format!(" {why}");
                }
                if e["event"] == "render_finished" {
                    line += if e["held"] == true { " held" } else if e["shown"] == true { " shown" } else { " dropped" };
                }
                line
            })
            .collect();
        eprintln!("trace:\n  {}", lifecycle.join("\n  "));
        let (old, new) = (edited, matched);
        assert_eq!(lifecycle, [
            format!("edit r{old}"),
            format!("match_start r{old}"),
            "match_solved rnull".to_owned(),
            format!("edit r{new}"),
            format!("render_request r{new} quick"),
            format!("render_finished r{new} quick shown"),
            format!("render_request r{new} settled"),
            format!("render_finished r{new} settled shown"),
        ]);
    }
}

lifecycle_test! {
    /// The Mac's `testTurningTheMatchOffReleasesAHeldFrame`: matching turned
    /// off while the solve runs renders the edit's quick frame once the solve
    /// is back, then settles it.
    fn turning_the_match_off_mid_solve_renders_the_quick_frame_then_settles() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        open_quick(&mut h, true);
        let generation = h.model().source_generation;
        h.edit(|m| m.choose_film(SUPERIA));
        let edited = h.model().revision;
        until_solving(&mut h);
        h.edit(|m| m.set_matches_brightness(false));
        assert_eq!(h.model().revision, edited);
        h.idle();
        let m = h.model();
        assert!(m.preview_current && m.held_frame().is_none() && !m.matches_brightness());
        assert_eq!(h.renders(), [quick(edited, generation), settled(edited, generation)]);
        assert_eq!(presented(&h), [(edited, FrameKind::Quick), (edited, FrameKind::Settled)]);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Matching turned on while a quick frame shows, at exposure 0 (so no
    /// edit): the solve starts from the quick frame, and the settled render
    /// already scheduled waits for it. The match moves the exposure, an edit
    /// with its own quick frame; the old exposure never renders at export
    /// size. (The Mac sends that render.)
    fn turning_the_match_on_during_a_quick_frame_solves_before_settling() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        assert_eq!(crate::json::number(h.model().value(state::PREP_EXPOSURE)), 0.0);
        let generation = h.model().source_generation;
        h.edit(|m| m.choose_film(SUPERIA));
        let edited = h.model().revision;
        until_quick(&mut h);
        assert!(h.model().pending_render, "the settled render is scheduled");
        h.edit(|m| m.set_matches_brightness(true));
        assert_eq!(h.model().revision, edited, "no edit");
        assert!(h.model().matching_brightness, "the solve starts from the quick frame");
        h.idle();
        let m = h.model();
        assert!(m.preview_current && !m.brightness_match_pending() && m.revision == edited + 1, "the match moved the exposure");
        let matched = edited + 1;
        assert_eq!(h.renders(), [quick(edited, generation), quick(matched, generation), settled(matched, generation)]);
        assert_eq!(h.command_names(), ["render", "thumbnail", "place_exposure", "render", "render"]);
        assert_eq!(presented(&h), [(edited, FrameKind::Quick), (matched, FrameKind::Quick), (matched, FrameKind::Settled)]);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}
/// Fast Export into a fresh folder for the S1 tests: (folder, file).
fn export_target(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("negs-quick-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("exported.tif");
    (dir, file)
}

fn export_now(h: &mut Harness, file: &std::path::Path) {
    let save = super::SaveSettings { bit_depth: 8, color_space: 0, jpeg_quality: 95 };
    let file = file.to_path_buf();
    h.edit(|m| m.export(file, crate::engine::ExportEngine::Fast, super::ExportSize::FULL, save));
}

lifecycle_test! {
    /// B2 review S1: Undo while a film change's solve runs. The undone
    /// state's match is solved, and the helper still holds its output (the
    /// solve's decode doesn't replace it), so it renders at once at export
    /// size, shown, not held, whether or not the stale solve is back. A Fast
    /// Export asked for meanwhile finishes.
    fn undo_during_a_solve_settles_the_undone_state() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        open_quick(&mut h, true);
        let generation = h.model().source_generation;
        h.edit(|m| m.choose_film(SUPERIA));
        until_solving(&mut h);
        h.edit(|m| m.perform_undo());
        let undone = h.model().revision;
        h.run_until("the undone frame", |m| m.shown_frame.is_some_and(|f| f.revision == m.revision));
        let m = h.model();
        assert_eq!(m.shown_frame.map(|f| f.kind), Some(FrameKind::Settled), "the kept output: no quick frame");
        assert!(m.held_frame().is_none(), "shown, not held");
        let (dir, file) = export_target("undo-solve");
        export_now(&mut h, &file);
        assert!(h.model().waiting_output.is_some(), "the Export waits");
        h.idle();
        let m = h.model();
        assert!(m.state.film == GOLD && m.revision == undone);
        assert!(m.preview_current && !m.matching_brightness, "the undone state settles");
        assert_eq!(h.renders().last(), Some(&settled(undone, generation)));
        assert!(h.renders().iter().all(|r| r.kind != FrameKind::Settled || r.revision == undone), "{:?}", h.renders());
        let m = h.model();
        assert!(m.waiting_output.is_none() && is_exported(&m.status, "exported.tif") && file.exists(), "{}", m.status);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// B2 review S1: matching turned on during a quick frame of a photograph
    /// that can't be matched (a transparent PNG here, the 60 MP DNG's
    /// refusal in the app). The failure leaves nothing held, so only
    /// `brightness_solved`'s settle settles the quick frame. A Fast Export
    /// asked for meanwhile finishes.
    fn turning_the_match_on_during_a_quick_frame_of_an_unmatchable_photo_settles() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        crate::host::testing::set_fixed_scale(Some(SCALE));
        let transparent = std::env::temp_dir().join(format!("negs-quick-transparent-{}.png", std::process::id()));
        let (w, h_) = (3072u32, 2048u32);
        let pixels: Vec<u8> = (0..w * h_).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            [(x * 255 / w) as u8, (y * 255 / h_) as u8, 128, 200]
        }).collect();
        image::save_buffer(&transparent, &pixels, w, h_, image::ExtendedColorType::Rgba8).unwrap();
        h.open(&transparent);
        h.clear_logs();
        let generation = h.model().source_generation;
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        let edited = h.model().revision;
        until_quick(&mut h);
        assert!(h.model().pending_render, "the settled render is scheduled");
        h.edit(|m| m.set_matches_brightness(true));
        assert_eq!(h.model().revision, edited, "no edit");
        assert!(h.model().matching_brightness, "the solve starts from the quick frame");
        let (dir, file) = export_target("unmatchable");
        export_now(&mut h, &file);
        assert!(h.model().waiting_output.is_some(), "the Export waits");
        h.idle();
        let _ = std::fs::remove_file(&transparent);
        let m = h.model();
        assert_eq!(m.brightness_match_note().as_deref(), Some("Transparent images can’t be matched."));
        assert!(m.preview_current && m.held_frame().is_none(), "the quick frame settles after the failed match");
        assert_eq!(h.renders(), [quick(edited, generation), settled(edited, generation)]);
        let m = h.model();
        assert!(m.waiting_output.is_none() && is_exported(&m.status, "exported.tif") && file.exists(), "{}", m.status);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
/// With the film grid's thumbnails on screen, nothing but the match asks
/// the helper between a quick frame's reply and its settled render: no
/// thumbnail, tone curve or preset check. Every helper command is logged,
/// and the helper answers one at a time, so a command between the two
/// renders in the log went out after the quick reply.
fn nothing_else_runs_between_the_quick_and_settled_frames(matched: bool) {
    let Some(mut h) = Harness::start(harness::prefs(matched)) else { return };
    open_quick(&mut h, matched);
    h.edit(|m| m.set_previews(true));
    h.edit(|m| m.open_tray(false));
    h.idle();
    assert!(h.command_names().iter().any(|c| c == "thumbnail"), "the grid's thumbnails were made");
    h.clear_logs();
    // Portra 400: Gold matches it within 0.05 EV, so the match stays.
    h.edit(|m| m.choose_film(PORTRA));
    let edited = h.model().revision;
    h.idle();
    let generation = h.model().source_generation;
    assert_eq!(h.renders(), [quick(edited, generation), settled(edited, generation)]);
    let names = h.command_names();
    eprintln!("commands: {names:?}");
    let renders: Vec<usize> = names.iter().enumerate().filter(|(_, c)| *c == "render").map(|(i, _)| i).collect();
    let between = &names[renders[0] + 1..renders[1]];
    assert_eq!(between, &[] as &[String], "between the quick and the settled render");
    // With the match, its decode and solve come first (or the match cache).
    assert!(names[..renders[0]].iter().all(|c| c == "tone_curve" || matched && (c == "thumbnail" || c == "place_exposure")), "before the quick render: {names:?}");
    assert!(h.model().preview_current && h.errors.is_empty(), "{:?}", h.errors);
}

lifecycle_test! {
    fn nothing_else_runs_between_the_quick_and_settled_frames_with_the_match_off() {
        nothing_else_runs_between_the_quick_and_settled_frames(false);
    }
}

lifecycle_test! {
    fn nothing_else_runs_between_the_quick_and_settled_frames_with_the_match_on() {
        nothing_else_runs_between_the_quick_and_settled_frames(true);
    }
}

lifecycle_test! {
    /// No quick frame, as before ticket 28: a photograph's first frame, the
    /// launch render under the restored frame from the preview cache, a canvas
    /// past half the photograph's pixels, a photograph under 4.5 MP; and
    /// holding Original renders nothing.
    fn first_frames_small_photos_and_close_zooms_settle_directly() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        crate::host::testing::set_fixed_scale(Some(SCALE));
        let photo = h.photo.clone();
        h.edit(|m| m.open(&photo));
        let opened = h.model().revision;
        h.idle();
        let generation = h.model().source_generation;
        assert_eq!(h.renders(), [settled(opened, generation)], "the first frame");

        // `finish_start`'s render of a restored session (another film than
        // the helper rendered last), with its cached frame on screen.
        h.clear_logs();
        let film = other(&h.model().state.film);
        h.edit(|m| {
            m.state.film = film.to_owned();
            m.showing_cached_preview = true;
            m.changed_with_cache(false);
        });
        let launch = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [settled(launch, generation)], "the launch render");

        crate::host::testing::set_fixed_scale(Some(0.75));
        h.clear_logs();
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        let zoomed = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [settled(zoomed, generation)], "0.56 of the pixels");
        crate::host::testing::set_fixed_scale(Some(SCALE));

        h.clear_logs();
        h.edit(|m| m.hold_original(true));
        h.idle();
        assert!(h.model().original.is_some());
        h.edit(|m| m.hold_original(false));
        h.idle();
        assert!(h.renders().is_empty() && h.command_names().iter().all(|c| c == "original"), "{:?}", h.command_names());

        // 2400 × 1600: 3.8 MP.
        let small = std::env::temp_dir().join(format!("negs-harness-small-{}.png", std::process::id()));
        let (w, h_) = (2400u32, 1600u32);
        let rgb: Vec<u8> = (0..w * h_).flat_map(|i| [((i % w) * 255 / w) as u8, ((i / w) * 255 / h_) as u8, 96]).collect();
        image::save_buffer(&small, &rgb, w, h_, image::ExtendedColorType::Rgb8).unwrap();
        h.open(&small);
        assert_eq!(h.model().image_size, crate::crop::Size::new(2400.0, 1600.0));
        let generation = h.model().source_generation;
        h.clear_logs();
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        let edited = h.model().revision;
        h.idle();
        let _ = std::fs::remove_file(&small);
        assert_eq!(h.renders(), [settled(edited, generation)], "a small photograph");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Border, crop (Original size) and rotation edits render nothing: the
    /// canvas draws them over the developed frame. With Longest side the
    /// crop's extent is part of the render (`EditState::rendered`), and the
    /// whole crop (position and angle too) is part of the request, as on the
    /// Mac: moving or straightening a crop of the same extent renders
    /// nothing; a crop of another extent develops another frame, now with a
    /// quick frame first. Reuse *is* lost after a move or straightening: the
    /// next post-only edit's request has another crop than the kept settled
    /// render's, so it gets a quick frame and a full render, although the
    /// helper, keyed on the resolved working size, would reuse its output.
    /// That is the Mac's behaviour too; keying on the extent only is Noah's
    /// call (B2 review S2).
    fn border_crop_and_rotation_edits_and_the_longest_side_crop() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        let generation = h.model().source_generation;
        h.edit(|m| m.set_border(|b| b.enabled = true, "Border"));
        h.idle();
        assert!(h.renders().is_empty(), "border: {:?}", h.renders());

        let crop = |x: f64, side: f64, angle: f64| (crate::crop::Rect { x, y: 0.05, width: side, height: side }, angle);
        let edit_crop = |h: &mut Harness, (rect, angle): (crate::crop::Rect, f64)| {
            h.clear_logs();
            h.edit(|m| {
                let mut next = m.state.clone();
                next.crop.rect = rect;
                next.crop.angle = angle;
                m.apply(next, "Crop");
            });
            let edited = h.model().revision;
            h.idle();
            (edited, h.renders().to_vec(), developed_ms(&h.model().status))
        };
        let (_, renders, _) = edit_crop(&mut h, crop(0.0, 0.9, 0.0));
        assert!(renders.is_empty(), "crop, Original size: {renders:?}");

        h.clear_logs();
        h.edit(|m| m.rotate());
        h.idle();
        assert!(h.renders().is_empty(), "rotation: {:?}", h.renders());

        h.edit(|m| m.set(state::SIZE_TARGET, serde_json::json!(3072)));
        h.idle();
        assert_eq!(h.model().size_mode(), state::SizeMode::LongestSide);
        let (_, renders, _) = edit_crop(&mut h, crop(0.1, 0.9, 0.0));
        assert!(renders.is_empty(), "a crop moved, Longest side: {renders:?}");
        let (edited, renders, quick_ms) = edit_crop(&mut h, crop(0.1, 0.8, 0.0));
        assert_eq!(renders, [quick(edited, generation), settled(edited, generation)], "a smaller crop, Longest side");
        let (_, renders, _) = edit_crop(&mut h, crop(0.1, 0.8, 2.0));
        assert!(renders.is_empty(), "a crop straightened, Longest side: {renders:?}");
        // The post-only edit after it: no reuse, a quick frame and a full render.
        let post = |h: &mut Harness, contrast: i64| {
            h.clear_logs();
            h.edit(|m| m.set("post.contrast", serde_json::json!(contrast)));
            let edited = h.model().revision;
            h.idle();
            (edited, h.renders().to_vec(), developed_ms(&h.model().status))
        };
        let (edited, renders, straightened_ms) = post(&mut h, 10);
        assert_eq!(renders, [quick(edited, generation), settled(edited, generation)], "post-only after a straightened crop");
        let (edited, renders, reused_ms) = post(&mut h, 20);
        assert_eq!(renders, [settled(edited, generation)], "post-only again: reused");
        let (_, renders, _) = edit_crop(&mut h, crop(0.15, 0.8, 2.0));
        assert!(renders.is_empty(), "a crop moved again: {renders:?}");
        let (edited, renders, panned_ms) = post(&mut h, 30);
        assert_eq!(renders, [quick(edited, generation), settled(edited, generation)], "post-only after a crop pan");
        crate::host::testing::set_fixed_scale(Some(0.0));
        let (_, renders, _) = edit_crop(&mut h, crop(0.1, 0.8, 2.0));
        assert!(renders.is_empty());
        let (edited, renders, direct_post_ms) = post(&mut h, 40);
        assert_eq!(renders, [settled(edited, generation)], "post-only after a crop pan, no canvas: the helper reuses");
        eprintln!(
            "Longest side, post-only: {straightened_ms:.0} ms after straightening and {panned_ms:.0} ms after a pan (quick + full), \
             {reused_ms:.0} ms reused, {direct_post_ms:.0} ms after a pan with no canvas (the helper reuses)"
        );
        let (edited, renders, direct_ms) = edit_crop(&mut h, crop(0.1, 0.9, 0.0));
        assert_eq!(renders, [settled(edited, generation)], "a larger crop, Longest side, no canvas");
        eprintln!("Longest side, a crop of another extent: settled render {quick_ms:.0} ms after a quick frame, {direct_ms:.0} ms without a canvas");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The helper restarted after a settled render (a crash, here a kill):
    /// the new helper keeps no output, so the next post-only edit isn't
    /// taken for a reuse. It gets a quick frame like any other edit; the one
    /// after reuses the new helper's output.
    fn a_restarted_helper_is_not_taken_to_keep_its_output() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        let generation = h.model().source_generation;
        h.edit(|m| m.set("post.contrast", serde_json::json!(10)));
        let first = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [settled(first, generation)], "reused");

        let engine = h.model().engine.clone().unwrap();
        let epoch = engine.helper_epoch();
        engine.kill_helper();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while engine.helper_epoch() == epoch {
            assert!(std::time::Instant::now() < deadline, "the helper didn't exit");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.clear_logs();
        h.edit(|m| m.set("post.contrast", serde_json::json!(20)));
        let restarted = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [quick(restarted, generation), settled(restarted, generation)], "no reuse of a dead helper's output");
        assert_eq!(engine.helper_epoch(), epoch + 1);
        assert!(h.model().preview_current && h.errors.is_empty(), "{:?}", h.errors);

        h.clear_logs();
        h.edit(|m| m.set("post.contrast", serde_json::json!(30)));
        let again = h.model().revision;
        h.idle();
        assert_eq!(h.renders(), [settled(again, generation)], "the new helper's output is reused");
    }
}

lifecycle_test! {
    /// Save Preview and Fast Export asked for while a quick frame shows wait
    /// for its settled frame, then write it: the Fast exporter's bytes of
    /// the same state. With matching off, so only the quick frame waits.
    fn save_and_export_after_a_quick_frame_wait_for_the_settled_frame() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        let dir = std::env::temp_dir().join(format!("negs-quick-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let save = super::SaveSettings { bit_depth: 16, color_space: 0, jpeg_quality: 95 };

        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        until_quick(&mut h);
        let saved = dir.join("saved.tif");
        h.edit(|m| m.save_preview(saved.clone(), super::ExportSize::FULL, save));
        assert!(h.model().waiting_output.is_some() && !saved.exists());
        assert_eq!(h.model().status, "Developing the preview…");
        h.idle();
        let m = h.model();
        assert!(m.waiting_output.is_none() && m.status == "Saved saved.tif", "{}", m.status);
        let state = m.state.clone();
        assert_eq!(h.command_names(), ["render", "render", "save"]);
        assert!(std::fs::read(&saved).unwrap() == fast_render(&h, &state, &dir.join("fast.tif"), save), "the settled frame was saved");

        h.clear_logs();
        h.edit(|m| m.choose_film(other(film)));
        until_quick(&mut h);
        let exported = dir.join("exported.tif");
        h.edit(|m| m.export(exported.clone(), crate::engine::ExportEngine::Fast, super::ExportSize::FULL, save));
        assert!(h.model().waiting_output.is_some());
        h.idle();
        let m = h.model();
        assert!(m.waiting_output.is_none() && is_exported(&m.status, "exported.tif"), "{}", m.status);
        let state = m.state.clone();
        assert_eq!(h.command_names(), ["render", "render", "save"], "the settled preview was saved");
        assert!(std::fs::read(&exported).unwrap() == fast_render(&h, &state, &dir.join("fast-2.tif"), save));
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// The longer wait with the match on: solve, matched quick frame,
    /// settled frame, then the Save, also past the 30 s check (moved clock)
    /// during the solve and at the matched quick frame. The saved bytes are
    /// the matched state's.
    fn a_save_during_a_solve_waits_for_the_matched_settled_frame() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        open_quick(&mut h, true);
        let dir = std::env::temp_dir().join(format!("negs-quick-held-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let save = super::SaveSettings { bit_depth: 16, color_space: 0, jpeg_quality: 95 };
        h.edit(|m| m.choose_film(SUPERIA));
        let edited = h.model().revision;
        until_solving(&mut h);
        let saved = dir.join("saved.tif");
        h.edit(|m| m.save_preview(saved.clone(), super::ExportSize::FULL, save));
        assert_eq!(h.model().status, "Matching camera brightness…");
        let patience = super::OUTPUT_PATIENCE;
        h.model().waiting_output.as_mut().unwrap().0 -= patience;
        assert!(h.fire_timers(patience) >= 1);
        assert!(h.model().waiting_output.is_some() && h.errors.is_empty(), "{:?}", h.errors);
        // At the matched quick frame the Save still waits for its settled frame.
        h.run_until("the matched quick frame", |m| m.shown_frame.is_some_and(|f| f.kind == FrameKind::Quick && f.revision == edited + 1));
        assert!(h.model().waiting_output.is_some());
        h.model().waiting_output.as_mut().unwrap().0 -= patience;
        h.fire_timers(patience);
        assert!(h.model().waiting_output.is_some() && h.errors.is_empty(), "{:?}", h.errors);
        h.idle();
        let m = h.model();
        assert!(m.waiting_output.is_none() && m.status == "Saved saved.tif", "{}", m.status);
        assert_eq!(m.revision, edited + 1);
        let state = m.state.clone();
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render", "render", "save"]);
        assert!(std::fs::read(&saved).unwrap() == fast_render(&h, &state, &dir.join("fast.tif"), save), "the matched settled frame was saved");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// MARK: Film search with the held and quick frames (chunk C)

/// Searches the open film tray for `query` as typing in its field does
/// (`ui::tray`; the headless app has no tray window, so only the model's
/// part runs), then refreshes.
fn search_films(h: &mut Harness, query: &str) {
    h.edit(|m| m.set_tray_query(query));
}

/// Opens the film tray already searching for `query`, as typing the moment
/// it opens would: its first thumbnails are the matches'.
fn open_searching(h: &mut Harness, query: &str) {
    h.edit(|m| m.set_previews(true));
    h.edit(|m| {
        m.open_tray(false);
        m.set_tray_query(query);
    });
}

/// The films the Film grid lists for `query`, in its order.
fn film_matches(m: &super::Model, query: &str) -> Vec<String> {
    let (films, papers) = (m.listed_films(), m.listed_papers());
    state::matching(query, state::film_groups(&films, &papers)).iter().flat_map(|g| g.stocks.iter().map(|s| s.id.clone())).collect()
}

/// The helper commands since the logs were cleared, with the film of each
/// thumbnail.
fn thumbnails_and_renders(h: &Harness) -> Vec<String> {
    h.commands()
        .iter()
        .map(|c| match c["command"].as_str().unwrap() {
            // The brightness match's decode alone.
            "thumbnail" if c["decode_only"] == true => "decode".to_owned(),
            "thumbnail" => format!("thumbnail {}", c["film"].as_str().unwrap()),
            other => other.to_owned(),
        })
        .collect()
}

/// Asserts that every thumbnail went out after the last render (if any),
/// for a film in `matches`, each once, and returns how many there were.
fn thumbnails_after_the_settled_render(h: &Harness, matches: &[String]) -> usize {
    let commands = thumbnails_and_renders(h);
    eprintln!("commands: {commands:?}");
    let last_render = commands.iter().rposition(|c| c == "render").unwrap_or(0);
    let thumbnails: Vec<&str> = commands.iter().filter_map(|c| c.strip_prefix("thumbnail ")).collect();
    assert!(commands[..last_render].iter().all(|c| !c.starts_with("thumbnail ")), "a thumbnail before the settled render: {commands:?}");
    for film in &thumbnails {
        assert!(matches.iter().any(|m| m == film), "{film} isn't a match of the search: {commands:?}");
        assert_eq!(thumbnails.iter().filter(|f| *f == film).count(), 1, "{film} asked for twice");
    }
    thumbnails.len()
}

lifecycle_test! {
    /// Large photo, match on, film tray open and searching: Return in the field
    /// (`Model::tray_submit`) tries the first match. The canvas goes previous →
    /// matched quick → settled. The search is widened while the solve runs, and
    /// the new matches' thumbnails are made only after
    /// the settled frame, at the matched exposure: the solve leaves the helper
    /// free, so this is where `previews_may_render`'s `preview_current`
    /// matters. Keeping the film then is one undo step.
    fn a_searched_film_chosen_with_the_match_on_shows_the_matched_quick_frame_then_settles() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        open_quick(&mut h, true);
        let query = "superia 200";
        open_searching(&mut h, query);
        h.idle();
        let matches = film_matches(h.model(), query);
        assert_eq!(matches.first().map(String::as_str), Some(SUPERIA), "{matches:?}");
        assert_eq!(thumbnails_after_the_settled_render(&h, &matches), matches.len(), "only the matches' thumbnails");
        let (gold_ev, generation) = (matched_ev(h.model()), h.model().source_generation);
        let undo = h.model().undo_title().map(str::to_owned);
        h.clear_logs();

        h.edit(|m| m.tray_submit());
        let edited = h.model().revision;
        assert_eq!(h.model().state.film, SUPERIA);
        assert_eq!(h.model().undo_title().map(str::to_owned), undo, "a try isn't an undo step");
        until_solving(&mut h);
        let wider = "superia";
        search_films(&mut h, wider);
        let superias = film_matches(h.model(), wider);
        assert!(superias.len() > matches.len(), "{superias:?}");
        assert!(h.model().matching_brightness, "the search was typed during the solve");
        h.idle();
        let m = h.model();
        assert!((matched_ev(m) - gold_ev).abs() >= 0.05, "the film change moves the match");
        assert!(m.preview_current && m.held_frame().is_none() && m.revision == edited + 1);
        assert_eq!(m.tray().map(|t| t.query.as_str()), Some(wider));
        let matched = edited + 1;
        assert_eq!(h.renders(), [quick(matched, generation), settled(matched, generation)]);
        assert_eq!(presented(&h), [(matched, FrameKind::Quick), (matched, FrameKind::Settled)], "previous, matched quick, settled");
        // The matched exposure makes every match's thumbnail stale.
        assert_eq!(thumbnails_after_the_settled_render(&h, &superias), superias.len());
        h.edit(|m| m.end_tray(true));
        assert_eq!(h.model().undo_title(), Some("Change Film"));
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The tray opened with a search while a quick frame shows asks for no
    /// thumbnail until the settled frame, and then only for its matches.
    fn searching_while_a_quick_frame_shows_waits_for_the_settled_frame() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        open_searching(&mut h, "portra");
        h.idle();
        let portras = film_matches(h.model(), "portra");
        assert!(portras.len() >= 2, "{portras:?}");
        assert_eq!(thumbnails_after_the_settled_render(&h, &portras), portras.len(), "only the matches' thumbnails");
        h.clear_logs();

        let generation = h.model().source_generation;
        // An edit closes the tray, keeping its stock.
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(0.5)));
        assert!(h.model().tray().is_none());
        let edited = h.model().revision;
        until_quick(&mut h);
        open_searching(&mut h, "gold");
        assert!(!h.model().preview_current);
        h.idle();
        let golds = film_matches(h.model(), "gold");
        assert_eq!(h.renders(), [quick(edited, generation), settled(edited, generation)]);
        assert_eq!(presented(&h), [(edited, FrameKind::Quick), (edited, FrameKind::Settled)]);
        assert_eq!(thumbnails_after_the_settled_render(&h, &golds), golds.len(), "the new exposure's thumbnails of the matches only");
        assert!(h.model().preview_current && h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Starring a match while searching, during the settled render after a
    /// quick frame: the render isn't disturbed, nothing renders again, and the
    /// matches' thumbnails, the starred one included, are made once each after
    /// the settled frame.
    fn starring_a_match_during_the_settled_render_leaves_it_alone() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        open_searching(&mut h, "portra");
        h.idle();
        let portras = film_matches(h.model(), "portra");
        let starred = portras.iter().find(|id| !h.app.model.prefs.is_favorite(id, false)).expect("an unstarred Portra").clone();
        h.clear_logs();

        let generation = h.model().source_generation;
        // An edit closes the tray; it opens again, searching, before the settled render.
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(0.5)));
        open_searching(&mut h, "portra");
        let edited = h.model().revision;
        h.run_until("the settled render", |m| m.rendering && m.render_log.last().is_some_and(|r| r.kind == FrameKind::Settled && r.revision == m.revision));
        h.edit(|m| m.toggle_favorite(&starred, false));
        assert!(h.model().prefs.is_favorite(&starred, false));
        h.idle();
        let m = h.model();
        assert!(m.preview_current && m.revision == edited, "starring isn't an edit");
        assert_eq!(h.renders(), [quick(edited, generation), settled(edited, generation)]);
        assert_eq!(presented(&h), [(edited, FrameKind::Quick), (edited, FrameKind::Settled)]);
        assert_eq!(thumbnails_after_the_settled_render(&h, &portras), portras.len());
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Clearing a search once idle asks for the other films' thumbnails at the
    /// current state: after an edit the tray reopened searching re-made only
    /// the matches, so without the field's `dirty::PREVIEWS` mark the rest
    /// would keep the old exposure until something unrelated refreshed the tray.
    fn clearing_a_search_remakes_the_other_films_thumbnails_at_the_new_state() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        open_quick(&mut h, false);
        open_searching(&mut h, "portra");
        h.idle();
        let portras = film_matches(h.model(), "portra");
        h.clear_logs();
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(0.5)));
        open_searching(&mut h, "portra");
        h.idle();
        assert_eq!(thumbnails_after_the_settled_render(&h, &portras), portras.len(), "the edit re-made the matches only");
        h.clear_logs();

        search_films(&mut h, "");
        h.idle();
        let others: Vec<String> = film_matches(h.model(), "").into_iter().filter(|id| !portras.contains(id)).collect();
        assert_eq!(thumbnails_after_the_settled_render(&h, &others), others.len(), "every other film's thumbnail, once");
        for command in h.commands().iter().filter(|c| c["command"] == "thumbnail") {
            assert_eq!(command["params"]["camera"]["exposure_compensation_ev"], serde_json::json!(0.5), "{}", command["film"]);
        }
        assert!(h.renders().is_empty() && h.errors.is_empty(), "{:?}", h.errors);
    }
}

// MARK: The tray and the sidecar

lifecycle_test! {
    /// Stocks tried in the tray reach the photograph's sidecar only when one
    /// is kept, in one write a second later; Esc leaves an unedited
    /// photograph without a sidecar. The visit is one undo step.
    fn a_tray_visit_reaches_the_sidecar_once_when_kept() {
        use std::time::Duration;
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let folder = std::env::temp_dir().join(format!("negs-harness-tray-sidecar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let photo = folder.join("tray.png");
        std::fs::copy(&h.photo, &photo).unwrap();
        let sidecar = negs_library::sidecar::sidecar_path(&photo);
        h.model().shelf.enabled = true;
        h.open(&photo);
        assert!(h.model().shelf.library.is_some(), "the photograph's folder is the library");
        h.edit(|m| m.set_previews(true));
        let before = h.model().state.film.clone();
        let films: Vec<String> = h.model().films().iter().map(|s| s.id.clone()).filter(|id| *id != before).take(3).collect();
        assert_eq!(films.len(), 3);
        h.edit(|m| m.open_tray(false));
        for film in &films {
            h.edit(|m| m.try_stock(film));
            h.fire_timers(Duration::from_secs(2));
        }
        assert!(!sidecar.exists(), "tried stocks aren't saved");
        h.edit(|m| m.end_tray(false));
        h.fire_timers(Duration::from_secs(2));
        assert_eq!(h.model().state.film, before);
        assert!(!sidecar.exists(), "Esc leaves no sidecar");
        assert!(h.model().undo.undo.is_empty(), "nor an undo step");
        h.edit(|m| m.open_tray(false));
        h.edit(|m| m.try_stock(&films[0]));
        h.edit(|m| m.try_stock(&films[1]));
        h.fire_timers(Duration::from_secs(2));
        assert!(!sidecar.exists(), "still trying");
        h.edit(|m| m.end_tray(true));
        h.fire_timers(Duration::from_secs(2));
        let text = std::fs::read_to_string(&sidecar).expect("kept: the sidecar is written");
        assert!(text.contains(&films[1]) && !text.contains(&films[0]), "{text}");
        let written = std::fs::metadata(&sidecar).unwrap().modified().unwrap();
        h.fire_timers(Duration::from_secs(3));
        assert_eq!(std::fs::metadata(&sidecar).unwrap().modified().unwrap(), written, "written once");
        assert_eq!(h.model().undo.undo.len(), 1, "one undo step for the visit");
        h.edit(|m| m.perform_undo());
        assert_eq!(h.model().state.film, before);
        drop(h);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

lifecycle_test! {
    /// Your negative from the film's menu: read as Portra 400 (the photograph's
    /// film isn't a colour negative), its base found and printed as Auto
    /// prints it as part of the same undo step, so Auto itself changes
    /// nothing after it and puts back a hand's change as a step of its own;
    /// another film prints it as a scene again, and Undo brings the negative
    /// back with its base, without asking again.
    fn your_negative_reads_the_scan_and_undo_brings_it_back() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let photo = h.photo.clone();
        h.open(&photo);
        let slide = h.model().stocks.iter().find(|s| !s.paper && s.positive).map(|s| s.id.clone()).expect("a slide film");
        h.edit(|m| m.choose_film(&slide));
        h.idle();
        let default_base = crate::json::get(&h.model().defaults, "film_render.base").clone();
        h.edit(|m| m.choose_negative());
        h.idle();
        let m = h.model();
        assert!(m.is_negative());
        assert_eq!(m.state.film, crate::negative::DEFAULT_FILM);
        assert_eq!(m.value("io.scan_film"), &serde_json::json!(false));
        assert_eq!(m.undo_title(), Some("Read as Negative"), "the base is part of the step");
        assert!(!crate::negative::same_base(m.value("film_render.base"), &default_base), "the base was found");
        assert!(m.negative_base().is_some() && !m.negative_busy());
        let found = m.state.clone();
        let names = h.command_names();
        assert!(names.iter().any(|c| c == "negative_base") && names.iter().all(|c| c != "negative_meter"), "one request: {names:?}");

        h.edit(|m| m.auto_print_negative());
        h.idle();
        assert!(h.model().state == found, "it's Auto's print already");
        assert_eq!(h.model().undo_title(), Some("Read as Negative"));
        h.edit(|m| m.set("enlarger.m_filter_shift", serde_json::json!(33.0)));
        let by_hand = h.model().state.clone();
        // Lab's Balance Print is Auto on a negative.
        h.edit(|m| m.balance_print());
        h.idle();
        assert_eq!(h.model().undo_title(), Some("Auto Print"));
        assert_eq!(h.model().state, found);
        h.edit(|m| m.perform_undo());
        h.idle();
        assert_eq!(h.model().state, by_hand);
        h.edit(|m| m.perform_undo());
        h.idle();
        assert_eq!(h.model().state, found);

        h.edit(|m| m.choose_film(&slide));
        h.idle();
        assert!(!h.model().is_negative(), "another film prints a scene again");
        h.clear_logs();
        h.edit(|m| m.perform_undo());
        h.idle();
        assert_eq!(h.model().state, found, "Undo brings the negative back as it was");
        assert!(h.command_names().iter().all(|c| c != "negative_base"), "{:?}", h.command_names());
    }
}

lifecycle_test! {
    /// On a negative the enlarger's defaults are Auto's. Resetting one value
    /// puts back that one and leaves the rest, a base set by hand too; a
    /// value set while an answer is on its way keeps the hand's; and a film
    /// or paper left before its answer came gets it when Undo goes back.
    fn a_negatives_hand_set_values_survive_what_auto_answers() {
        const M: &str = "enlarger.m_filter_shift";
        const Y: &str = "enlarger.y_filter_shift";
        const E: &str = "enlarger.print_exposure";
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let photo = h.photo.clone();
        h.open(&photo);
        h.edit(|m| m.choose_negative());
        h.idle();
        let found = h.model().state.clone();

        // One value reset, the others left.
        h.edit(|m| m.set_filter_link(crate::state::FilterLink::Separate));
        for (path, value) in [(M, 21.0), (Y, -17.0), (E, 2.5)] {
            h.edit(|m| m.set(path, serde_json::json!(value)));
        }
        h.clear_logs();
        h.edit(|m| m.reset_value(M));
        h.idle();
        assert_eq!(h.model().value(M), found.value(M), "Auto's magenta");
        assert_eq!([Y, E].map(|p| crate::json::number(h.model().value(p))), [-17.0, 2.5], "the rest as set");
        assert!(h.command_names().iter().all(|c| c != "negative_base"), "the base it has: {:?}", h.command_names());
        h.edit(|m| m.reset_value(Y));
        h.edit(|m| m.reset_value(E));
        h.idle();
        for path in [M, Y] {
            assert_eq!(h.model().value(path), found.value(path), "{path}");
        }
        let exposure = crate::json::number(h.model().value(E));
        assert!((exposure / crate::json::number(found.value(E)) - 1.0).abs() < 1e-3, "{exposure}");
        // Linked, both shifts go back to Auto's, never to no filtration.
        h.edit(|m| m.set_filter_link(crate::state::FilterLink::Together));
        h.edit(|m| m.set_filter_shift(M, 30.0));
        h.edit(|m| m.reset_filter_shift(M));
        h.idle();
        for path in [M, Y] {
            assert_eq!(h.model().value(path), found.value(path), "{path} linked");
        }

        // A value set while the base is being found.
        let read_as: Vec<String> = h.model().stocks.iter().filter(|s| crate::negative::readable(s) && s.id != found.film).map(|s| s.id.clone()).take(2).collect();
        h.edit(|m| m.choose_negative_film(&read_as[0]));
        h.edit(|m| m.set(E, serde_json::json!(1.75)));
        h.idle();
        assert_eq!(crate::json::number(h.model().value(E)), 1.75, "the newer hand wins");
        assert_ne!(h.model().value(M), found.value(M), "the rest is the new film's");
        h.edit(|m| m.perform_undo());
        h.idle();
        let first = h.model().state.clone();
        assert_ne!(crate::json::number(first.value(E)), 1.75);

        // A film and a paper passed through before their answers came.
        h.edit(|m| m.perform_undo());
        h.idle();
        let start = h.model().state.clone();
        h.edit(|m| m.choose_negative_film(&read_as[1]));
        let film_asked = h.model().state.clone();
        h.edit(|m| m.choose_negative_film(&read_as[0]));
        h.idle();
        h.edit(|m| m.perform_undo());
        h.idle();
        assert_eq!(h.model().state.film, read_as[1]);
        assert_ne!(h.model().state, film_asked, "its answer, not the film before's base");
        assert!(!crate::negative::same_base(h.model().value("film_render.base"), start.value("film_render.base")));
        h.edit(|m| m.perform_undo());
        h.idle();
        assert_eq!(h.model().state, start);
        let paper = h.model().stocks.iter().find(|s| s.paper && s.id != start.paper).map(|s| s.id.clone()).expect("another paper");
        h.edit(|m| m.choose_paper(&paper));
        let paper_asked = h.model().state.clone();
        h.edit(|m| m.perform_undo());
        h.idle();
        assert_eq!(h.model().state, start);
        h.edit(|m| m.perform_redo());
        h.idle();
        assert_eq!(h.model().state.paper, paper);
        assert_ne!(h.model().state, paper_asked, "printed for the paper");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The Mac's `adoptEdits` and `surveyNegativeIfNeeded`: a negative
    /// opened again keeps the base saved with it, one set by hand too, never
    /// found again over it; once its preview is in, Prep says where the base
    /// came from, not "Reading the negative as …".
    fn a_negative_opened_again_keeps_its_saved_base() {
        fn nudged(value: &serde_json::Value) -> serde_json::Value {
            let mut value = value.clone();
            fn first(v: &mut serde_json::Value) -> bool {
                match v {
                    serde_json::Value::Number(n) => {
                        *v = serde_json::json!(n.as_f64().unwrap_or(0.0) * 0.9 + 0.01);
                        true
                    }
                    serde_json::Value::Array(items) => items.iter_mut().any(first),
                    serde_json::Value::Object(map) => map.values_mut().any(first),
                    _ => false,
                }
            }
            assert!(first(&mut value), "a number in {value}");
            value
        }
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-reopen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let extension = h.photo.extension().and_then(|e| e.to_str()).unwrap_or("png").to_string();
        let (negative, other) = (dir.join(format!("a.{extension}")), dir.join(format!("b.{extension}")));
        std::fs::copy(&h.photo, &negative).unwrap();
        std::fs::copy(&h.photo, &other).unwrap();
        h.model().shelf.enabled = true;
        h.open(&negative);
        h.idle();
        h.edit(|m| m.choose_negative());
        h.idle();
        let base = nudged(h.model().value("film_render.base"));
        h.edit(|m| m.set("film_render.base", base.clone()));
        h.idle();
        assert_eq!(h.model().negative_sentence(), "Film base as picked or set in Lab.");
        let filtration = ["enlarger.m_filter_shift", "enlarger.y_filter_shift"].map(|p| h.model().value(p).clone());
        h.fire_timers(std::time::Duration::from_secs(3));

        h.open(&other);
        h.idle();
        h.open(&negative);
        h.idle();
        let m = h.model();
        assert!(m.is_negative());
        assert!(crate::negative::same_base(m.value("film_render.base"), &base), "the saved base, not one found again");
        assert_eq!(["enlarger.m_filter_shift", "enlarger.y_filter_shift"].map(|p| m.value(p).clone()), filtration);
        assert_eq!(m.negative_sentence(), "Film base as picked or set in Lab.");
        assert!(m.undo_title().is_none(), "opening is no edit");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Flip (`io.flip`) starts cropping like a turn: Cancel takes it back,
    /// Done keeps it with the crop as one undo step. It never develops again
    /// (the canvas mirrors the preview), and Save Preview mirrors the file
    /// as the exporter does from the same edit, a quarter turn included.
    fn a_flip_mirrors_without_a_develop_and_saves_as_the_exporter() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        crate::host::testing::set_fixed_scale(Some(0.0));
        let photo = h.photo.clone();
        h.open(&photo);
        h.clear_logs();
        h.edit(|m| m.flip());
        assert!(h.model().cropping() && h.model().state.flip());
        h.edit(|m| m.end_crop(false));
        assert!(!h.model().cropping() && !h.model().state.flip(), "Cancel takes the flip back");
        assert!(h.model().undo_title().is_none());
        h.edit(|m| m.begin_crop());
        h.edit(|m| m.rotate());
        h.edit(|m| m.flip());
        let o = h.model().state.orientation();
        assert_eq!((o.turns, o.flip), (3, true), "flipped as shown: the quarter turn conjugated");
        h.edit(|m| m.end_crop(true));
        h.idle();
        assert_eq!(h.model().undo_title(), Some("Crop"));
        assert!(h.command_names().iter().all(|c| c != "render"), "{:?}", h.command_names());
        let dir = std::env::temp_dir().join(format!("negs-flip-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let save = super::SaveSettings { bit_depth: 8, color_space: 0, jpeg_quality: 95 };
        let saved = dir.join("flipped.tif");
        h.edit(|m| m.save_preview(saved.clone(), super::ExportSize::FULL, save));
        h.idle();
        let flipped_state = h.model().state.clone();
        let saved_bytes = std::fs::read(&saved).unwrap();
        assert_eq!(saved_bytes, fast_render(&h, &flipped_state, &dir.join("flipped-fast.tif"), save), "the exporter flips from io.flip");
        let mut unflipped = flipped_state.clone();
        crate::json::set(&mut unflipped.params, state::FLIP, serde_json::Value::Bool(false));
        assert_ne!(saved_bytes, fast_render(&h, &unflipped, &dir.join("unflipped-fast.tif"), save));
        h.edit(|m| m.perform_undo());
        assert!(!h.model().state.flip() && h.model().rotation() == 0);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// MARK: Compare

lifecycle_test! {
    /// The Mac's `develop(_ other:)`: the other photograph develops in
    /// Compare's own helper once the open one has settled, its match solved
    /// first as opening it would, then a full preview `render`. Opening it
    /// afterwards finds that match in the cache and solves nothing.
    fn compare_develops_the_other_as_opening_it_would() {
        use crate::compare::Origin;
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-compare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        small.save(&a).unwrap();
        small.fliph().save(&b).unwrap();
        h.model().shelf.enabled = true;
        h.open(&a);
        h.idle();
        assert!(h.model().shelf.library.is_some());
        let items = h.model().shown_items();
        assert_eq!(items.len(), 2);
        h.clear_logs();
        h.edit(|m| m.compare(items[0].clone(), items[1].clone(), Origin::Photo));
        h.idle();
        let m = h.model();
        assert_eq!(m.compare_commands(), ["thumbnail", "place_exposure", "render"], "decode, solve, develop");
        let other = m.compared_other().expect("developed");
        assert_eq!((other.width, other.height), (480, 320));
        assert!(h.command_names().iter().all(|c| c != "render" && c != "place_exposure"), "the open helper isn't used: {:?}", h.command_names());
        h.edit(|m| m.leave_compare());
        h.clear_logs();
        h.open(&b);
        h.idle();
        assert!(h.command_names().iter().all(|c| c != "place_exposure"), "the match was kept: {:?}", h.command_names());
        assert!(h.model().state.brightness_match.as_ref().is_some_and(|m| m.ev.is_some()));
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// A comparison ends when a photograph outside it opens, or one of its
    /// two is deleted; clicking or stepping within it doesn't end it.
    fn a_comparison_ends_with_its_photographs() {
        use crate::compare::Origin;
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-compare-ends-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        for name in ["a", "b", "c", "d"] {
            small.save(dir.join(format!("{name}.png"))).unwrap();
        }
        h.model().shelf.enabled = true;
        h.open(&dir.join("a.png"));
        h.idle();
        let items = h.model().shown_items();
        assert_eq!(items.len(), 4);
        h.edit(|m| m.compare(items[0].clone(), items[1].clone(), Origin::Grid));
        h.idle();
        h.edit(|m| m.activate_compared(false));
        h.idle();
        assert!(h.model().comparison().is_some() && h.model().library_item().as_ref() == Some(&items[1]));
        h.edit(|m| m.step_compared(1));
        h.idle();
        assert!(h.model().comparison().is_some() && h.model().library_item().as_ref() == Some(&items[2]));
        // Another photograph opened.
        h.edit(|m| m.open_item(items[3].clone()));
        h.idle();
        assert!(h.model().comparison().is_none(), "D isn't in it");
        assert_eq!(h.model().library_item().as_ref(), Some(&items[3]));
        // The one that isn't open deleted, then the open one.
        for gone in [1, 0] {
            h.edit(|m| m.compare(items[gone].clone(), items[3].clone(), Origin::Photo));
            h.idle();
            assert!(h.model().comparison().is_some());
            if gone == 0 {
                h.edit(|m| m.activate_compared(true));
                h.idle();
            }
            h.edit(|m| {
                let (plan, ..) = m.delete_question(&[items[gone].clone()]).expect("a plan");
                m.delete_photos(plan);
            });
            h.idle();
            assert!(!h.model().shown_items().contains(&items[gone]), "deleted: {:?}", h.errors);
            assert!(h.model().comparison().is_none(), "one of the two is gone");
        }
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// Noah's stale pair: A and B compared, then C and D, and one side
    /// showed A until C developed. Each side shows only its own photograph,
    /// from the first moment (its stand-in) to its develop, and the edited
    /// one isn't blank meanwhile, as `openPicture` on the Mac.
    fn a_new_comparison_shows_only_its_own_photographs() {
        use crate::compare::{Origin, Side};
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-compare-pair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A and B landscape, C and D portrait: each picture tells which pair it's of.
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let tall = small.rotate90();
        let paths: Vec<_> = ["a", "b", "c", "d"].iter().map(|n| dir.join(format!("{n}.png"))).collect();
        small.save(&paths[0]).unwrap();
        small.fliph().save(&paths[1]).unwrap();
        tall.save(&paths[2]).unwrap();
        tall.fliph().save(&paths[3]).unwrap();
        h.model().shelf.enabled = true;
        h.open(&paths[0]);
        let items = h.model().shown_items();
        assert_eq!(items.len(), 4);
        h.edit(|m| m.compare(items[0].clone(), items[1].clone(), Origin::Photo));
        h.idle();
        // The view asks for each side's picture as it syncs; the open one's is made then.
        let first = Side::Photo(items[0].clone());
        h.edit(|m| m.compared_side(&first));
        h.idle();
        let a = h.model().compared_side(&first).expect("A developed");
        assert_eq!((a.width, a.height), (480, 320));
        h.edit(|m| m.leave_compare());
        // Whatever each side shows of the new pair is portrait: C or D.
        let check = |m: &mut super::Model, when: &str| {
            for side in [Side::Photo(items[2].clone()), Side::Photo(items[3].clone())] {
                if let Some(shown) = m.compared_side(&side) {
                    assert!(shown.height > shown.width, "{when}: a picture of the first pair ({} × {}) shown for {:?}", shown.width, shown.height, side.item().photo);
                }
            }
        };
        h.edit(|m| m.compare(items[2].clone(), items[3].clone(), Origin::Photo));
        check(h.model(), "at once");
        let mut open_shown = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        loop {
            if !h.step() {
                if h.quiescent() {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "not idle");
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            }
            check(h.model(), "while developing");
            open_shown |= h.model().compared_side(&Side::Photo(items[2].clone())).is_some();
        }
        h.edit(|m| m.compared_side(&Side::Photo(items[2].clone())));
        h.idle();
        check(h.model(), "developed");
        assert!(open_shown, "the edited one showed nothing until developed");
        let m = h.model();
        let c = m.compared_side(&Side::Photo(items[2].clone())).expect("C developed");
        let d = m.compared_side(&Side::Photo(items[3].clone())).expect("D developed");
        assert_eq!(((c.width, c.height), (d.width, d.height)), ((320, 480), (320, 480)));
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// Original ⌄'s Split line and Side by side: the original's side shows
    /// once decoded, also after the decode is on the GPU (whose upload
    /// frees other pictures' pixels; the PC's split line stayed grey), and
    /// it's made once for each crop, not at each refresh; on a split line
    /// it's left of the line. Holding Original says Loading original until
    /// it's in, then no tag, as on the Mac.
    fn compare_with_the_original_shows_it_and_holding_it_ends_the_tag() {
        use crate::compare::{Layout, Side};
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-original-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        small.save(&a).unwrap();
        small.fliph().save(&b).unwrap();
        h.model().shelf.enabled = true;
        h.open(&a);
        h.idle();

        let item = h.model().library_item().unwrap();
        for layout in [Layout::Slider, Layout::SideBySide] {
            h.edit(|m| m.compare_with_original(layout));
            let c = h.model().comparison().cloned().expect("comparing");
            // On a split line the original is left of the line, as on the Mac.
            let original = if layout == Layout::Slider { c.first.clone() } else { c.second.clone() };
            assert!(matches!(original, Side::Original(_)), "{layout:?}");
            assert_eq!(c.edited(), &item);
            assert!(h.model().compare_summary().ends_with(" and Original"), "{}", h.model().compare_summary());
            assert_eq!(h.model().compared_original_loading(), Some("Loading original"), "until its side shows it");
            h.idle();
            // What the canvas's upload leaves of it.
            h.model().original_cache.as_ref().expect("decoded").1.as_if_uploaded();
            assert!(h.edit(|m| m.compared_side(&original)).is_none(), "made off the UI thread");
            h.idle();
            let shown = h.edit(|m| m.compared_side(&original)).expect("the original's side");
            assert_eq!((shown.width, shown.height), (480, 320), "{layout:?}");
            let again = h.edit(|m| m.compared_side(&original)).unwrap();
            assert!(std::sync::Arc::ptr_eq(&shown.rgba, &again.rgba), "the same picture until the crop changes");
            assert_eq!(h.edit(|m| m.badge()), None);
            h.edit(|m| m.leave_compare());
            h.idle();
        }

        // Hold: the decode kept from the comparison shows at once, with no tag.
        h.edit(|m| m.hold_original(true));
        assert!(h.model().original.is_some());
        assert_eq!(h.model().badge(), None, "no running tag over the original");
        h.edit(|m| m.hold_original(false));

        // Another photograph: Loading original until its decode is in.
        h.open(&b);
        h.idle();
        h.edit(|m| m.hold_original(true));
        assert_eq!(h.model().badge(), Some("Loading original"));
        h.idle();
        assert!(h.model().original.is_some());
        assert_eq!(h.model().badge(), None);
        h.edit(|m| m.hold_original(false));
        assert!(h.model().original.is_none() && h.model().badge().is_none());
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// The Mac's `openPicture`: compare opens on the open photograph's
    /// develop at once. Two selected with it the one to edit, its picture
    /// is made ahead; compare shows that, never its stand-in, and shows it
    /// again at once when compared once more.
    fn compare_opens_on_the_develop_made_ahead() {
        use crate::compare::{Origin, Side};
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-compare-ahead-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        small.save(&a).unwrap();
        small.fliph().save(&b).unwrap();
        h.model().shelf.enabled = true;
        h.open(&a);
        let items = h.model().shown_items();
        assert!(!h.model().compare_likely(false), "one selected");
        h.edit(|m| m.shelf.selection.select_all_of(&items));
        assert!(h.model().compare_likely(false), "two selected, the open one edited");
        let (key, job) = h.edit(|m| m.open_job_ahead()).expect("a develop to make it from");
        assert!(h.edit(|m| m.open_job_ahead()).is_none(), "made once");
        let ahead = job().expect("made");
        let id = ahead.id;
        h.edit(|m| m.compared_open_made(key, Some(ahead)));
        let first = Side::Photo(items[0].clone());
        let at_once = h.edit(|m| {
            m.compare(items[0].clone(), items[1].clone(), Origin::Photo);
            m.compared_side(&first)
        });
        let shown = at_once.expect("the develop at once");
        assert_eq!((shown.id, shown.width, shown.height), (id, 480, 320));
        h.edit(|m| m.compared_side(&first));
        h.idle();
        assert_eq!(h.edit(|m| m.compared_side(&first)).map(|s| s.id), Some(id), "no stand-in over it, nothing made again");
        h.edit(|m| m.leave_compare());
        let again = h.edit(|m| {
            m.compare(items[0].clone(), items[1].clone(), Origin::Photo);
            m.compared_side(&first)
        });
        assert_eq!(again.map(|s| s.id), Some(id), "compared again at once");
        h.idle();
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Two copies of the test photograph (the second mirrored) in a folder of
/// their own, compared, both developed and the view's pictures made.
fn compared_pair(h: &mut Harness, name: &str) -> (std::path::PathBuf, [crate::compare::Side; 2]) {
    use crate::compare::{Origin, Side};
    let dir = std::env::temp_dir().join(format!("negs-harness-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.png"), dir.join("b.png"));
    std::fs::copy(&h.photo, &a).unwrap();
    image::open(&h.photo).unwrap().fliph().save(&b).unwrap();
    h.model().shelf.enabled = true;
    h.open(&a);
    let items = h.model().shown_items();
    assert_eq!(items.len(), 2);
    h.edit(|m| m.compare(items[0].clone(), items[1].clone(), Origin::Photo));
    h.idle();
    let sides = [Side::Photo(items[0].clone()), Side::Photo(items[1].clone())];
    synced(h, &sides);
    (dir, sides)
}

/// What the view does at each frame, until nothing more is made.
fn synced(h: &mut Harness, sides: &[crate::compare::Side; 2]) -> [super::compare::Shown; 2] {
    for _ in 0..3 {
        h.edit(|m| sides.each_ref().map(|s| m.compared_side(s)));
        h.idle();
    }
    h.edit(|m| sides.each_ref().map(|s| m.compared_side(s).expect("shown")))
}

lifecycle_test! {
    /// A slider dragged in compare shows its frames on the open photograph's
    /// side before it's let go, laid out at the settled develop's size; the
    /// other side keeps its picture. Letting go shows the settled develop,
    /// which the thumbnail and the preview cache are still made from.
    fn a_drag_in_compare_shows_its_frames_before_release() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let (dir, sides) = compared_pair(&mut h, "compare-drag");
        crate::host::testing::set_fixed_scale(Some(0.25));
        let before = synced(&mut h, &sides);
        assert_eq!((before[0].width, before[0].height, before[0].full), (3072, 2048, (3072, 2048)));

        h.edit(|m| m.begin_interaction());
        let mut last = before[0].clone();
        for shadows in [30, 60] {
            h.edit(|m| m.set("prep.shadows", serde_json::json!(shadows)));
            let dragged = synced(&mut h, &sides);
            assert!(dragged[0].id > last.id && *dragged[0].rgba != *last.rgba, "shadows {shadows}: the drag's frame shows");
            assert_eq!((dragged[0].width, dragged[0].height), (768, 512), "as many pixels as the canvas shows");
            assert_eq!((dragged[0].full, dragged[0].open), (before[0].full, before[0].open), "laid out as before");
            assert_eq!(dragged[1].id, before[1].id, "the other side stays");
            last = dragged[0].clone();
        }
        assert!(h.model().showing_interactive_frame && !h.model().preview_current);
        assert_eq!(h.model().kept.as_ref().map(|k| (k.width, k.height)), Some((3072, 2048)), "thumbnails still come from a settled develop");

        h.edit(|m| m.end_interaction("Change Adjustment"));
        let settled = synced(&mut h, &sides);
        assert!(h.model().preview_current && h.model().compare.live.is_none());
        assert_eq!((settled[0].width, settled[0].height, settled[0].full), (3072, 2048, (3072, 2048)));
        assert!(settled[0].id > last.id);
        assert!(*settled[0].rgba == *h.model().kept.as_ref().unwrap().pixels, "the settled develop's own pixels");
        assert_eq!(synced(&mut h, &sides)[0].id, settled[0].id, "made once");

        // Back where it was: a quick frame, then the first develop again.
        h.clear_logs();
        h.edit(|m| m.perform_undo());
        let undone = synced(&mut h, &sides);
        assert!(h.renders().iter().any(|r| r.kind == FrameKind::Quick), "{:?}", h.renders());
        assert!(*undone[0].rgba == *h.model().kept.as_ref().unwrap().pixels);
        h.edit(|m| m.leave_compare());
        h.idle();
        assert!(h.model().compare.live.is_none());
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// A slider that keeps moving, an edit at every step: pictures keep
    /// coming while it does, none older than the one before it, and the last
    /// is of the last edit. Also with the canvas at 100% or more, where a
    /// drag renders whole frames that are all of an older edit once done.
    fn a_moving_slider_in_compare_never_shows_an_older_frame() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let (dir, sides) = compared_pair(&mut h, "compare-moving");
        for scale in [0.25, 1.0] {
            crate::host::testing::set_fixed_scale(Some(scale));
            let first = synced(&mut h, &sides)[0].clone();
            h.edit(|m| m.begin_interaction());
            let (mut shown, mut pictures, mut value) = (first.id, 0, 0.0f64);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
            while pictures < 4 {
                assert!(std::time::Instant::now() < deadline, "scale {scale}: {pictures} pictures while the slider moved");
                value = if value > 99.0 { 0.0 } else { value + 0.5 };
                h.edit(|m| m.set("prep.shadows", serde_json::json!(value)));
                h.step();
                let now = h.edit(|m| m.compared_side(&sides[0])).expect("never blank");
                assert!(now.id >= shown, "scale {scale}: picture {} after {shown}", now.id);
                assert_eq!(now.full, first.full);
                pictures += (now.id > shown) as u32;
                shown = now.id;
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            assert!(h.model().interacting());
            h.edit(|m| m.end_interaction("Change Adjustment"));
            let settled = synced(&mut h, &sides);
            let m = h.model();
            assert!(m.preview_current && m.kept.as_ref().is_some_and(|k| k.revision == m.revision));
            assert!(settled[0].id > shown && *settled[0].rgba == *m.kept.as_ref().unwrap().pixels, "scale {scale}: the last edit, settled");
        }
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// The other photograph clicked before an edit's develop has settled:
    /// the one left shows its last frame, then is developed again in full.
    fn leaving_a_side_before_it_settles_develops_it_again() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let (dir, sides) = compared_pair(&mut h, "compare-leave-side");
        crate::host::testing::set_fixed_scale(Some(0.25));
        h.edit(|m| m.begin_interaction());
        h.edit(|m| m.set("prep.shadows", serde_json::json!(60)));
        synced(&mut h, &sides);
        // Let go and clicked away within one event: nothing has settled.
        let left = h.edit(|m| {
            m.end_interaction("Change Adjustment");
            m.activate_compared(false);
            m.compared_side(&sides[0]).expect("its last frame")
        });
        assert_eq!((left.width, left.full), (768, (3072, 2048)));
        let settled = synced(&mut h, &sides);
        assert_eq!(h.model().library_item().as_ref(), Some(sides[1].item()));
        assert_eq!((settled[0].width, settled[0].height), (3072, 2048), "developed again, in full");
        // The same pixels as opening it again develops.
        h.edit(|m| m.activate_compared(true));
        synced(&mut h, &sides);
        assert_eq!(h.model().value("prep.shadows"), &serde_json::json!(60));
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// A crop shows on the open photograph's side, dragged and settled, at
    /// either Image Size.
    fn a_cropped_photograph_is_compared_cropped() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let (dir, sides) = compared_pair(&mut h, "compare-cropped");
        crate::host::testing::set_fixed_scale(Some(0.25));
        for target in [None, Some(1500)] {
            if let Some(target) = target {
                h.edit(|m| m.set(state::SIZE_TARGET, serde_json::json!(target)));
            }
            h.edit(|m| {
                m.begin_crop();
                m.crop_session.as_mut().unwrap().choose(crate::crop::CropAspect::Square);
                m.crop_changed();
                m.end_crop(true);
            });
            let settled = synced(&mut h, &sides);
            assert!((settled[0].aspect() - 1.0).abs() < 0.01, "target {target:?}: {:?}", settled[0].full);
            h.edit(|m| m.begin_interaction());
            h.edit(|m| m.set("prep.shadows", serde_json::json!(if target.is_some() { 20 } else { 40 })));
            let dragged = synced(&mut h, &sides);
            assert!(dragged[0].id > settled[0].id && dragged[0].width < settled[0].width, "target {target:?}");
            assert_eq!(dragged[0].full, settled[0].full, "target {target:?}");
            h.edit(|m| m.end_interaction("Change Adjustment"));
            synced(&mut h, &sides);
        }
        // The other side, developed from its sidecar in Compare's own helper.
        h.edit(|m| m.leave_compare());
        h.open(sides[1].item().photo.clone().as_path());
        h.edit(|m| m.compare(sides[0].item().clone(), sides[1].item().clone(), crate::compare::Origin::Photo));
        let pair = synced(&mut h, &sides);
        assert_eq!(h.model().library_item().as_ref(), Some(sides[1].item()));
        assert!(h.model().compare_commands().contains(&"render".to_string()));
        assert!((pair[0].aspect() - 1.0).abs() < 0.01, "the other side: {:?}", pair[0].full);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// MARK: The film side's release (ticket 41)

lifecycle_test! {
    /// The Mac's `FilmCacheReleaseTests`: edits and a photo switch send no
    /// `release_film_cache` (a new decode frees it in the helper); the grid
    /// opening and a memory warning send one each, which the helper answers;
    /// with no helper running nothing is sent, so none is started.
    fn the_grid_and_low_memory_release_the_film_side_but_editing_does_not() {
        use crate::film_cache_release::Reason;
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let photo = h.photo.clone();
        h.open(&photo);
        h.clear_logs();
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        h.idle();
        let other_photo = second_photo(&h, "film-cache");
        h.open(&other_photo);
        let _ = std::fs::remove_file(&other_photo);
        assert!(!h.command_names().iter().any(|c| c == "release_film_cache"), "{:?}", h.command_names());

        h.clear_logs();
        h.edit(|m| m.release_film_cache(Reason::EditorClosed));
        h.edit(|m| m.release_film_cache(Reason::MemoryPressure));
        h.idle();
        assert_eq!(h.command_names(), ["release_film_cache", "release_film_cache"]);
        let answer = ask(&h, serde_json::json!({"command": "release_film_cache"}));
        assert!(answer["released_bytes"].as_f64().is_some(), "{answer}");

        let engine = h.model().engine.clone().unwrap();
        let epoch = engine.helper_epoch();
        engine.kill_helper();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while engine.helper_running() {
            assert!(std::time::Instant::now() < deadline, "the helper didn't exit");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        h.clear_logs();
        h.edit(|m| m.release_film_cache(Reason::MemoryPressure));
        h.idle();
        assert!(h.command_names().is_empty() && !engine.helper_running(), "no helper started for a release");
        assert_eq!(engine.helper_epoch(), epoch + 1);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    fn imported_photos_keep_their_order_and_selection_across_folders() {
        use negs_library::{Item, Library};
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = crate::session::settings_dir().join("photos");
        std::fs::create_dir_all(dir.join("second")).unwrap();
        let a = dir.join("a.png");
        let b = dir.join("second/a.png");
        let small = image::open(&h.photo).unwrap().resize_exact(120, 80, image::imageops::FilterType::Triangle);
        for path in [&a, &b, &dir.join("other.png")] {
            small.save(path).unwrap();
        }
        let m = h.model();
        m.shelf.enabled = true;
        let library = Library::from_photos([a.clone(), b.clone()].into(), m.library_config().unwrap()).unwrap();
        h.edit(|m| {
            m.open_imports(library);
            assert!(m.source.is_none());
            assert_eq!(m.rating_targets(), [Item::photo(&a)]);
            m.library_key(super::library_map::LibraryKey::Rate(3));
            assert_eq!(m.shelf.library.as_ref().unwrap().summary(&Item::photo(&a)).rating, 3);
            m.prefs.library.advance_after_rating = true;
            m.library_key(super::library_map::LibraryKey::Pick);
            assert_eq!(m.rating_targets(), [Item::photo(&b)]);
            assert!(m.source.is_none());
            m.prefs.library.advance_after_rating = false;
            assert!(m.library_refresh());
            assert!(!m.library_refresh());
        });
        h.idle();
        assert!(!h.model().library_refresh());
        let imports = crate::imports::Imports { roots: [dir.clone()].into(), photos: [a.clone(),b.clone()].into(), last:[b.clone()].into(), ..Default::default() };
        let file = crate::imports::Imports::path();
        imports.save(&file).unwrap();
        let mut removed = Default::default();
        crate::imports::Imports::trashed(std::slice::from_ref(&b),&[],&mut removed).unwrap();
        let saved = crate::imports::Imports::load(&file).unwrap();
        assert!(!saved.photos.contains(&b) && saved.last.is_empty());
        crate::imports::Imports::trashed(&[],std::slice::from_ref(&b),&mut removed).unwrap();
        assert!(crate::imports::Imports::load(&file).unwrap() == imports);
        h.edit(|m| m.resume_editor(Item::photo(&a), None));
        h.idle();
        h.edit(|m| m.step_photo(1));
        h.idle();
        assert_eq!(h.model().source.as_ref(), Some(&b));
        assert_eq!(h.model().shown_items(), [Item::photo(&a), Item::photo(&b)]);
        h.edit(|m| m.step_photo(-1));
        h.idle();
        h.edit(|m| {
            m.shelf.in_grid = true;
            m.shelf.selection.select_all(&m.shown_items());
            m.library_key(super::library_map::LibraryKey::Rate(4));
            m.browse_folders([dir.join("second")].into());
            assert_eq!(m.rating_targets(), [Item::photo(&b)]);
            assert_eq!(m.shown_items(), [Item::photo(&b)]);
            // Reset must leave a usable selection in this folder, even
            // though the photograph still open in the editor is elsewhere.
            m.set_library_filter(negs_library::Filter { rating: negs_library::RatingFilter::AtLeast(5), ..Default::default() });
            assert!(m.shown_items().is_empty());
            m.set_library_filter(Default::default());
            assert_eq!(m.shown_items(), [Item::photo(&b)]);
            assert_eq!(m.rating_targets(), [Item::photo(&b)]);
            m.browse_folders(Default::default());
            assert_eq!(m.shown_items().len(), 2);
            assert!(m.shown_items().iter().all(|i| m.shelf.library.as_ref().unwrap().summary(i).rating == 4));
        });
        h.idle();
        assert!(!negs_library::sidecar::sidecar_path(&dir.join("other.png")).exists());
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Settings › Use the Library off: the selected photograph shows in its
    /// own folder, with what the Library saved beside it.
    fn leaving_the_library_opens_the_selected_photographs_folder() {
        use negs_library::{Filter, Item, Library, RatingFilter};
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = crate::session::settings_dir().join("leaving");
        std::fs::create_dir_all(dir.join("second")).unwrap();
        let [a, b, beside] = ["a.png", "second/b.png", "second/c.png"].map(|n| dir.join(n));
        let small = image::open(&h.photo).unwrap().resize_exact(120, 80, image::imageops::FilterType::Triangle);
        for path in [&a, &b, &beside] {
            small.save(path).unwrap();
        }
        let m = h.model();
        m.shelf.enabled = true;
        let photos: std::collections::BTreeSet<_> = [a.clone(), b.clone()].into();
        let library = Library::from_photos(photos.clone(), m.library_config().unwrap()).unwrap();
        h.edit(|m| {
            m.open_imports(library);
            m.shelf.selection.select(&Item::photo(&b));
            m.library_key(super::library_map::LibraryKey::Rate(4));
            m.set_library_filter(Filter { rating: RatingFilter::AtLeast(4), ..Default::default() });
            assert_eq!(m.leave_imports(), Ok(true));
            assert!(!m.browsing_imports() && m.shelf.in_grid);
        });
        h.idle();
        let m = h.model();
        assert_eq!(m.source.as_ref(), Some(&b));
        assert_eq!(m.shown_items(), [Item::photo(&b), Item::photo(&beside)], "the whole folder, unfiltered");
        assert_eq!(m.shelf.library.as_ref().unwrap().summary(&Item::photo(&b)).rating, 4);
        // With its file gone there is nothing to show.
        let library = Library::from_photos(photos, m.library_config().unwrap()).unwrap();
        h.edit(|m| {
            m.open_imports(library);
            m.shelf.selection.select(&Item::photo(&a));
        });
        std::fs::remove_file(&a).unwrap();
        h.edit(|m| {
            assert_eq!(m.leave_imports(), Ok(false));
            assert!(m.shelf.library.is_none() && m.source.is_none() && !m.shelf.in_grid);
        });
        h.idle();
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    fn the_grid_sorts_and_searches_by_what_the_files_say() {
        use negs_library::{Filter, Item, Library, Order};
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = crate::session::settings_dir().join("facts");
        std::fs::create_dir_all(&dir).unwrap();
        let [raw, first, last] = ["b.dng", "a.png", "c.png"].map(|n| dir.join(n));
        std::fs::copy(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/sample/DSC_2498.dng"), &raw).unwrap();
        for (path, hours) in [(&first, 1), (&last, 2)] {
            std::fs::copy(&h.photo, path).unwrap();
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600 * hours);
            std::fs::File::options().append(true).open(path).unwrap().set_modified(later).unwrap();
        }
        let m = h.model();
        m.shelf.enabled = true;
        let library = Library::from_photos([&raw, &first, &last].map(Clone::clone).into(), m.library_config().unwrap()).unwrap();
        h.edit(|m| {
            m.open_imports(library);
            assert!(!m.reading_facts(), "nothing needs them yet");
            m.set_library_order(Order::NewestFirst);
        });
        let dated = |m: &crate::model::Model| m.shelf.library.as_ref().is_some_and(|l| l.undated().is_empty());
        h.run_until("the dates", dated);
        let items = [&last, &first, &raw].map(Item::photo);
        assert_eq!(h.model().shown_items(), items);
        h.edit(|m| {
            m.set_library_filter(Filter { text: "nikon".into(), ..Default::default() });
            assert!(m.reading_facts());
        });
        h.run_until("the facts", |m| !m.reading_facts());
        h.edit(|m| {
            assert_eq!(m.shown_items(), [Item::photo(&raw)]);
            assert_eq!(m.rating_targets(), [Item::photo(&raw)]);
            // Turned from the grid, unopened, as one step to undo.
            m.rotate_photos(true);
            assert_eq!(m.shelf.library.as_ref().unwrap().summary(&items[2]).turns, 1);
            assert!(m.source.is_none() && m.undo_title().is_some());
            // Its file is on the move: nothing is written beside it.
            m.shelf.moving_files = true;
            assert!(m.transfer_refusal(negs_library::transfer::Kind::Move).is_some());
            m.rotate_photos(true);
            m.library_key(crate::model::LibraryKey::Rate(3));
            m.perform_undo();
            let summary = m.shelf.library.as_ref().unwrap().summary(&items[2]);
            assert_eq!((summary.turns, summary.rating), (1, 0));
            m.shelf.moving_files = false;
            m.perform_undo();
            assert_eq!(m.shelf.library.as_ref().unwrap().summary(&items[2]).turns, 0);
            m.set_library_filter(Default::default());
        });
        // The next library opens in the same order.
        let library = Library::from_photos([&raw, &first].map(Clone::clone).into(), h.model().library_config().unwrap()).unwrap();
        h.edit(|m| m.open_imports(library));
        h.run_until("the dates again", dated);
        assert_eq!(h.model().shown_items(), items[1..]);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

// MARK: Order

lifecycle_test! {
    /// By date the photographs' dates are read on a thread; the open and the
    /// selected photograph stay. The order holds for the next folder.
    fn an_order_by_date_reads_the_dates_and_holds_for_the_next_folder() {
        use negs_library::Order;
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let small = image::open(&h.photo).unwrap().resize_exact(120, 80, image::imageops::FilterType::Triangle);
        // Their files' dates, days apart, against their names.
        let mut folder = |name: &str| -> Vec<std::path::PathBuf> {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            (0..3)
                .map(|i| {
                    let photo = dir.join(name).join(format!("{i}.png"));
                    small.save(&photo).unwrap();
                    let taken = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400 * (i + 1));
                    std::fs::File::options().write(true).open(&photo).unwrap().set_modified(taken).unwrap();
                    photo
                })
                .collect()
        };
        let (first, second) = (folder("first"), folder("second"));
        let order = |photos: &[std::path::PathBuf], of: [usize; 3]| of.map(|i| negs_library::Item::photo(&photos[i])).to_vec();
        h.model().shelf.enabled = true;
        h.open(&first[1]);
        h.idle();
        assert_eq!(h.model().shown_items(), order(&first, [0, 1, 2]));

        h.edit(|m| m.set_library_order(Order::OldestFirst));
        h.run_until("the dates", |m| m.shelf.library.as_ref().is_some_and(|l| l.undated().is_empty()));
        assert_eq!(h.model().shown_items(), order(&first, [2, 1, 0]));
        assert_eq!(h.model().library_item(), Some(negs_library::Item::photo(&first[1])));

        h.open(&second[0]);
        h.idle();
        assert_eq!(h.model().shown_items(), order(&second, [2, 1, 0]));
        h.edit(|m| m.set_library_order(Order::Name));
        assert_eq!(h.model().shown_items(), order(&second, [0, 1, 2]));
        assert_eq!(h.model().prefs.library.library_order, None);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

// MARK: Filter

lifecycle_test! {
    /// The Mac's `filterChanged`: in the grid, a filter that leaves out the
    /// current photograph takes it away too, and the next one shown becomes
    /// current ("Showing 2 of 4", not 3). The edit view keeps its open one.
    /// Rating the current one out moves on the same way.
    fn a_filter_in_the_grid_moves_off_the_current_photograph() {
        use negs_library::{Filter, RatingFilter};
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-filter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(120, 80, image::imageops::FilterType::Triangle);
        let photos: Vec<std::path::PathBuf> = ["a", "b", "c", "d"].iter().map(|n| dir.join(format!("{n}.png"))).collect();
        for photo in &photos {
            small.save(photo).unwrap();
        }
        // c and d rated, a and b not.
        for photo in &photos[2..] {
            let sidecar = r#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "v1", "rating": 3, "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {}}}]}"#;
            std::fs::write(negs_library::sidecar::sidecar_path(photo), sidecar).unwrap();
        }
        h.model().shelf.enabled = true;
        h.open(&photos[0]);
        h.idle();
        let item = |i: usize| negs_library::Item::photo(&photos[i]);
        let rated = Filter { rating: RatingFilter::AtLeast(1), ..Filter::default() };

        // The edit view: the open photograph stays in the strip.
        h.edit(|m| m.set_library_filter(rated.clone()));
        assert_eq!(h.model().shown_items(), vec![item(0), item(2), item(3)]);
        h.edit(|m| m.set_library_filter(Filter::default()));

        // The grid, on b: it goes, and c (the next shown) becomes current.
        h.edit(|m| {
            m.shelf.in_grid = true;
            m.shelf.selection.select(&item(1));
            m.set_library_filter(rated.clone());
        });
        assert_eq!(h.model().shelf.selection.current(), Some(&item(2)));
        assert_eq!(h.model().shown_items(), vec![item(2), item(3)]);

        // Unrated only: c goes, and a, the open one, comes back as current
        // only if it's the next shown: here b is.
        h.edit(|m| m.set_library_filter(Filter { rating: RatingFilter::Unrated, ..Filter::default() }));
        assert_eq!(h.model().shown_items(), vec![item(0), item(1)]);
        assert_eq!(h.model().shelf.selection.current(), Some(&item(1)), "the one after c, or before it at the end");

        // Rating the current one out of the filter moves on in the grid,
        // without opening anything.
        h.edit(|m| m.library_key(super::library_map::LibraryKey::Rate(2)));
        h.idle();
        assert_eq!(h.model().shelf.selection.current(), Some(&item(0)));
        assert_eq!(h.model().shown_items(), vec![item(0)]);
        assert_eq!(h.model().library_item(), Some(item(0)));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Opening a different folder resets any active library filter to
    /// Showing All (and clears it from preferences), while moving between
    /// photographs in the same folder keeps the filter (issue #70).
    fn opening_a_new_folder_resets_the_library_filter() {
        use negs_library::{Filter, FlagFilter, Item};
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let root = std::env::temp_dir().join(format!("negs-harness-filter-folder-{}", std::process::id()));
        let roll_a = root.join("roll-a");
        let roll_b = root.join("roll-b");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&roll_a).unwrap();
        std::fs::create_dir_all(&roll_b).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(120, 80, image::imageops::FilterType::Triangle);
        let a: Vec<std::path::PathBuf> = ["a1", "a2", "a3"].iter().map(|n| roll_a.join(format!("{n}.png"))).collect();
        let b: Vec<std::path::PathBuf> = ["b1", "b2", "b3"].iter().map(|n| roll_b.join(format!("{n}.png"))).collect();
        for photo in a.iter().chain(&b) {
            small.save(photo).unwrap();
        }
        // Only a2 is a pick; roll B has no picks.
        let pick_sidecar = r#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "v1", "flag": "pick", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {}}}]}"#;
        std::fs::write(negs_library::sidecar::sidecar_path(&a[1]), pick_sidecar).unwrap();

        h.model().shelf.enabled = true;
        assert!(h.edit(|m| m.open_folder(&roll_a)));
        h.idle();

        let mut picks = Filter::default();
        picks.toggle_flag(FlagFilter::Pick);
        h.edit(|m| m.set_library_filter(picks.clone()));
        assert_eq!(h.model().library_filter(), picks);
        assert_eq!(h.model().shown_items(), vec![Item::photo(&a[0]), Item::photo(&a[1])]);

        // Opening another photograph in the same folder keeps the filter.
        h.open(&a[1]);
        assert_eq!(h.model().library_filter(), picks);
        assert_eq!(h.model().shown_items(), vec![Item::photo(&a[1])]);

        // Opening a new folder resets the filter to Showing All so every
        // photograph in the new roll appears, not only its first image.
        assert!(h.edit(|m| m.open_folder(&roll_b)));
        h.idle();
        assert_eq!(h.model().library_filter(), Filter::default());
        assert_eq!(h.model().shown_items(), vec![Item::photo(&b[0]), Item::photo(&b[1]), Item::photo(&b[2])]);
        assert_eq!(crate::session::Preferences::load().library.filter(), Filter::default());

        // Switching folders from the grid (e.g. via the folder panel, which
        // opens the new folder's first photograph directly) also resets it.
        h.edit(|m| {
            m.shelf.in_grid = true;
            m.set_library_filter(picks.clone());
        });
        assert_eq!(h.model().library_filter(), picks);
        h.open(&a[0]);
        assert_eq!(h.model().library_filter(), Filter::default());
        assert_eq!(h.model().shown_items(), vec![Item::photo(&a[0]), Item::photo(&a[1]), Item::photo(&a[2])]);
        assert!(h.model().prefs.library.library_filter.is_none());

        let _ = std::fs::remove_dir_all(&root);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Restoring the previous session at launch keeps its persisted filter,
    /// while opening a folder explicitly at launch (CLI / Finder / welcome
    /// screen) clears any filter left over from a previous roll.
    fn session_restore_keeps_filter_but_explicit_open_resets_it() {
        use negs_library::{Filter, FlagFilter, Item};
        let mut picks = Filter::default();
        picks.toggle_flag(FlagFilter::Pick);

        let mut prefs = harness::prefs(false);
        prefs.library.set_filter(&picks);
        let Some(mut h) = Harness::start(prefs) else { return };
        let root = std::env::temp_dir().join(format!("negs-harness-filter-restore-{}", std::process::id()));
        let roll_a = root.join("roll-a");
        let roll_b = root.join("roll-b");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&roll_a).unwrap();
        std::fs::create_dir_all(&roll_b).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(120, 80, image::imageops::FilterType::Triangle);
        let a: Vec<std::path::PathBuf> = ["a1", "a2"].iter().map(|n| roll_a.join(format!("{n}.png"))).collect();
        let b: Vec<std::path::PathBuf> = ["b1", "b2"].iter().map(|n| roll_b.join(format!("{n}.png"))).collect();
        for photo in a.iter().chain(&b) {
            small.save(photo).unwrap();
        }
        let pick_sidecar = r#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "v1", "flag": "pick", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {}}}]}"#;
        std::fs::write(negs_library::sidecar::sidecar_path(&a[0]), pick_sidecar).unwrap();

        h.model().shelf.enabled = true;
        let session = crate::session::EditorSession {
            schema: crate::session::EditorSession::SCHEMA,
            source: a[0].clone(),
            state: h.model().state.clone(),
            inspector_visible: true,
            fit_image: true,
            library: true,
        };
        h.edit(|m| m.restore(session).unwrap());
        h.idle();
        assert_eq!(h.model().library_filter(), picks, "session restore keeps the previous roll's filter");
        assert_eq!(h.model().shown_items(), vec![Item::photo(&a[0])]);

        // Simulate launching straight into a new folder with a stale filter in prefs.
        h.edit(|m| {
            m.library_close();
            m.prefs.library.set_filter(&picks);
        });
        assert!(h.edit(|m| m.open_folder(&roll_b)));
        h.idle();
        assert_eq!(h.model().library_filter(), Filter::default(), "explicitly opening a folder clears the saved filter");
        assert_eq!(h.model().shown_items(), vec![Item::photo(&b[0]), Item::photo(&b[1])]);
        assert_eq!(crate::session::Preferences::load().library.filter(), Filter::default());

        let _ = std::fs::remove_dir_all(&root);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

// MARK: Context menu

lifecycle_test! {
    /// The Mac's `contextTargets`: in the edit view, a strip frame's menu
    /// acts on that frame (or the selection it's in), not on the open
    /// photograph, and leaves the selection as it was.
    fn a_context_menu_acts_on_the_frame_clicked() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-context-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(120, 80, image::imageops::FilterType::Triangle);
        let photos: Vec<std::path::PathBuf> = ["a", "b", "c"].iter().map(|n| dir.join(format!("{n}.png"))).collect();
        for photo in &photos {
            small.save(photo).unwrap();
        }
        h.model().shelf.enabled = true;
        h.open(&photos[0]);
        h.idle();
        let item = |i: usize| negs_library::Item::photo(&photos[i]);
        let rating = |h: &mut Harness, i: usize| h.model().shelf.library.as_ref().unwrap().summary(&item(i)).rating;

        // a open and selected; c right-clicked: c alone, a untouched.
        let targets = h.model().context_targets(&item(2));
        assert_eq!(targets, vec![item(2)]);
        h.edit(|m| m.acting_on(targets, |m| m.library_key(super::library_map::LibraryKey::Rate(4))));
        h.idle();
        assert_eq!((rating(&mut h, 0), rating(&mut h, 2)), (0, 4));
        assert_eq!(h.model().library_item(), Some(item(0)));
        assert!(!h.model().shelf.selection.contains(&item(2)), "the selection stays");
        assert_eq!(h.model().delete_targets(), vec![item(0)], "the menu bar's commands keep the open photograph");

        // b and c selected, c right-clicked: both.
        h.edit(|m| {
            m.shelf.selection.select(&item(1));
            m.shelf.selection.toggle(&item(2), None);
        });
        assert_eq!(h.model().context_targets(&item(2)), vec![item(1), item(2)]);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// In the grid, Copy Edits (Cmd+C / Cmd+Shift+C) copies the grid's
    /// current selected photograph (`copySource`), not the photograph that
    /// happened to be open before entering the grid, and Paste Edits applies
    /// those edits to the grid's selection. With nothing selected in the grid,
    /// copy/paste/edit/rating targets stay empty instead of falling back to
    /// the open photograph.
    fn grid_copy_and_paste_use_grid_selection() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-grid-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(120, 80, image::imageops::FilterType::Triangle);
        let photos: Vec<std::path::PathBuf> = ["a", "b", "c"].iter().map(|n| dir.join(format!("{n}.png"))).collect();
        for photo in &photos {
            small.save(photo).unwrap();
        }
        // a is color, b is black and white, c is unedited.
        let a_sidecar = r#"{"negs": 1, "defaultsVersion": 4, "variants": [{"id": "a1", "edits": {"film": "kodak_gold_200", "paper": "kodak_portra_endura", "params": {}}}]}"#;
        let b_sidecar = r#"{"negs": 1, "defaultsVersion": 4, "variants": [{"id": "b1", "edits": {"film": "kodak_tmax_100", "paper": "ilford_mgrc_deluxe_grade2", "params": {}}}]}"#;
        std::fs::write(negs_library::sidecar::sidecar_path(&photos[0]), a_sidecar).unwrap();
        std::fs::write(negs_library::sidecar::sidecar_path(&photos[1]), b_sidecar).unwrap();

        h.model().shelf.enabled = true;
        h.open(&photos[0]);
        h.idle();
        let item = |i: usize| negs_library::Item::photo(&photos[i]);
        assert_eq!(h.model().state.film, "kodak_gold_200");
        assert_eq!(h.model().state.paper, "kodak_portra_endura");

        // Enter the grid with a still open, click b (B&W), Cmd+C, click a, Cmd+V.
        h.edit(|m| {
            m.shelf.in_grid = true;
            m.shelf.selection.select(&item(1));
        });
        assert_eq!(h.model().library_item(), Some(item(0)));
        assert_eq!(h.model().copy_source(), Some(item(1)));
        assert!(h.model().can_copy_edits());
        h.edit(|m| m.copy_edits(None, None));
        h.edit(|m| m.shelf.selection.select(&item(0)));
        assert!(h.model().can_paste_edits());
        h.edit(|m| m.paste_edits());
        h.idle();
        assert_eq!(h.model().state.film, "kodak_tmax_100");
        assert_eq!(h.model().state.paper, "ilford_mgrc_deluxe_grade2");

        // Pasting onto a non-open photograph (c) writes b's film/paper to c's sidecar.
        h.edit(|m| m.shelf.selection.select(&item(2)));
        h.edit(|m| m.paste_edits());
        h.idle();
        let c_saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(negs_library::sidecar::sidecar_path(&photos[2])).unwrap()).unwrap();
        assert_eq!(c_saved["variants"][0]["edits"]["film"], "kodak_tmax_100");
        assert_eq!(c_saved["variants"][0]["edits"]["paper"], "ilford_mgrc_deluxe_grade2");

        // Empty selection in the grid (e.g. a filter hiding everything): no
        // copy source, no targets, no paste — except when a context menu sets
        // acting_on for a clicked frame.
        h.edit(|m| m.shelf.selection = Default::default());
        assert_eq!(h.model().copy_source(), None);
        assert!(!h.model().can_copy_edits());
        assert!(!h.model().can_paste_edits());
        assert!(h.model().edit_targets().is_empty());
        assert!(h.model().rating_targets().is_empty());
        let can_paste_on_c = h.model().acting_on(vec![item(2)], |m| m.can_paste_edits());
        assert!(can_paste_on_c);

        let _ = std::fs::remove_dir_all(&dir);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

// MARK: Batch export

lifecycle_test! {
    /// An edit under a lab scanner's Auto balance whose match isn't solved
    /// (pasted, or never opened since) exports at 0 EV without a solve, and
    /// that match is stored with it.
    fn a_batch_rests_the_match_under_a_scanners_auto_balance() {
        use crate::batch::{Options, Status};
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-auto-balance-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (photos, out) = (dir.join("photos"), dir.join("out"));
        for folder in [&photos, &out] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let (a, b) = (photos.join("a.png"), photos.join("b.png"));
        for photo in [&a, &b] {
            small.save(photo).unwrap();
        }
        let sidecar = r#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"exposure_ev": 0.25}, "lab_scan": {"active": true, "auto": "color"}}, "brightnessMatch": {"highlightLimited": false}}}]}"#;
        std::fs::write(negs_library::sidecar::sidecar_path(&b), sidecar).unwrap();
        h.model().batch_journal = dir.join("journal").join("active-export.json");
        h.model().shelf.enabled = true;
        h.open(&a);
        h.idle();
        h.edit(|m| {
            m.shelf.in_grid = true;
            let shown = m.shown_items();
            m.shelf.selection.select_all(&shown);
        });
        let targets = h.model().export_targets();
        let options = Options { format: "png".into(), ..Options::default() };
        h.edit(|m| m.export_batch(targets, out.clone(), options, None));
        h.run_until("the batch", |m| !m.batch_running());
        h.idle();
        assert!(h.model().batch.is_none(), "{:?}", h.model().batch.as_ref().map(|r| r.journal.items.iter().map(|i| (i.status, i.reason.clone())).collect::<Vec<(Status, _)>>()));
        let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(negs_library::sidecar::sidecar_path(&b)).unwrap()).unwrap();
        let edits = &stored["variants"][0]["edits"];
        assert_eq!(edits["brightnessMatch"]["ev"].as_f64(), Some(0.0), "{edits}");
        assert_eq!(edits["brightnessMatch"].get("solved"), None, "{edits}");
        assert_eq!(edits["params"]["prep"]["exposure_ev"].as_f64(), Some(0.25), "{edits}");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// The Mac's `testBatchExportsEachPhotographWithItsOwnEdits`: the grid's
    /// three photographs export with their own edits, names and ratings; an
    /// edited one whose match isn't solved for its edits is solved and the
    /// match stored with them; a never-edited one exports as opening it
    /// would, without a sidecar. Each, exported alone after opening it,
    /// gives the same bytes. Again into the folder: Add a Number, then Skip.
    fn a_batch_exports_each_photograph_with_its_own_edits() {
        use crate::batch::{Existing, Options, Status};
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-batch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (photos, out, alone) = (dir.join("photos"), dir.join("out"), dir.join("alone"));
        for folder in [&photos, &out, &alone] {
            std::fs::create_dir_all(folder).unwrap();
        }
        // Small, so three Reference exports stay quick.
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let (a, b, c) = (photos.join("a.png"), photos.join("b.png"), photos.join("c.png"));
        for photo in [&a, &b, &c] {
            small.save(photo).unwrap();
        }
        // b edited and rated, its match on but not solved for these edits; c never edited.
        let sidecar = r#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "rating": 4, "edits": {"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"lift": 5}}, "brightnessMatch": {"highlightLimited": false}}}]}"#;
        std::fs::write(negs_library::sidecar::sidecar_path(&b), sidecar).unwrap();
        h.model().batch_journal = dir.join("journal").join("active-export.json");
        h.model().shelf.enabled = true;
        h.open(&a);
        h.idle();
        assert!(h.model().shelf.library.is_some());
        // a: another film than the default, and 3 stars.
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        h.idle();
        h.edit(|m| m.library_key(super::library_map::LibraryKey::Rate(3)));
        h.idle();

        h.edit(|m| {
            m.shelf.in_grid = true;
            let shown = m.shown_items();
            m.shelf.selection.select_all(&shown);
        });
        assert_eq!(h.model().export_title(), "Export 3 Photographs…");
        assert!(h.model().can_export_any() && !h.model().exports_single());
        let targets = h.model().export_targets();
        let mut options = Options { format: "png".into(), ..Options::default() };
        h.edit(|m| m.export_batch(targets.clone(), out.clone(), options.clone(), None));
        let (names, needs, running) = {
            let run = h.model().batch.as_ref().expect("started");
            (run.journal.items.iter().map(|i| i.file_name.clone()).collect::<Vec<_>>(), run.journal.items.iter().map(|i| i.needs_match).collect::<Vec<_>>(), run.running)
        };
        let new_film = names[2].trim_start_matches("c_").trim_end_matches(".png").to_string();
        assert_ne!(new_film, film, "c has the default film, not the open photograph's");
        assert_eq!(names, [format!("a_{film}.png"), "b_kodak_portra_400.png".into(), format!("c_{new_film}.png")]);
        assert_eq!(needs, [false, true, true]);
        assert!(running && !h.model().can_export_any(), "one batch at a time");
        assert!(h.model().batch_journal.exists(), "journalled");
        h.run_until("the batch", |m| !m.batch_running());
        h.idle();
        assert!(!h.model().batch_journal.exists(), "the journal goes when the batch ends");
        assert!(h.model().batch.is_none(), "a batch without failures is forgotten: {}", h.model().status);
        assert_eq!(h.model().status, format!("Exported 3 photographs to “out”"));

        let files: Vec<_> = names.iter().map(|n| out.join(n)).collect();
        let ratings: Vec<_> = files.iter().map(|f| negs_library::xmp::read_rating(&std::fs::read(f).unwrap())).collect();
        assert_eq!(ratings, [Some(3), Some(4), None]);
        // b's match solved and stored with its edits; c gets no sidecar.
        let stored = std::fs::read_to_string(negs_library::sidecar::sidecar_path(&b)).unwrap();
        let stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
        let edits = &stored["variants"][0]["edits"];
        assert!(edits["brightnessMatch"]["ev"].as_f64().is_some_and(f64::is_finite), "solved: {edits}");
        assert_eq!(edits["params"]["prep"]["lift"], 5);
        assert!(!negs_library::sidecar::sidecar_path(&c).exists());

        // Each exported alone, as today, gives the same bytes: a open as it
        // was, and c opened after it, with the default film and its match
        // solved; b, its stored match now solved.
        let save = super::SaveSettings { bit_depth: 8, color_space: 0, jpeg_quality: 95 };
        for (photo, file) in [(&a, &files[0]), (&c, &files[2]), (&b, &files[1])] {
            h.edit(|m| m.shelf.in_grid = false);
            h.open(photo);
            h.idle();
            let single = alone.join(file.file_name().unwrap());
            let target = single.clone();
            h.edit(|m| m.export(target, crate::engine::ExportEngine::Reference, super::ExportSize::FULL, save));
            h.run_until("the export", |m| !m.exporting && m.waiting_output.is_none() && single.exists());
            h.idle();
            assert_eq!(std::fs::read(&single).unwrap(), std::fs::read(file).unwrap(), "{}", file.display());
        }

        // Again into the same folder: Add a Number, then Skip.
        let b_item = targets[1].clone();
        h.edit(|m| m.shelf.in_grid = true);
        h.edit(|m| m.export_batch(vec![b_item.clone()], out.clone(), options.clone(), None));
        h.run_until("the second batch", |m| !m.batch_running());
        h.idle();
        assert!(out.join("b_kodak_portra_400 2.png").exists());
        options.existing = Existing::Skip;
        h.edit(|m| m.export_batch(vec![b_item], out.clone(), options, None));
        h.run_until("the third batch", |m| !m.batch_running());
        h.idle();
        assert_eq!(h.model().status, "Exported 0 photographs to “out”; 1 skipped");
        assert!(!out.join("b_kodak_portra_400 3.png").exists());
        let _ = Status::Skipped;
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// A photograph with its camera's JPEG exports that JPEG until it's
    /// edited, then its develop; both when both are kept.
    fn a_batch_exports_the_version_kept_of_each_pair() {
        use crate::batch::{Naming, Options};
        use negs_library::{Item, Version};
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-versions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (photos, out) = (dir.join("photos"), dir.join("out"));
        for folder in [&photos, &out] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/sample/DSC_2498.dng");
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle).into_rgb8();
        for name in ["a", "b"] {
            std::fs::copy(&sample, photos.join(format!("{name}.dng"))).unwrap();
            small.save(photos.join(format!("{name}.jpg"))).unwrap();
        }
        let camera = std::fs::read(photos.join("a.jpg")).unwrap();
        let [a, b] = ["a.dng", "b.dng"].map(|n| Item::photo(photos.join(n)));
        h.model().batch_journal = dir.join("journal").join("active-export.json");
        h.model().shelf.enabled = true;
        h.open(&b.photo);
        h.idle();
        h.edit(|m| {
            m.shelf.in_grid = true;
            let shown = m.shown_items();
            m.shelf.selection.select_all(&shown);
        });
        assert_eq!(h.model().export_targets(), [a.clone(), b.clone()]);
        assert_eq!(h.model().chosen_version(), Some(Some(Version::Jpeg)));
        assert_eq!(h.model().export_counts(&[a.clone(), b.clone()]), (0, 2));

        // b is kept as both.
        h.edit(|m| m.shelf.selection.select(&b));
        assert!(!h.model().exports_single(), "the open photograph's JPEG goes through the batch");
        h.edit(|m| m.set_version(Version::Both));
        h.idle();
        let targets = vec![a.clone(), b.clone()];
        assert_eq!(h.model().export_counts(&targets), (1, 2));
        let options = Options { naming: Naming::Name, ..Options::default() };
        let names: Vec<_> = h.model().batch_items(&targets, &options).into_iter().map(|i| i.file_name).collect();
        assert_eq!(names, ["a.jpg", "b.jpg", "b_camera.jpg"]);
        h.edit(|m| m.export_batch(targets.clone(), out.clone(), options.clone(), None));
        h.run_until("the batch", |m| !m.batch_running());
        h.idle();
        assert_eq!(std::fs::read(out.join("a.jpg")).unwrap(), camera, "byte for byte");
        assert_eq!(std::fs::read(out.join("b_camera.jpg")).unwrap(), camera);
        assert_ne!(std::fs::read(out.join("b.jpg")).unwrap(), camera, "developed");
        // Into the photographs' own folder it never replaces them.
        h.edit(|m| m.export_batch(vec![a.clone()], photos.clone(), Options { existing: crate::batch::Existing::Replace, ..options }, None));
        h.idle();
        assert_eq!(std::fs::read(photos.join("a.jpg")).unwrap(), camera);

        // Editing a makes it the RAW.
        h.edit(|m| m.shelf.in_grid = false);
        h.open(&a.photo);
        h.idle();
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film));
        // At once, before the edit's own save: J brings the JPEG back.
        h.edit(|m| m.toggle_version());
        assert_eq!(h.model().version(&a), Some(Version::Jpeg));
        h.edit(|m| m.toggle_version());
        assert_eq!(h.model().version(&a), Some(Version::Raw));
        // A sheet and Lightroom are always developed.
        let developed = h.model().batch_items(&targets, &Options { lightroom: Some("classic".into()), ..Options::default() });
        assert!(developed.len() == 2 && developed.iter().all(|i| i.camera_jpeg.is_none()));
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// MARK: Contact sheet

lifecycle_test! {
    /// Ticket 37: File › Export Contact Sheet develops the filter's
    /// photographs, each with its own edits, then lays them out as one PDF
    /// with their marks; the frames' scratch folder goes, the sidecars are
    /// as they were (no border, no rating written anywhere), and with
    /// rejects left off a reject isn't developed into it. JPEG: a file a
    /// sheet, 300 dpi.
    fn a_contact_sheet_develops_the_shown_photographs_into_one_pdf() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-sheet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let photos = dir.join("Roll 12 – 京都");
        std::fs::create_dir_all(&photos).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let upright = small.rotate90();
        let (a, b, c) = (photos.join("a.png"), photos.join("b.png"), photos.join("c.png"));
        small.save(&a).unwrap();
        upright.save(&b).unwrap();
        // Not a's twin: a PDF keeps one copy of the same picture.
        small.fliph().save(&c).unwrap();
        let b_sidecar = r#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "b1", "rating": 4, "flag": "pick", "edits": {"film": "ilford_hp5_plus", "paper": "kodak_portra_endura", "params": {}, "border": {"enabled": true, "export": true, "style": "35mm"}}}]}"#;
        std::fs::write(negs_library::sidecar::sidecar_path(&b), b_sidecar).unwrap();
        std::fs::write(negs_library::sidecar::sidecar_path(&c), r#"{"negs": 1, "defaultsVersion": 1, "variants": [{"id": "c1", "flag": "reject"}]}"#).unwrap();
        let before: Vec<_> = [&b, &c].iter().map(|p| std::fs::read(negs_library::sidecar::sidecar_path(p)).unwrap()).collect();
        h.model().batch_journal = dir.join("journal").join("active-export.json");
        h.model().shelf.enabled = true;
        h.open(&a);
        h.idle();
        h.edit(|m| m.shelf.in_grid = true);
        // One selected: the sheet is of everything the filter shows.
        let targets = h.model().sheet_targets();
        assert_eq!(targets.len(), 3);
        assert!(h.model().can_export_sheet());
        assert_eq!(h.model().sheet_heading(), "Roll 12 – 京都");

        let pdf = dir.join("sheet.pdf");
        h.edit(|m| m.export_sheet(targets.clone(), pdf.clone(), negs_sheet::Options::default()));
        {
            let run = h.model().batch.as_ref().expect("started");
            let names: Vec<_> = run.journal.items.iter().map(|i| i.file_name.as_str()).collect();
            assert_eq!(names, ["frame-0001.jpg", "frame-0002.jpg", "frame-0003.jpg"]);
            let marks: Vec<_> = run.journal.items.iter().map(|i| i.marks.clone().unwrap()).collect();
            assert_eq!((marks[1].flag.as_deref(), marks[1].stars), (Some("pick"), 4));
            assert_eq!(marks[1].film_name, "Ilford HP5 Plus");
            assert_eq!(marks[2].flag.as_deref(), Some("reject"));
            assert!(run.journal.items.iter().all(|i| i.rating.is_none()));
            assert!(run.progress_words().starts_with("Developing 1 of 3 for the contact sheet"), "{}", run.progress_words());
        }
        h.run_until("the sheet", |m| !m.batch_running());
        h.idle();
        assert_eq!(h.model().status, "Contact sheet saved as “sheet.pdf”");
        assert!(h.model().batch.is_none(), "nothing to look at afterwards");
        let bytes = std::fs::read(&pdf).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(bytes.starts_with(b"%PDF-") && text.contains("/Count 1"));
        assert_eq!(bytes.windows(10).filter(|w| w == b"/DCTDecode").count(), 3, "three frames");
        assert!(!super::batch::sheet_frames_folder().exists(), "the frames go");
        let after: Vec<_> = [&b, &c].iter().map(|p| std::fs::read(negs_library::sidecar::sidecar_path(p)).unwrap()).collect();
        assert_eq!(before, after, "the sidecars are untouched");

        // Rejects left off, as JPEG: the reject isn't developed.
        let jpeg = dir.join("sheet.jpg");
        let options = negs_sheet::Options { rejects: false, format: negs_sheet::Format::Jpeg, ..negs_sheet::Options::default() };
        h.edit(|m| m.export_sheet(targets, jpeg.clone(), options));
        assert_eq!(h.model().batch.as_ref().map(|r| r.total()), Some(2), "the reject isn't developed");
        h.run_until("the JPEG sheet", |m| !m.batch_running());
        h.idle();
        assert_eq!(h.model().status, "Contact sheet saved as “sheet.jpg”");
        let image = image::open(&jpeg).unwrap();
        assert_eq!((image.width(), image.height()), (2480, 3508));
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// Two photographs develop at once: Cancel stops both exporters, no
    /// sheet is written and the frames go; the same sheet then develops
    /// whole, its frames in order.
    fn a_cancelled_contact_sheet_stops_both_exporters() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-sheet-cancel-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let photos = dir.join("Roll");
        std::fs::create_dir_all(&photos).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        for (n, name) in ["a", "b", "c", "d", "e"].iter().enumerate() {
            small.crop_imm(0, 0, 480 - 20 * n as u32, 320).save(photos.join(format!("{name}.png"))).unwrap();
        }
        h.model().batch_journal = dir.join("journal").join("active-export.json");
        h.model().shelf.enabled = true;
        h.open(&photos.join("a.png"));
        h.idle();
        h.edit(|m| m.shelf.in_grid = true);
        let targets = h.model().sheet_targets();
        assert_eq!(targets.len(), 5);
        let pdf = dir.join("sheet.pdf");
        h.edit(|m| m.export_sheet(targets.clone(), pdf.clone(), negs_sheet::Options::default()));
        h.run_until("the second photograph", |m| m.batch.as_ref().is_some_and(|b| b.current == Some(1)));
        h.edit(|m| m.cancel_batch());
        h.run_until("the cancel", |m| !m.batch_running());
        h.idle();
        let run = h.model().batch.as_ref().expect("to look at");
        assert!(run.cancelled && run.journal.remaining() >= 3 && run.failures().is_empty(), "{run:?}");
        assert!(!pdf.exists());
        assert!(!super::batch::sheet_frames_folder().exists(), "the frames go");

        h.edit(|m| m.clear_batch());
        h.edit(|m| m.export_sheet(targets, pdf.clone(), negs_sheet::Options::default()));
        // Each photograph is 20 px narrower than the one before it.
        let sizes = std::cell::RefCell::new(vec![]);
        h.run_until("the sheet", |m| {
            if let Some(run) = m.batch.as_ref().filter(|b| b.running && b.journal.remaining() == 0) {
                *sizes.borrow_mut() = run.journal.items.iter().map(|i| image::image_dimensions(i.written.as_ref().unwrap()).unwrap()).collect();
            }
            !m.batch_running()
        });
        h.idle();
        assert_eq!(h.model().status, "Contact sheet saved as “sheet.pdf”");
        assert_eq!(sizes.into_inner(), [(480, 320), (460, 320), (440, 320), (420, 320), (400, 320)]);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// Not a check: ticket 37's time and memory for a sheet of every
    /// photograph in `NEGS_SHEET_BENCH` (a folder of copies), A4 at actual
    /// size, Reference. Peak memory: the most this process and its export
    /// processes held at once, sampled every 100 ms.
    /// `NEGS_SHEET_BENCH=… cargo test --release sheet_bench -- --nocapture`;
    /// without it, it returns at once. (Not `#[ignore]`: the harness reruns
    /// each test in a child process, which would skip it.)
    fn sheet_bench() {
        let Ok(folder) = std::env::var("NEGS_SHEET_BENCH") else { return };
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let folder = std::path::PathBuf::from(folder);
        let first = negs_library::folder::listing(&folder, false).ok().and_then(|l| l.photos.iter().map(|p| p.path.clone()).min()).expect("photographs");
        h.model().batch_journal = std::env::temp_dir().join(format!("negs-sheet-bench-{}.json", std::process::id()));
        h.model().shelf.enabled = true;
        h.open(&first);
        h.idle();
        h.edit(|m| m.shelf.in_grid = true);
        let targets = h.model().sheet_targets();
        let out = std::env::temp_dir().join(format!("negs-sheet-bench-{}.pdf", std::process::id()));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sampler = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let me = std::process::id();
                let mut peak = 0u64;
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let ps = std::process::Command::new("ps").args(["-A", "-o", "pid=,ppid=,rss="]).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
                    let rows: Vec<(u32, u32, u64)> = ps.lines().filter_map(|l| { let mut f = l.split_whitespace().map(|x| x.parse::<u64>().ok()); Some((f.next()?? as u32, f.next()?? as u32, f.next()??)) }).collect();
                    let mut family = vec![me];
                    let mut i = 0;
                    while i < family.len() {
                        let parent = family[i];
                        family.extend(rows.iter().filter(|r| r.1 == parent).map(|r| r.0));
                        i += 1;
                    }
                    let total: u64 = rows.iter().filter(|r| family.contains(&r.0)).map(|r| r.2).sum();
                    peak = peak.max(total);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                peak
            })
        };
        let started = std::time::Instant::now();
        h.edit(|m| m.export_sheet(targets.clone(), out.clone(), negs_sheet::Options::default()));
        h.run_until("the sheet", |m| !m.batch_running());
        let elapsed = started.elapsed();
        h.idle();
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let peak = sampler.join().unwrap();
        let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
        println!("SHEET_BENCH frames={} seconds={:.1} per_frame={:.2} peak_mb={} pdf_mb={:.1} status={:?}", targets.len(), elapsed.as_secs_f64(), elapsed.as_secs_f64() / targets.len() as f64, peak / 1024, size as f64 / 1e6, h.model().status);
        let _ = std::fs::copy(&out, std::env::temp_dir().join("negs-sheet-bench-last.pdf"));
        let _ = std::fs::remove_file(&out);
    }
}

// MARK: Open in Lightroom

lifecycle_test! {
    /// Ticket 48: with Lightroom installed, the grid's selection develops
    /// to full-size 16-bit TIFFs named `a-Negs.tif` in the cloud folder,
    /// and they're handed to Lightroom in one launch (here recorded, not
    /// launched); the words say so, then go. Nothing is offered without it.
    fn open_in_lightroom_sends_16_bit_tiffs_in_one_hand_over() {
        use crate::lightroom::{Apps, Kind};
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-lightroom-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(300, 200, image::imageops::FilterType::Triangle);
        let (a, b) = (dir.join("lra.png"), dir.join("lrb.png"));
        small.save(&a).unwrap();
        small.save(&b).unwrap();
        let folder = Kind::Cloud.folder();
        for name in ["lra-Negs.tif", "lrb-Negs.tif"] {
            let _ = std::fs::remove_file(folder.join(name));
        }
        h.model().batch_journal = dir.join("journal").join("active-export.json");
        h.model().shelf.enabled = true;
        h.open(&a);
        h.idle();
        h.edit(|m| {
            m.shelf.in_grid = true;
            let shown = m.shown_items();
            m.shelf.selection.select_all(&shown);
        });
        h.model().lightroom.apps = Apps::default();
        assert!(h.model().lightroom_kinds().is_empty() && !h.model().can_open_in_lightroom(Kind::Cloud));
        let fake = dir.join("Lightroom.exe");
        h.model().lightroom.apps = Apps { cloud: Some(fake.clone()), classic: None };
        assert_eq!(h.model().lightroom_kinds(), [Kind::Cloud]);
        assert!(h.model().can_open_in_lightroom(Kind::Cloud) && !h.model().can_open_in_lightroom(Kind::Classic));
        h.edit(|m| m.open_in_lightroom(Kind::Cloud));
        assert_eq!(h.model().batch.as_ref().expect("started").progress_words(), "Sending 1 of 2 photographs to Lightroom");
        h.run_until("the hand-over", |m| m.lightroom.words.as_deref().is_some_and(|w| w.starts_with("Sent")));
        h.idle();
        assert_eq!(h.model().status, "Sent 2 photographs to Lightroom");
        let handed: Vec<_> = super::lightroom::HANDED.lock().unwrap().iter().filter(|(app, _)| *app == fake).map(|(_, f)| f.clone()).collect();
        assert_eq!(handed, [vec![folder.join("lra-Negs.tif"), folder.join("lrb-Negs.tif")]], "one hand-over with both");
        for file in &handed[0] {
            let image = image::open(file).unwrap();
            assert_eq!(image.color(), image::ColorType::Rgb16, "{}", file.display());
            assert_eq!((image.width(), image.height()), (300, 200));
        }
        h.fire_timers(std::time::Duration::from_secs(5));
        assert!(h.model().lightroom.words.is_none(), "the words go after a moment");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        for file in &handed[0] {
            let _ = std::fs::remove_file(file);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// MARK: The stand-in

lifecycle_test! {
    /// As a photograph opens, its developed thumbnail stands in at once,
    /// before anything is decoded (`standIn`); its develop replaces it.
    /// Without a thumbnail filed for its edits there's none.
    fn a_photograph_opens_on_its_developed_thumbnail() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        crate::edited_store::thumbnails().set_engine(Some("harness-engine".into()));
        crate::edited_store::renders().set_engine(Some("harness-engine".into()));
        let dir = std::env::temp_dir().join(format!("negs-harness-stand-in-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(600, 400, image::imageops::FilterType::Triangle);
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        small.save(&a).unwrap();
        small.save(&b).unwrap();
        h.model().shelf.enabled = true;
        h.edit(|m| m.open(&a));
        assert!(h.model().stand_in.is_none(), "nothing filed yet");
        h.idle();
        let item = h.model().library_item().unwrap();
        let (key, _) = h.model().filed_key(crate::edited_store::thumbnails(), &item).expect("a key");
        // Leaving it files its thumbnail from the preview.
        h.open(&b);
        h.run_until("the thumbnail filed", |_| crate::edited_store::thumbnails().contains(&key));
        h.idle();
        // Its last develop would show instead.
        h.model().forget_screens();
        crate::edited_store::renders().remove_all();
        h.edit(|m| m.open(&a));
        let m = h.model();
        let stand_in = m.stand_in.as_ref().expect("the developed thumbnail stands in at once");
        assert!(m.image.is_none() && m.placeholder.is_none());
        assert_eq!(stand_in.width.max(stand_in.height), crate::sheet_rules::EDITED_LONG_SIDE.min(600));
        h.idle();
        let m = h.model();
        assert!(m.image.is_some() && m.stand_in.is_none(), "the develop replaces it");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// Retouch › Heal on a photograph: strokes become repairs in order, each
    /// its own undo step, and every one of the tool's actions develops,
    /// undoes and leaves the rest of the edit alone.
    fn healing_makes_one_undo_step_a_stroke() {
        use crate::model::Pane;
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let photo = h.photo.clone();
        h.open(&photo);
        assert!(h.model().can_heal() && !h.model().retouching());
        // Not in hand: nothing happens.
        h.edit(|m| m.heal(&[[0.5, 0.5]]));
        h.idle();
        assert!(h.model().repairs().is_empty());

        h.edit(|m| m.show_pane(Pane::Retouch));
        assert!(h.model().retouching());
        let plain = h.model().state.clone();
        h.clear_logs();
        // Two strokes drawn before the first has its source.
        h.edit(|m| {
            m.heal(&[[0.5, 0.5]]);
            m.heal(&[[0.2, 0.3], [0.25, 0.3], [0.3, 0.3]]);
        });
        assert_eq!(h.model().pending_strokes().count(), 2);
        h.idle();
        let m = h.model();
        assert_eq!((m.repairs().len(), m.pending_strokes().count(), m.selected_repair()), (2, 0, Some(1)));
        assert_eq!(m.repairs()[0].points, [[0.5, 0.5]]);
        assert_eq!(m.repairs()[1].points, [[0.2, 0.3], [0.3, 0.3]], "a straight hair needs two points");
        assert!(m.repairs().iter().all(|r| r.lens == Some(true) && r.source != [0.0, 0.0]));
        assert!(m.preview_current);
        let commands = h.commands();
        let asked: Vec<_> = commands.iter().filter(|c| c["command"] == "heal_sources").map(|c| c["repairs"].as_array().unwrap().len()).collect();
        assert_eq!(asked, [0, 1], "the second sees the first");
        let last = commands.iter().rfind(|c| c["command"] == "render").unwrap();
        assert_eq!(last["repairs"].as_array().unwrap().len(), 2);

        // Undo goes back a stroke at a time; redo brings it back.
        let two = h.model().state.clone();
        h.edit(|m| m.perform_undo());
        assert_eq!((h.model().repairs().len(), h.model().selected_repair()), (1, None));
        h.edit(|m| m.perform_undo());
        h.idle();
        assert_eq!(h.model().state, plain);
        let commands = h.commands();
        assert!(commands.iter().rfind(|c| c["command"] == "render").unwrap()["repairs"].is_null(), "none, as before there were any");
        h.edit(|m| m.perform_redo());
        h.edit(|m| m.perform_redo());
        h.idle();
        assert_eq!(h.model().state, two);

        // Presses in a row of a size or an arrow key are one step.
        h.edit(|m| m.select_repair(Some(0)));
        let before = h.model().undo.undo.len();
        for _ in 0..3 {
            h.edit(|m| m.step_brush(true));
        }
        assert_eq!(h.model().undo.undo.len(), before + 1);
        assert!((h.model().repairs()[0].radius / two.repairs[0].radius - 1.15f64.powi(3)).abs() < 1e-3);
        for _ in 0..4 {
            h.edit(|m| m.nudge_repair(1.0 / 3072.0, 0.0));
        }
        assert_eq!(h.model().undo.undo.len(), before + 2);
        assert!((h.model().repairs()[0].points[0][0] - (0.5 + 4.0 / 3072.0)).abs() < 1e-5);
        h.edit(|m| m.perform_undo());
        h.edit(|m| m.perform_undo());
        assert_eq!(h.model().state, two);

        // Another source: another place, and it's the repair's alone.
        h.edit(|m| m.select_repair(Some(0)));
        h.edit(|m| m.another_source());
        h.idle();
        let moved = h.model().repairs()[0].clone();
        assert_ne!(moved.source, two.repairs[0].source);
        assert_eq!(moved.points, two.repairs[0].points);

        // A drag is one step, however many frames.
        let from = moved.clone();
        let before = h.model().undo.undo.len();
        h.edit(|m| m.begin_interaction());
        for i in 1..=5 {
            h.edit(|m| m.drag_repair(0, &from, 0.01 * i as f64, 0.0, false));
        }
        h.edit(|m| m.end_repair_drag(false));
        h.idle();
        assert_eq!(h.model().undo.undo.len(), before + 1);
        assert!((h.model().repairs()[0].points[0][0] - 0.55).abs() < 1e-5);
        assert_eq!(h.model().repairs()[0].source, from.source, "its source comes along");

        // Removing.
        h.edit(|m| m.remove_selected_repair());
        assert_eq!((h.model().repairs().len(), h.model().selected_repair()), (1, None));
        h.edit(|m| m.remove_all_repairs());
        h.idle();
        assert_eq!(h.model().state, plain);

        // Undo while a stroke waits for its source takes the stroke back.
        let steps = h.model().undo.undo.len();
        h.edit(|m| m.heal(&[[0.7, 0.7]]));
        h.edit(|m| m.perform_undo());
        h.idle();
        assert_eq!((h.model().repairs().len(), h.model().undo.undo.len()), (0, steps));

        // Another tab puts the tool down, and a launch doesn't pick it up.
        h.edit(|m| m.heal(&[[0.7, 0.7]]));
        h.idle();
        h.edit(|m| m.toggle_dust());
        assert!(h.model().shows_dust());
        let prefs = h.model().prefs.clone();
        assert_eq!(prefs.inspector_pane, "Retouch");
        assert_eq!(super::Model::new(prefs).pane(), Pane::Adjustments);
        h.edit(|m| m.show_pane(Pane::Adjustments));
        assert!(!h.model().shows_dust() && h.model().selected_repair().is_none());
        assert_eq!(h.model().repairs().len(), 1, "the work stays");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// `\` in Retouch: frames without the repairs over the photograph, the
    /// repaired picture untouched beneath and back at once, and no undo step.
    fn holding_before_shows_the_photograph_without_its_repairs() {
        use crate::model::Pane;
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let photo = h.photo.clone();
        h.open(&photo);
        h.edit(|m| m.show_pane(Pane::Retouch));
        h.edit(|m| m.hold_without_retouching(true));
        assert!(!h.model().without_retouching(), "nothing to leave out");
        h.edit(|m| m.heal(&[[0.5, 0.5]]));
        h.idle();
        for scale in [None, Some(0.25)] {
        crate::host::testing::set_fixed_scale(scale);
        let (state, picture) = (h.model().state.clone(), h.model().image.as_ref().unwrap().id);
        let steps = h.model().undo.undo.len();
        h.clear_logs();
        h.edit(|m| m.hold_without_retouching(true));
        h.run_until("the frame without", |m| m.original.is_some());
        assert_eq!(h.model().image.as_ref().unwrap().id, picture);
        assert!(h.commands().iter().all(|c| c["repairs"].is_null()));
        assert!(h.model().repairs().len() == 1 && h.model().without_retouching());
        h.edit(|m| m.hold_without_retouching(false));
        assert!(h.model().original.is_none() && h.model().image.as_ref().unwrap().id == picture);
        h.idle();
        let m = h.model();
        assert!(m.preview_current && m.original.is_none() && m.can_save());
        assert_eq!((&m.state, m.undo.undo.len()), (&state, steps));
        let commands = h.commands();
        assert_eq!(commands.iter().rfind(|c| c["command"] == "render").unwrap()["repairs"].as_array().unwrap().len(), 1);
        }
        // Another photograph opened while held starts with its own.
        h.edit(|m| m.hold_without_retouching(true));
        h.open(&photo);
        assert!(!h.model().without_retouching() && h.model().original.is_none());
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Repairs are the photograph's own: pasted edits leave each with what
    /// it has, the next photograph opens without, a duplicate keeps them,
    /// and they come back from the sidecar.
    fn repairs_stay_with_their_photograph() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-repairs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let photos: Vec<std::path::PathBuf> = ["a", "b"].iter().map(|n| dir.join(format!("{n}.png"))).collect();
        for photo in &photos {
            small.save(photo).unwrap();
        }
        let item = |i: usize| negs_library::Item::photo(&photos[i]);
        let stored = |i: usize| std::fs::read_to_string(negs_library::sidecar::sidecar_path(&photos[i])).ok();
        h.model().shelf.enabled = true;
        h.open(&photos[0]);
        h.idle();
        let film = other(&h.model().state.film);
        h.edit(|m| m.choose_film(film.clone()));
        h.edit(|m| m.show_pane(crate::model::Pane::Retouch));
        h.edit(|m| m.heal(&[[0.5, 0.5]]));
        h.idle();
        let repairs = h.model().repairs().to_vec();
        assert_eq!(repairs.len(), 1);

        // Copied, with everything there is to copy, onto b.
        h.edit(|m| m.copy_edits(None, None));
        h.open(&photos[1]);
        h.idle();
        assert!(h.model().repairs().is_empty() && h.model().selected_repair().is_none());
        h.edit(|m| m.paste_edits());
        h.idle();
        assert_eq!(h.model().state.film, film);
        assert!(h.model().repairs().is_empty());

        // Pasted onto a from b: the film changes, the repairs stay.
        h.edit(|m| m.choose_film(GOLD.into()));
        h.idle();
        h.edit(|m| m.copy_edits(None, None));
        h.open(&photos[0]);
        h.idle();
        assert_eq!(h.model().repairs(), repairs, "read back from the sidecar");
        h.edit(|m| m.paste_edits());
        h.idle();
        assert_eq!(h.model().state.film, GOLD);
        assert_eq!(h.model().repairs(), repairs);
        assert_eq!(h.model().library_item(), Some(item(0)));

        // A duplicate is the same photograph, repaired.
        h.edit(|m| m.duplicate_photos());
        h.idle();
        let a: serde_json::Value = serde_json::from_str(&stored(0).expect("a's sidecar")).unwrap();
        let variants = a["variants"].as_array().unwrap();
        assert_eq!(variants.len(), 2, "{a}");
        for variant in variants {
            assert_eq!(variant["edits"]["repairs"].as_array().map(Vec::len), Some(1), "{a}");
        }
        assert!(!stored(1).unwrap_or_default().contains("repairs"));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Dodge & Burn: a stroke makes an adjustment, the next adds to it, each
    /// is one undo step; every render carries them; `\` leaves them out with
    /// the repairs; Reset clears both; and they come back from the sidecar,
    /// copied only when asked.
    fn dodging_and_burning_paints_one_step_at_a_time() {
        use crate::dodge_burn::{Shape, Tool};
        use crate::model::retouch::RetouchTab;
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let dir = std::env::temp_dir().join(format!("negs-harness-burn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle);
        let photos: Vec<std::path::PathBuf> = ["a", "b"].iter().map(|n| dir.join(format!("{n}.png"))).collect();
        for photo in &photos {
            small.save(photo).unwrap();
        }
        h.model().shelf.enabled = true;
        h.open(&photos[0]);
        h.edit(|m| m.show_pane(crate::model::Pane::Retouch));
        h.edit(|m| m.show_retouch_tab(RetouchTab::DodgeBurn));
        assert!(h.model().dodging_and_burning() && !h.model().healing());
        h.edit(|m| m.heal(&[[0.5, 0.5]]));
        h.idle();
        assert!(h.model().repairs().is_empty(), "Heal isn't in the hand");

        let steps = h.model().undo.undo.len();
        h.edit(|m| m.paint(&[[0.2, 0.3], [0.6, 0.4]], false));
        h.idle();
        h.edit(|m| m.paint(&[[0.3, 0.6], [0.5, 0.6]], false));
        h.edit(|m| m.paint(&[[0.4, 0.35]], true));
        h.idle();
        let m = h.model();
        assert_eq!(m.adjustments().len(), 1);
        assert_eq!(m.adjustments()[0].label(), "Burn 0.5");
        let Shape::Brush { strokes } = &m.adjustments()[0].shape else { panic!("a brush") };
        assert_eq!((strokes.len(), strokes[2].erase), (3, true));
        assert_eq!(m.undo.undo.len(), steps + 3);
        let last = h.commands().iter().rfind(|c| c["command"] == "render").unwrap().clone();
        assert_eq!(last["dodge_burn"][0]["shape"]["strokes"].as_array().unwrap().len(), 3);
        h.edit(|m| m.perform_undo());
        h.idle();
        let Shape::Brush { strokes } = &h.model().adjustments()[0].shape else { panic!("a brush") };
        assert_eq!(strokes.len(), 2, "one stroke at a time");
        assert_eq!(h.model().selected_adjustment(), Some(0));

        // Keep to edges defaults off, only shows for brush, has its own undo
        // step, and Show mask fetches the real edge-following mask from the helper.
        assert!(h.model().burn_edges_shows() && !h.model().burn_edges());
        assert!(h.model().mask_map_key().is_none());
        h.edit(|m| m.set_burn_edges(true));
        assert!(h.model().burn_edges() && h.model().adjustments()[0].edges);
        assert_eq!(h.model().undo_title(), Some("Keep to Edges"));
        assert!(h.model().mask_map_key().is_some());
        h.edit(|m| m.toggle_mask());
        h.run_until("edge mask from helper", |m| {
            m.mask_map_key().is_some_and(|(k, _)| m.edge_mask_map().is_some_and(|map| map.key == k && !map.stops.is_empty()))
        });
        assert!(h.commands().iter().any(|c| c["command"] == "dodge_burn_mask"));
        h.edit(|m| m.toggle_mask());
        h.edit(|m| m.perform_undo());
        assert!(!h.model().adjustments()[0].edges, "Keep to edges undoes cleanly");
        h.edit(|m| m.set_burn_edges(true));
        h.idle();

        // D dodges it; N and a gradient make another, dodging as chosen.
        h.edit(|m| m.toggle_burn());
        assert_eq!(h.model().adjustments()[0].stops, -0.5);
        h.edit(|m| m.new_adjustment());
        h.edit(|m| m.choose_burn_tool(Tool::Gradient));
        assert!(!h.model().burn_edges_shows(), "Keep to edges is brush-only");
        h.edit(|m| {
            m.begin_interaction();
            let i = m.add_adjustment_live(Shape::Gradient { full: [0.5, 0.1], none: [0.5, 0.2] }).unwrap();
            m.shape_adjustment_live(i, Shape::Gradient { full: [0.5, 0.1], none: [0.5, 0.4] });
            m.end_adjustment_drag("Gradient");
        });
        h.idle();
        assert_eq!(h.model().adjustments().len(), 2);
        assert_eq!(h.model().adjustments()[1].label(), "Dodge 0.5");
        assert_eq!(h.model().undo_title(), Some("Gradient"));

        // `\`: without them, and the edit as it was after.
        h.clear_logs();
        h.edit(|m| m.hold_without_retouching(true));
        h.run_until("the frame without", |m| m.original.is_some());
        assert!(h.commands().iter().all(|c| c["dodge_burn"].is_null()));
        h.edit(|m| m.hold_without_retouching(false));
        h.idle();
        assert_eq!(h.model().adjustments().len(), 2);

        // Back from the sidecar; copied with the standard groups, not.
        let kept = h.model().adjustments().to_vec();
        h.edit(|m| m.copy_edits(None, None));
        h.open(&photos[1]);
        assert!(h.model().adjustments().is_empty() && h.model().selected_adjustment().is_none());
        h.edit(|m| m.paste_edits());
        h.idle();
        assert!(h.model().adjustments().is_empty(), "not in copied edits unless asked");
        h.open(&photos[0]);
        assert_eq!(h.model().adjustments(), kept, "read back from the sidecar");

        // Reset clears repairs and adjustments in one step.
        h.edit(|m| m.remove_all_retouching());
        h.idle();
        assert!(h.model().adjustments().is_empty());
        h.edit(|m| m.perform_undo());
        assert_eq!(h.model().adjustments(), kept);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// Photographs dragged to another folder: the open one is left for the
    /// next, edits arrive with them, ⌘Z and redo move them, the last one
    /// leaving closes it, and a copy leaves the originals.
    fn moving_and_copying_photographs_to_another_folder() {
        use negs_library::transfer::Kind;
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let root = std::env::temp_dir().join(format!("negs-harness-transfer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (from, to, copies) = (root.join("from"), root.join("to"), root.join("copies"));
        for folder in [&from, &to, &copies] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let (a, b) = (from.join("a.png"), from.join("b.png"));
        std::fs::copy(&h.photo, &a).unwrap();
        std::fs::copy(&h.photo, &b).unwrap();
        h.model().shelf.enabled = true;
        // The first is in the Library too, and stays in it.
        let imported = crate::imports::Imports { roots: [from.clone()].into(), photos: [a.clone()].into(), last: [a.clone()].into(), ..Default::default() };
        imported.save(&crate::imports::Imports::path()).unwrap();
        let in_library = || crate::imports::Imports::load(&crate::imports::Imports::path()).unwrap().photos;
        h.open(&a);
        h.edit(|m| m.library_key(super::library_map::LibraryKey::Rate(3)));
        // An edit still waiting for its save goes along.
        let shown = h.model().state.film.clone();
        let film = h.model().films().iter().map(|s| s.id.clone()).find(|id| *id != shown).unwrap();
        h.edit(|m| m.choose_film(&film));

        h.edit(|m| m.transfer_photos(std::slice::from_ref(&a), to.clone(), Kind::Move));
        assert!(h.model().source.as_deref() == Some(b.as_path()), "the next one opened");
        h.drain_until("the move", |m| !m.moving());
        h.idle();
        let moved = to.join("a.png");
        assert!(moved.exists() && !a.exists() && !negs_library::sidecar::sidecar_path(&a).exists());
        let sidecar = std::fs::read(negs_library::sidecar::sidecar_path(&moved)).expect("rated and edited");
        assert!(String::from_utf8_lossy(&sidecar).contains(&film));
        assert_eq!(h.model().shown_items().len(), 1);
        assert_eq!(h.model().undo_title(), Some("Move"));
        assert_eq!(in_library(), [moved.clone()].into());

        h.edit(|m| m.perform_undo());
        h.drain_until("the undo", |m| !m.moving());
        h.idle();
        assert!(a.exists() && !moved.exists());
        assert_eq!(std::fs::read(negs_library::sidecar::sidecar_path(&a)).unwrap(), sidecar);
        assert_eq!(h.model().shown_items().len(), 2);
        assert!(in_library() == imported.photos);
        h.edit(|m| m.perform_redo());
        h.drain_until("the redo", |m| !m.moving());
        h.idle();
        assert!(moved.exists() && !a.exists());

        // The last one: nothing is open, and Undo still brings them back.
        h.edit(|m| m.transfer_photos(std::slice::from_ref(&b), to.clone(), Kind::Move));
        h.drain_until("the last move", |m| !m.moving());
        h.idle();
        assert!(h.model().source.is_none() && h.model().shown_items().is_empty());
        h.edit(|m| m.perform_undo());
        h.drain_until("its undo", |m| !m.moving());
        h.idle();
        assert_eq!(h.model().source.as_deref(), Some(b.as_path()));

        // Back after another folder was the library.
        h.open(&moved);
        h.edit(|m| m.perform_undo());
        h.drain_until("the first undo again", |m| !m.moving());
        h.idle();
        assert!(a.exists() && !moved.exists());

        h.open(&a);
        h.edit(|m| m.transfer_photos(&[a.clone(), b.clone()], copies.clone(), Kind::Copy));
        h.drain_until("the copy", |m| !m.copying());
        h.idle();
        assert_eq!(h.model().source.as_deref(), Some(a.as_path()), "a copy changes nothing here");
        assert!(a.exists() && b.exists() && copies.join("a.png").exists() && copies.join("b.png").exists());
        assert_eq!(std::fs::read(negs_library::sidecar::sidecar_path(&copies.join("a.png"))).unwrap(), sidecar);
        drop(h);
        let _ = std::fs::remove_dir_all(&root);
    }
}

lifecycle_test! {
    /// An empty folder chosen in the folder panel: the grid is empty and
    /// nothing of the folder behind it can be acted on. It is all there again
    /// afterwards.
    fn an_empty_folder_hides_the_library_from_every_command() {
        use super::library_map::LibraryKey;
        use negs_library::transfer::Kind;
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let root = std::env::temp_dir().join(format!("negs-harness-browse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (from, empty) = (root.join("from"), root.join("empty"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&empty).unwrap();
        let (a, b) = (from.join("a.png"), from.join("b.png"));
        std::fs::copy(&h.photo, &a).unwrap();
        std::fs::copy(&h.photo, &b).unwrap();
        h.model().shelf.enabled = true;
        h.open(&a);
        h.model().shelf.in_grid = true;
        let open = h.model().library_item().unwrap();
        h.model().shelf.selection.select(&open);
        h.edit(|m| m.library_key(LibraryKey::Rate(3)));
        h.edit(|m| m.copy_edits(None, None));
        let shown = h.model().state.film.clone();
        let film = h.model().films().iter().map(|s| s.id.clone()).find(|id| *id != shown).unwrap();
        h.edit(|m| m.choose_film(&film));
        h.idle();
        let items = h.model().shown_items();
        h.edit(|m| m.shelf.selection.select_all(&items));
        assert_eq!(h.model().rating_targets().len(), 2);

        h.edit(|m| m.browse(empty.clone(), 0));
        h.idle();
        let files = || {
            let mut all: Vec<(std::path::PathBuf, Vec<u8>)> = std::fs::read_dir(&from).unwrap().map(|e| e.unwrap().path()).map(|p| (p.clone(), std::fs::read(&p).unwrap())).collect();
            all.sort();
            all
        };
        let before = (files(), h.model().state.clone());

        let m = h.model();
        assert!(m.shown_items().is_empty() && m.ordered_selection().is_empty());
        assert!(m.rating_targets().is_empty() && m.edit_targets().is_empty() && m.delete_targets().is_empty());
        assert!(m.export_targets().is_empty() && m.sheet_targets().is_empty() && m.rejected().is_empty());
        assert!(m.copy_source().is_none() && m.delete_question(&m.delete_targets()).is_none());
        assert!(!m.can_change_library() && !m.can_export() && !m.can_export_any() && !m.can_export_sheet() && !m.can_export_lut());
        assert!(!m.can_save() && !m.can_paste_edits() && !m.can_copy_edits() && !m.can_toggle_compare() && !m.can_show_original() && !m.can_heal());

        h.edit(|m| {
            let shown = m.shown_items();
            m.shelf.selection.select_all(&shown);
            m.library_key(LibraryKey::Rate(5));
            m.library_key(LibraryKey::Reject);
            m.paste_edits();
            m.paste_from_previous();
            m.reset_photo_edits();
            m.reset();
            m.duplicate_photos();
            m.choose_film(&shown_film(&before.1));
            m.rotate();
            m.flip();
            m.begin_crop();
            m.open_tray(false);
            m.auto_print_negative();
            m.toggle_compare(crate::compare::Origin::Grid);
            // Neither the edit nor the rating made before is undone.
            m.perform_undo();
            m.perform_redo();
            let all = m.shown_items().into_iter().map(|i| i.photo).collect::<Vec<_>>();
            assert!(!m.transfer_photos(&all, root.join("empty"), Kind::Move));
        });
        h.fire_timers(std::time::Duration::from_secs(3));
        h.idle();
        assert!(!h.model().cropping() && h.model().comparison().is_none());
        assert_eq!((files(), h.model().state.clone()), before);

        h.edit(|m| m.stop_browsing());
        assert_eq!(h.model().shown_items().len(), 2);
        assert_eq!(h.model().library_item().map(|i| i.photo), Some(a.clone()));
        assert_eq!(h.model().rating_targets().iter().map(|i| &i.photo).collect::<Vec<_>>(), [&a]);
        // Opening a photograph ends it too.
        h.edit(|m| m.browse(empty.clone(), 0));
        h.open(&b);
        assert!(!h.model().browsing());
        drop(h);
        let _ = std::fs::remove_dir_all(&root);
    }
}

/// A film other than the state's own.
fn shown_film(state: &crate::state::EditState) -> String {
    if state.film == "kodak_portra_400" { "kodak_gold_200".into() } else { "kodak_portra_400".into() }
}

lifecycle_test! {
    /// The sheet saves the settings as they were at New, whatever changes
    /// while it's open or before the helper answers, and the list knows that
    /// the file carries Prep (the tile's tag).
    fn a_new_preset_holds_the_settings_as_they_were_at_new() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        h.edit(|m| m.set("prep.highlights", serde_json::json!(-40)));
        h.idle();
        h.edit(|m| m.new_preset());
        h.edit(|m| m.set("prep.highlights", serde_json::json!(80)));
        h.idle();
        h.edit(|m| m.preset_sheet.as_mut().unwrap().toggle(crate::preset_sheet::Section::Prep));
        h.edit(|m| m.save_preset("Tone"));
        h.edit(|m| m.set("prep.highlights", serde_json::json!(55)));
        h.idle();
        let tone = h.model().presets[0].clone();
        let state: serde_json::Value = serde_json::from_slice(&std::fs::read(&tone.path).unwrap()).unwrap();
        assert_eq!((tone.name().as_str(), state["prep"]["highlights"].as_f64()), ("Tone", Some(-40.0)));
        assert!(matches!(h.model().preset_status.get(&tone), Some(crate::presets::Status::Valid { prep: true, .. })));
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

lifecycle_test! {
    /// A Presets panel remembered from the last launch lists the folder,
    /// which opening it would.
    fn a_remembered_presets_panel_lists_the_folder_at_launch() {
        let folder = crate::presets::Library::default().folder;
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Kept.json"), "{}").unwrap();
        let mut prefs = harness::prefs(false);
        prefs.inspector_pane = "Presets".into();
        let Some(mut h) = Harness::start(prefs) else { return };
        h.idle();
        assert_eq!(h.model().presets.iter().map(|p| p.name()).collect::<Vec<_>>(), ["Kept"]);
    }
}

lifecycle_test! {
    /// A pasted preset link goes through the importer a file does: the same
    /// checks, names and messages. Copy link makes such a link.
    fn a_pasted_preset_link_is_imported_as_a_file_is() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        let text = r#"{"simulation": {"film_stock": "kodak_portra_400", "print_paper": "kodak_portra_endura"},
            "couplers": {"langmuir_donor_k_rgb": [Infinity, 1.0, 1.0]}}"#;
        let link = crate::preset_link::encode("Warm: roll", text).unwrap();
        for _ in 0..2 {
            h.edit(|m| m.paste_preset_link(Some(&format!("Try this {link} today"))));
            h.idle();
        }
        let names: Vec<String> = h.model().presets.iter().map(|p| p.name()).collect();
        assert_eq!(names, ["Warm roll", "Warm roll 2"]);
        assert_eq!(h.model().status, "Imported 1 preset");
        assert_eq!(h.model().pane(), crate::model::Pane::Presets);
        assert!(h.model().notice.is_none(), "{:?}", h.model().notice);
        let first = h.model().presets[0].clone();
        assert_eq!(std::fs::read_to_string(&first.path).unwrap(), text);

        // Copy link holds the file as it is, under its name.
        let copied = h.edit(|m| m.preset_link(&first)).unwrap();
        let (name, held) = crate::preset_link::decode(crate::preset_link::find(&copied).unwrap()).unwrap();
        assert_eq!((name.as_str(), held.as_str()), ("Warm roll", text));
        assert_eq!(h.model().status, "Copied link to “Warm roll”");

        // What the engine refuses, a bad link and no link add nothing.
        let refused = crate::preset_link::encode("Not one", "[]").unwrap();
        h.edit(|m| m.paste_preset_link(Some(&refused)));
        h.idle();
        let (lead, why) = h.model().notice.take().expect("a notice");
        assert_eq!(lead, "No presets were imported.");
        assert!(why.starts_with("Not one: "), "{why}");
        h.edit(|m| m.paste_preset_link(Some("https://getnegs.com/try/#preset=AQ")));
        assert_eq!(h.model().notice.take().expect("a notice").1, "This preset link is damaged or incomplete.");
        for clipboard in [None, Some("some text")] {
            h.edit(|m| m.paste_preset_link(clipboard));
            assert_eq!(h.model().notice.take().expect("a notice").0, "There’s no preset link on the clipboard.");
        }
        assert_eq!(h.model().presets.len(), 2);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
    }
}

// MARK: Stepping through photographs (issue #40)

/// A folder of `count` photographs large enough for a screen frame (4200 ×
/// 2800), with the library on and the stores ready. `name` keeps it apart.
fn roll(h: &mut Harness, name: &str, count: usize) -> (std::path::PathBuf, Vec<std::path::PathBuf>) {
    crate::edited_store::thumbnails().set_engine(Some("harness-engine".into()));
    crate::edited_store::renders().set_engine(Some("harness-engine".into()));
    let dir = std::env::temp_dir().join(format!("negs-harness-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let large = image::open(&h.photo).unwrap().resize_exact(4200, 2800, image::imageops::FilterType::Nearest).to_rgb8();
    let paths: Vec<_> = (0..count).map(|n| dir.join(format!("p{n}.png"))).collect();
    let file = std::io::BufWriter::new(std::fs::File::create(&paths[0]).unwrap());
    let encoder = image::codecs::png::PngEncoder::new_with_quality(file, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Sub);
    image::ImageEncoder::write_image(encoder, large.as_raw(), 4200, 2800, image::ExtendedColorType::Rgb8).unwrap();
    for path in &paths[1..] {
        std::fs::copy(&paths[0], path).unwrap();
    }
    h.model().shelf.enabled = true;
    (dir, paths)
}

/// The photographs a helper command was for, by name, in order.
fn inputs(commands: &[serde_json::Value], command: &str) -> Vec<String> {
    commands.iter().filter(|c| c["command"] == command).map(|c| super::file_name(std::path::Path::new(c["input"].as_str().unwrap_or_default()))).collect()
}

lifecycle_test! {
    /// A request nobody wants by its turn never reaches the helper, and says so.
    fn a_superseded_request_is_never_sent() {
        let Some(mut h) = Harness::start(harness::prefs(false)) else { return };
        h.clear_logs();
        let engine = h.model().engine.clone().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        for wanted in [false, true] {
            let sender = sender.clone();
            engine.request_while(serde_json::json!({"command": "catalog"}), std::time::Duration::from_secs(60), move || wanted, move |r| {
                let _ = sender.send(r.map_err(|e| e.is::<crate::engine::Superseded>()));
            });
        }
        assert!(matches!(receiver.recv().unwrap(), Err(true)));
        assert!(receiver.recv().unwrap().is_ok());
        h.idle();
        assert_eq!(h.command_names(), ["catalog"]);
    }
}

lifecycle_test! {
    /// Issue #40: with the key held down, the photographs passed aren't
    /// decoded, matched or developed; the one stopped at is.
    fn photographs_passed_quickly_are_not_developed() {
        for matched in [false, true] {
            let Some(mut h) = Harness::start(harness::prefs(matched)) else { return };
            let (dir, paths) = roll(&mut h, &format!("passed-{matched}"), 7);
            h.open(&paths[0]);
            h.clear_logs();
            for _ in 0..6 {
                h.edit(|m| m.step_photo(1));
                // The posted tasks run between two key repeats.
                while h.step() {}
            }
            assert_eq!(h.model().source.as_ref(), Some(&paths[6]));
            assert_eq!(h.model().badge(), None, "nothing says Developing over what's only passed");
            h.idle();
            let m = h.model();
            assert!(m.preview_current && m.image.is_some() && !m.brightness_match_pending());
            let commands = h.commands();
            let decoded = inputs(&commands, "thumbnail");
            let developed = inputs(&commands, "render");
            // The first step may start: it isn't known to be passed yet.
            let expected = |names: &[String]| names.iter().all(|n| n == "p1.png" || n == "p6.png") && names.iter().filter(|n| *n == "p1.png").count() <= 1;
            assert!(expected(&decoded) && expected(&developed), "matched {matched}: decoded {decoded:?}, developed {developed:?}");
            assert_eq!(developed.iter().filter(|n| *n == "p6.png").count(), 2, "at screen size, then whole: {developed:?}");
            assert!(h.errors.is_empty(), "{:?}", h.errors);
            drop(h);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

lifecycle_test! {
    /// A photograph opens on a develop at screen size, then the whole one,
    /// the same as without it. Going back to one shows its develop at once,
    /// with no tag, and develops it whole only once it's been looked at.
    fn a_photograph_opens_at_screen_size_and_is_there_when_gone_back_to() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let (dir, paths) = roll(&mut h, "screen", 2);
        h.clear_logs();
        h.open(&paths[0]);
        let kinds: Vec<_> = h.renders().iter().map(|r| r.kind).collect();
        assert_eq!(kinds, [FrameKind::Quick, FrameKind::Settled]);
        let renders: Vec<_> = h.commands().into_iter().filter(|c| c["command"] == "render").collect();
        assert_eq!((renders[0]["screen_side"].as_u64(), renders[1].get("screen_side")), (Some(2560), None));
        let m = h.model();
        assert_eq!(m.image.as_ref().map(|p| (p.width, p.height)), Some((4200, 2800)));
        let whole = pixels(m);

        // Straight back: nothing is read or developed for it to show.
        h.open(&paths[1]);
        h.clear_logs();
        h.edit(|m| m.open(&paths[0]));
        let m = h.model();
        assert!(m.shows_exact_screen() && m.stand_in.is_none() && m.badge().is_none());
        assert_eq!(m.placeholder_size, crate::crop::Size::new(4200.0, 2800.0));
        while h.step() {}
        assert!(h.command_names().is_empty(), "looked at first: {:?}", h.command_names());
        h.idle();
        assert_eq!(h.renders().iter().map(|r| r.kind).collect::<Vec<_>>(), [FrameKind::Settled], "whole at once");
        assert!(pixels(h.model()) == whole, "the same develop");

        // From disk, as in another session.
        h.open(&paths[1]);
        h.model().forget_screens();
        h.edit(|m| m.open(&paths[0]));
        assert!(!h.model().shows_exact_screen() && h.model().badge().is_none());
        h.run_until("its kept develop", |m| m.shows_exact_screen());
        // An edit doesn't wait, and what shows is no longer its develop.
        // (On a busy machine the read can outlast the hold, and the develop
        // under way since is then the edit's first frame.)
        let held = h.model().develop_hold.is_some();
        h.clear_logs();
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(0.5)));
        let m = h.model();
        assert!(m.develop_hold.is_none() && !m.shows_exact_screen());
        h.idle();
        assert!(h.model().preview_current);
        if held {
            assert_eq!(h.renders().iter().map(|r| r.kind).collect::<Vec<_>>(), [FrameKind::Quick, FrameKind::Settled]);
        }
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// The next photographs are developed while one is looked at, in a
    /// helper of their own, exactly as opening them would: each then shows
    /// at once. One opened while it's under way is waited for, not
    /// developed twice.
    fn the_next_photographs_are_ready_when_stepped_to() {
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        let (dir, paths) = roll(&mut h, "ahead", 6);
        // What opening p1 shows first, developed on its own.
        h.open(&paths[1]);
        let item = h.model().library_item().unwrap();
        let (key, _) = h.model().kept_key(&item).unwrap();
        h.model().forget_screens();
        h.edit(|m| m.open(&paths[1]));
        h.run_until("its first frame", |m| m.image.is_some() || m.shows_exact_screen());
        h.idle();
        crate::edited_store::renders().remove_all();
        h.model().forget_screens();
        h.model().kept = None;
        h.edit(|m| m.open(&paths[1]));
        h.run_until("its screen frame", |m| m.image.is_some());
        let opened = pixels(h.model());
        h.idle();

        h.model().kept = None;
        h.model().forget_screens();
        crate::edited_store::renders().remove_all();
        crate::edited_store::thumbnails().remove_all();
        crate::host::testing::set_fixed_reach(Some(crate::host::Reach { ahead: 2, behind: 1, bytes: 0 }));
        h.open(&paths[0]);
        let commands = h.model().ahead.commands();
        assert_eq!(inputs(&commands, "render"), ["p1.png", "p2.png"]);
        let ready = h.model().ahead.screen(&key).expect("p1 is ready");
        assert_eq!((ready.picture.width, ready.size), (2560, crate::crop::Size::new(4200.0, 2800.0)));
        assert!(ready.picture.with_pixels(|p| p == opened).unwrap(), "the frame opening it shows");
        let (thumbnail, _) = h.model().filed_key(crate::edited_store::thumbnails(), &item).unwrap();
        h.run_until("its thumbnail filed", |_| crate::edited_store::thumbnails().contains(&thumbnail));
        h.run_until("filed for another session", |_| crate::edited_store::renders().contains(&key));

        h.clear_logs();
        h.edit(|m| m.step_photo(1));
        assert!(h.model().shows_exact_screen() && h.model().badge().is_none());
        h.idle();
        let m = h.model();
        assert!(m.preview_current && !m.brightness_match_pending());
        assert_eq!(h.command_names(), ["render"], "its match was solved ahead");
        assert_eq!(inputs(&h.model().ahead.commands(), "render"), ["p1.png", "p2.png", "p3.png"]);

        // Opened while it's being developed ahead.
        h.edit(|m| m.step_photo(1));
        h.run_until("p4 under way", |m| m.ahead.commands().iter().any(|c| c["input"].as_str().is_some_and(|i| i.ends_with("p4.png"))));
        h.clear_logs();
        h.edit(|m| m.open(&paths[4]));
        assert!(h.model().develop_hold.is_some());
        h.run_until("its develop ahead", |m| m.shows_exact_screen());
        h.idle();
        assert_eq!(inputs(&h.commands(), "render"), ["p4.png"], "only whole");
        assert_eq!(inputs(&h.model().ahead.commands(), "render").iter().filter(|n| *n == "p4.png").count(), 1);

        // One is decoded at a time: the next photograph while the open one's
        // screen frame shows, then the open one whole.
        let only = |h: &mut Harness, ready: usize| {
            h.idle();
            h.model().kept = None;
            h.model().source = None;
            let item = negs_library::Item::photo(paths[ready].clone());
            let (key, _) = h.model().kept_key(&item).unwrap();
            let screen = h.model().ahead.screen(&key).unwrap();
            h.model().forget_screens();
            crate::edited_store::renders().remove_all();
            h.model().ahead.keep(key, screen);
            h.model().ahead.commands().len()
        };
        let sent = only(&mut h, 3);
        h.edit(|m| m.open(&paths[3]));
        h.run_until("p3 whole", |m| m.image.is_some());
        assert_eq!(inputs(&h.model().ahead.commands()[sent..], "render").len(), 1, "the next one first");
        // Zoomed into, it doesn't wait.
        let sent = only(&mut h, 3);
        h.model().set_zoomed(true);
        h.edit(|m| m.open(&paths[3]));
        assert!(h.model().shows_exact_screen());
        h.run_until("p3 whole", |m| m.image.is_some());
        assert_eq!(inputs(&h.model().ahead.commands()[sent..], "render").len(), 0, "the open one first");
        h.model().set_zoomed(false);
        h.idle();
        crate::host::testing::set_fixed_reach(None);
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// Ticket 61: a RAW never developed opens on a quick view of its look,
    /// which is kept nowhere; its match and develop are those it gets
    /// without one. Set `NEGS_TEST_RAWS` to a folder with three RAWs that
    /// Apple RAW 9 takes.
    fn a_new_raw_opens_on_a_quick_view_of_its_look() {
        let Some(folder) = std::env::var_os("NEGS_TEST_RAWS").map(std::path::PathBuf::from) else {
            eprintln!("skipped: set NEGS_TEST_RAWS");
            return;
        };
        let Some(mut h) = Harness::start(harness::prefs(true)) else { return };
        if !h.model().has_first_view(std::path::Path::new("photo.nef")) {
            eprintln!("skipped: no Apple RAW here");
            return;
        }
        assert!(!h.model().has_first_view(std::path::Path::new("photo.png")));
        crate::host::testing::set_fixed_reach(Some(crate::host::Reach::default()));
        crate::edited_store::thumbnails().set_engine(Some("harness-engine".into()));
        crate::edited_store::renders().set_engine(Some("harness-engine".into()));
        let dir = std::env::temp_dir().join(format!("negs-harness-first-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut raws: Vec<_> = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path()).filter(|p| super::is_raw(p)).collect();
        raws.sort();
        let paths: Vec<_> = raws.iter().take(3).map(|raw| {
            let path = dir.join(raw.file_name().unwrap());
            std::fs::copy(raw, &path).unwrap();
            path
        }).collect();
        h.model().shelf.enabled = true;
        let first_views = |commands: &[serde_json::Value]| commands.iter().filter(|c| c["first_view"] == true).map(|c| c["command"].as_str().unwrap().to_owned()).collect::<Vec<_>>();

        // Shown before anything of the photograph itself is asked for.
        h.clear_logs();
        h.edit(|m| m.open(&paths[0]));
        h.run_until("its first view", |m| m.first_view_shown);
        assert_eq!(h.command_names(), ["thumbnail", "place_exposure", "render"]);
        assert_eq!(first_views(&h.commands()).len(), 3);
        let m = h.model();
        let view = m.placeholder.clone().unwrap();
        assert_eq!(view.width.max(view.height), 2560);
        assert!(m.image.is_none() && !m.preview_current && !m.shows_exact_screen() && m.brightness_match_pending());
        assert!(m.ahead.screen(&m.screen_key.clone().unwrap()).is_none(), "not its develop");
        // Its own develop follows, from the photograph's own match.
        h.idle();
        assert_eq!(h.command_names()[3..], ["thumbnail", "place_exposure", "render", "render"]);
        assert_eq!(first_views(&h.commands()).len(), 3);
        assert_eq!(h.renders().iter().map(|r| r.kind).collect::<Vec<_>>(), [FrameKind::Quick, FrameKind::Settled]);
        let m = h.model();
        assert!(m.preview_current && !m.brightness_match_pending());
        let (whole, solved) = (pixels(m), m.state.brightness_match.clone());

        // As without one.
        h.open(&paths[1]);
        let item = negs_library::Item::photo(paths[0].clone());
        let (key, _) = h.model().kept_key(&item).unwrap();
        h.run_until("its develop filed", |_| crate::edited_store::renders().contains(&key));
        crate::edited_store::renders().remove_all();
        h.model().forget_screens();
        // A stamp of its own: the match isn't read from the cache.
        h.model().match_engine.as_mut().unwrap().2 = "another engine".into();
        let capabilities = h.model().catalog["capabilities"].clone();
        h.model().catalog["capabilities"]["first_view"] = serde_json::json!(false);
        h.clear_logs();
        h.open(&paths[0]);
        assert!(first_views(&h.commands()).is_empty());
        assert!(h.command_names().contains(&"place_exposure".to_owned()), "solved again");
        assert_eq!(h.model().state.brightness_match, solved);
        assert!(pixels(h.model()) == whole, "the same develop");
        h.model().catalog["capabilities"] = capabilities;

        // Gone back to, it shows its develop: no first view again.
        h.open(&paths[1]);
        h.clear_logs();
        h.open(&paths[0]);
        assert!(first_views(&h.commands()).is_empty());

        // An edit ends it: what it would show is no longer the look.
        h.clear_logs();
        h.edit(|m| m.open(&paths[2]));
        h.run_until("its first view starts", |m| m.making_first_view());
        h.edit(|m| m.set("camera.exposure_compensation_ev", serde_json::json!(0.5)));
        assert!(!h.model().making_first_view());
        h.idle();
        let m = h.model();
        assert!(!m.first_view_shown && m.preview_current && !m.brightness_match_pending());
        assert!(!first_views(&h.commands()).contains(&"render".to_owned()));

        // Left, it never shows on the next one.
        crate::edited_store::renders().remove_all();
        h.model().forget_screens();
        h.edit(|m| m.open(&paths[1]));
        h.run_until("its first view starts", |m| m.making_first_view());
        h.edit(|m| m.open(&paths[0]));
        assert!(!h.model().making_first_view() && !h.model().first_view_shown);
        h.idle();
        assert!(h.model().preview_current && pixels(h.model()) == whole);

        // Opened while it's being developed ahead, it doesn't wait for that
        // to show; that one's its develop, and ends the view.
        crate::edited_store::renders().remove_all();
        h.model().forget_screens();
        crate::host::testing::set_fixed_reach(Some(crate::host::Reach { ahead: 2, behind: 0, bytes: 0 }));
        h.clear_logs();
        h.edit(|m| m.open(&paths[1]));
        h.run_until("p2 under way ahead", |m| m.ahead.commands().iter().any(|c| c["input"].as_str() == paths[2].to_str()));
        let (key, _) = h.model().kept_key(&negs_library::Item::photo(paths[2].clone())).unwrap();
        assert!(h.model().ahead.develops(&key));
        // With nothing else being decoded, its own decode ran beside its view.
        let beside = |commands: Vec<serde_json::Value>| commands.iter().filter(|c| c["whole_beside"] == true).count();
        assert_eq!(beside(h.commands()), 1);
        h.clear_logs();
        h.edit(|m| m.open(&paths[2]));
        h.run_until("its first view starts", |m| m.making_first_view());
        assert!(h.model().develop_hold.is_some() && h.model().developing_ahead());
        h.run_until("its develop ahead", |m| m.shows_exact_screen());
        assert!(!h.model().making_first_view());
        h.idle();
        assert_eq!(beside(h.commands()), 0, "that would be a third decode at once");
        assert_eq!(h.renders().iter().map(|r| r.kind).collect::<Vec<_>>(), [FrameKind::Settled], "only whole");
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        crate::host::testing::set_fixed_reach(None);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// MARK: Without a film

/// Two photographs in a library whose new ones have no film; tiles on or off.
fn without_film(name: &str, previews: bool) -> Option<(Harness, std::path::PathBuf, [std::path::PathBuf; 2])> {
    let mut prefs = harness::prefs(true);
    prefs.previews = previews;
    prefs.library.new_photos_without_film = true;
    let mut h = Harness::start(prefs)?;
    crate::edited_store::thumbnails().set_engine(Some("harness-engine".into()));
    crate::edited_store::renders().set_engine(Some("harness-engine".into()));
    let dir = std::env::temp_dir().join(format!("negs-harness-no-film-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let small = image::open(&h.photo).unwrap().resize_exact(600, 400, image::imageops::FilterType::Triangle);
    let paths = ["a.png", "b.png"].map(|n| dir.join(n));
    for path in &paths {
        small.save(path).unwrap();
    }
    h.model().shelf.enabled = true;
    h.clear_logs();
    Some((h, dir, paths))
}

lifecycle_test! {
    /// Without a film a photograph shows the camera's picture: the helper is
    /// asked nothing, only a film can be chosen, and nothing is saved. The
    /// film develops it; Undo and Reset bring the camera's picture back.
    fn a_photograph_without_a_film_waits_for_one() {
        let Some((mut h, dir, [a, b])) = without_film("waits", false) else { return };
        let sidecar = negs_library::sidecar::sidecar_path(&a);
        h.open(&a);
        h.fire_timers(std::time::Duration::from_secs(1));
        h.idle();
        assert_eq!(h.command_names(), [""; 0], "nothing decoded or developed");
        let m = h.model();
        assert!(m.shows_camera_picture() && m.image.is_none() && m.badge().is_none() && m.render_idle());
        assert!(m.histogram.is_some(), "the camera picture's");
        assert_eq!(m.placeholder_size, crate::crop::Size::new(600.0, 400.0));
        assert_eq!((m.film_name().as_str(), m.can_export(), m.can_save(), m.can_open_tray(true)), ("No film", false, false, false));
        let before = m.state.clone();
        h.edit(|m| {
            m.set("prep.contrast", serde_json::json!(0.4));
            m.turn(true);
            m.begin_crop();
            m.choose_paper("kodak_ektacolor_edge");
            m.set_border(|b| b.enabled = true, "Change Border");
            m.balance_print();
            m.reset();
        });
        assert!(h.model().state == before && !h.model().cropping() && h.model().undo_title().is_none(), "locked");
        h.open(&b);
        h.open(&a);
        assert_eq!(h.command_names(), [""; 0]);
        assert!(!sidecar.exists());

        // The film the settings hold a place with is a choice like any other.
        let film = h.model().state.film.clone();
        h.edit(|m| m.choose_film(&film));
        assert_eq!(h.model().badge(), Some("Developing"));
        h.idle();
        let m = h.model();
        assert!(m.preview_current && m.image.is_some() && m.can_export() && !m.brightness_match_pending());
        assert_eq!(m.undo_title(), Some("Change Film"));
        h.edit(|m| m.library_save());
        assert!(sidecar.exists());

        h.clear_logs();
        h.edit(|m| m.perform_undo());
        assert!(h.model().shows_camera_picture(), "back at once");
        h.idle();
        assert_eq!(h.command_names(), [""; 0]);
        h.edit(|m| m.library_save());
        assert!(!sidecar.exists(), "no edits again");
        h.edit(|m| m.perform_redo());
        h.idle();
        assert!(h.model().preview_current && h.model().image.is_some());
        h.edit(|m| m.reset_photo_edits());
        h.idle();
        assert!(h.model().shows_camera_picture() && !sidecar.exists());
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// Its films' tiles: the photograph is decoded and matched once they're
    /// looked at, not before. Esc goes back to no film; the one kept is one
    /// undo step from none.
    fn the_films_of_a_photograph_without_one_are_matched_when_looked_at() {
        let Some((mut h, dir, [a, _])) = without_film("tiles", true) else { return };
        h.open(&a);
        assert_eq!(h.command_names(), [""; 0]);
        h.edit(|m| m.open_tray(false));
        assert_eq!(h.model().tray_current(false, false), "");
        h.run_until("a tile", |m| m.previews.requests > 1);
        let names = h.command_names();
        assert_eq!(names.iter().filter(|n| *n == "place_exposure").count(), 1, "{names:?}");
        assert!(!names.contains(&"render".to_owned()), "{names:?}");
        let m = h.model();
        assert!(m.state.undeveloped && m.state.brightness_match.as_ref().unwrap().ev.is_some());
        assert!(m.shows_camera_picture());
        h.edit(|m| m.step_tray(1));
        assert!(!h.model().state.undeveloped);
        assert_eq!(h.model().tray_before_name().as_deref(), Some("no film"));
        h.run_until("its develop", |m| m.image.is_some());
        h.edit(|m| m.end_tray(false));
        assert!(h.model().shows_camera_picture() && h.model().undo_title().is_none());
        h.edit(|m| m.open_tray(false));
        h.edit(|m| m.try_stock(PORTRA));
        h.edit(|m| m.end_tray(true));
        let m = h.model();
        assert_eq!((m.state.film.as_str(), m.undo_title()), (PORTRA, Some("Change Film")));
        h.idle();
        assert!(h.model().preview_current);
        h.edit(|m| m.perform_undo());
        assert!(h.model().shows_camera_picture());
        h.idle();
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

lifecycle_test! {
    /// Export, contact sheets and Lightroom take the photographs with a
    /// film, and say how many have none. Settings' None and back is followed
    /// by the open photograph.
    fn photographs_without_a_film_are_left_out_of_exports() {
        let Some((mut h, dir, [a, b])) = without_film("exports", false) else { return };
        h.open(&a);
        h.edit(|m| m.choose_film(PORTRA));
        h.idle();
        h.open(&b);
        h.edit(|m| {
            m.shelf.in_grid = true;
            let shown = m.shown_items();
            m.shelf.selection.select_all(&shown);
        });
        let m = h.model();
        let only = [negs_library::Item::photo(a.clone())];
        assert_eq!((m.export_targets().as_slice(), m.export_left_out()), (&only[..], 1));
        assert_eq!((m.sheet_targets().as_slice(), m.sheet_left_out()), (&only[..], 1));
        assert_eq!(m.export_title(), "Export Photograph…");
        assert!(m.kept_key(&only[0]).is_some());
        assert!(m.kept_key(&negs_library::Item::photo(b.clone())).is_none(), "nothing to develop ahead or file");
        assert_eq!(m.compared_stocks(&negs_library::Item::photo(b.clone())), ("No film".into(), None));
        h.edit(|m| m.shelf.in_grid = false);

        // The film before None comes back with it.
        let (film, _) = h.model().new_photo_stocks();
        h.edit(|m| m.set_new_photos_without_film(false));
        h.idle();
        let m = h.model();
        assert!(!m.state.undeveloped && m.state.film == film && m.preview_current);
        assert_eq!(m.export_left_out(), 0);
        h.edit(|m| m.set_new_photos_without_film(true));
        h.idle();
        assert!(h.model().shows_camera_picture());
        h.edit(|m| m.set_new_photo_film(PORTRA));
        h.idle();
        let m = h.model();
        assert!(!m.new_photos_without_film() && m.state.film == PORTRA && m.preview_current);
        assert!(!negs_library::sidecar::sidecar_path(&b).exists());
        assert!(h.errors.is_empty(), "{:?}", h.errors);
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
