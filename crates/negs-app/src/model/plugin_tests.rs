//! Exercise the real async plugin client and tray with a tiny local worker.
use super::harness::lifecycle_test;
use super::*;
use crate::host::testing;

fn wait_for(model: &mut Model, ready: impl Fn(&Model) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready(model) {
        assert!(Instant::now() < deadline, "timed out, frames {:?}, error {:?}", model.frame_log, model.develop_error);
        if !testing::run_posted(model) {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

lifecycle_test! {
    fn plugin_tray_prioritizes_visible_tiles_and_reuses_looks_until_reload() {
        let dir = crate::plugin::plugins_dir().join("mock");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.json"), br#"{
            "id":"mock", "name":"Mock", "executable":"/usr/bin/env",
            "args":["python3","worker.py"], "extensions":["nef"]
        }"#).unwrap();
        std::fs::write(dir.join("worker.py"), r#"
import json, sys
for line in sys.stdin:
    r = json.loads(line)
    if r["command"] in ("catalog", "reload_catalog"):
        out = dict(id="mock", name="Mock", default_profile="a",
                   profiles=[dict(id=p, name=p, group="Test") for p in "abcd"])
        sys.stdout.buffer.write((json.dumps(dict(id=r["id"], result=out)) + "\n").encode("utf-8"))
        sys.stdout.buffer.flush()
    else:
        with open("requests", "a") as log:
            print(r["command"], r["profile"], r.get("quality"), file=log)
        frame = bytes([ord(r["profile"]), 0, 0] * 48)
        out = dict(width=8, height=6, channels=3, bytes=len(frame), photo_width=6000, photo_height=4000)
        sys.stdout.buffer.write((json.dumps(dict(id=r["id"], result=out)) + "\n").encode("utf-8"))
        sys.stdout.buffer.write(frame)
        sys.stdout.buffer.flush()
"#).unwrap();
        testing::clear();
        testing::set_fixed_scale(Some(0.25));
        let mut m = Model::new(Preferences { previews: true, ..Default::default() });
        m.ready = true;
        m.source = Some(dir.join("photo.nef"));
        m.state.undeveloped = false;
        m.state.developer = Some(state::Developer { plugin: "mock".into(), profile: "a".into(), params: json!({}) });
        m.ensure_plugin_catalog("mock");
        wait_for(&mut m, |m| m.preview_current);
        let first = m.image.as_ref().unwrap().id;
        m.open_tray(false);
        m.pump_tray_previews(&["c", "d"]);
        m.pump_tray_previews(&["a", "b"]);
        let tile = |id: &str| Target::Stock { id: id.into(), paper: false };
        assert_eq!(m.previews.external_in_flight, [Some(tile("c")), Some(tile("d"))]);
        wait_for(&mut m, |m| m.previews.external_in_flight.iter().all(Option::is_none));
        assert!(m.previews.thumb(&tile("c")).unwrap().image.is_some());

        m.try_stock("b");
        wait_for(&mut m, Model::shows_quick_frame);
        assert!(m.previews_may_render());
        assert!(!m.pending_render);
        m.try_stock("a");
        assert_eq!(m.shown_trial().unwrap().picture.id, first);
        wait_for(&mut m, |m| m.preview_current);
        assert_eq!(m.image.as_ref().unwrap().id, first);
        let requests = || std::fs::read_to_string(dir.join("requests")).unwrap();
        assert_eq!(requests().matches("render a ").count(), 2);
        assert!(!requests().contains("render b high"));

        m.try_stock("b");
        wait_for(&mut m, Model::shows_quick_frame);
        m.pump_tray_previews(&["a", "b"]);
        let retired = m.plugins.thumb_client(0, "mock").unwrap();
        m.end_tray(true);
        assert!(m.pending_render);
        assert!(!Arc::ptr_eq(&retired, &m.plugins.thumb_client(0, "mock").unwrap()));
        assert!(m.previews.thumb(&tile("c")).unwrap().image.is_some());
        wait_for(&mut m, |m| m.preview_current);
        assert_eq!(requests().matches("render b preview").count(), 1);
        assert_eq!(requests().matches("render b high").count(), 1);

        m.open_tray(false);
        wait_for(&mut m, |m| m.previews.external_in_flight.iter().all(Option::is_none));
        m.pump_tray_previews(&["a", "b"]);
        assert_eq!(m.previews.external_in_flight, [Some(tile("a")), Some(tile("b"))]);
        wait_for(&mut m, |m| m.previews.external_in_flight.iter().all(Option::is_none));
        m.try_stock("c");
        wait_for(&mut m, Model::shows_quick_frame);
        let horizon = Instant::now() + Duration::from_secs(1);
        while testing::run_timer(&mut m, horizon) {}
        wait_for(&mut m, |m| m.preview_current);
        assert_eq!(requests().matches("render c high").count(), 1);

        // Return to C after D was dispatched, before processing its reply.
        let settled = m.image.as_ref().unwrap().id;
        let shown = m.frame_log.len();
        m.try_stock("d");
        wait_for(&mut m, |m| m.rendering);
        m.try_stock("c");
        assert_eq!(m.shown_trial().unwrap().picture.id, settled);
        wait_for(&mut m, |m| m.preview_current);
        assert_eq!(m.frame_log.len(), shown + 1);
        assert_eq!(m.image.as_ref().unwrap().id, settled);

        m.reload_plugin_catalog("mock");
        wait_for(&mut m, Model::shows_quick_frame);
        assert!(m.previews.thumb(&tile("c")).is_none());
        assert_eq!(requests().matches("render c preview").count(), 2);
        m.plugins.stop_all();
    }
}

#[cfg(unix)]
lifecycle_test! {
    fn plugin_mixed_compare_and_incompatible_paste_use_each_items_own_developer() {
        use crate::compare::Origin;
        use negs_library::Item;
        let dir = crate::plugin::plugins_dir().join("mock");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("plugin.json"), br#"{
            "id":"mock", "name":"Mock", "executable":"/usr/bin/env",
            "args":["python3","worker.py"], "extensions":["png"]
        }"#).unwrap();
        std::fs::write(dir.join("worker.py"), r#"
import json, sys
for line in sys.stdin:
    r = json.loads(line)
    if r["command"] in ("catalog", "reload_catalog"):
        out = dict(id="mock", name="Mock", version="1", default_profile="a",
                   profiles=[dict(id="a", name="Amber", group="Test", revision="123")],
                   defaults={"exposure":0})
        sys.stdout.buffer.write((json.dumps(dict(id=r["id"], result=out)) + "\n").encode("utf-8"))
        sys.stdout.buffer.flush()
    else:
        assert r["input"].endswith("a.png") and r["profile"] == "a"
        assert r["profile_revision"] == "123" and r["params"]["exposure"] == 0
        frame = bytes([221, 12, 31] * 48)
        out = dict(width=8, height=6, channels=3, bytes=len(frame))
        sys.stdout.buffer.write((json.dumps(dict(id=r["id"], result=out)) + "\n").encode("utf-8"))
        sys.stdout.buffer.write(frame)
        sys.stdout.buffer.flush()
"#).unwrap();

        let Some(mut h) = harness::Harness::start(harness::prefs(false)) else { return };
        let photos = crate::session::settings_dir().join("pair");
        std::fs::create_dir_all(&photos).unwrap();
        let a = Item::photo(photos.join("a.png"));
        let b = Item::photo(photos.join("b.jpg"));
        let small = image::open(&h.photo).unwrap().resize_exact(480, 320, image::imageops::FilterType::Triangle).to_rgb8();
        small.save(&a.photo).unwrap();
        small.save(&b.photo).unwrap();
        h.model().shelf.enabled = true;
        h.open(&a.photo);
        h.edit(|m| {
            assert_eq!(m.available_plugins().len(), 1);
            m.select_developer_plugin(Some("mock"));
            assert!(m.state.developer.is_none(), "pending choices are never saved");
            assert_eq!(m.pending_developer(), Some("mock"));
            m.library_save();
        });
        h.run_until("plugin frame", |m| m.uses_external_developer() && m.preview_current);
        h.edit(|m| {
            assert_eq!(m.default_name(OutputFormat::Jpeg), "a_Amber.jpg");
            assert!(!m.can_change_presets() && !m.can_heal() && !m.can_export_lut());
            m.show_pane(Pane::Presets);
            assert_eq!(m.pane(), Pane::Adjustments);
            m.copy_edits(None, None);
        });
        h.open(&b.photo);
        h.edit(|m| {
            assert!(m.available_plugins().is_empty());
            let key = m.cache_look(&a, "stored").unwrap();
            assert!(key.ends_with(":1:123"));
            assert_eq!(m.cache_look(&b, "film").unwrap(), "film");
            m.select_developer_plugin(Some("mock"));
            m.paste_edits();
            assert!(m.state.developer.is_none());
            assert_eq!(m.compared_development(&a).label, ("Amber".into(), Some("Mock".into())));
            let batch = m.batch_items(&[a.clone(), b.clone()], &crate::batch::Options::default());
            assert_eq!(batch[0].file_name, "a_Amber.jpg");
            assert!(!batch[0].needs_match);
            assert!(batch[1].state.developer.is_none());
            m.compare(a.clone(), b.clone(), Origin::Photo);
        });
        h.idle();
        let displayed = h.model().compared_other().expect("external comparison");
        assert_eq!((displayed.width, displayed.height), (8, 6));
        assert_eq!(&displayed.rgba[..4], &[221, 12, 31, 255]);
        assert!(h.model().compare_commands().is_empty());
        h.edit(|m| {
            m.swap_compared();
            assert_eq!(m.compare_title().unwrap(), "b.jpg and a.png");
            m.leave_compare();
            m.plugins.stop_all();
            m.plugins = Default::default();
        });
        h.open(&a.photo);
        let m = h.model();
        assert_eq!(m.active_developer().unwrap().profile, "a");
        assert!(m.available_plugins().is_empty() && m.active_plugin().is_none());
        assert!(m.unavailable_developer().is_some() && m.render_failed);
        assert!(m.external_job(&a.photo, m.active_developer().unwrap()).is_err());
        m.library_save();
        assert_eq!(m.shelf.library.as_ref().unwrap().export_edits(&a).unwrap().state.developer.unwrap().profile, "a");
    }
}
