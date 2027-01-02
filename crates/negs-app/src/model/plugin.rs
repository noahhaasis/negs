//! External developer plugin orchestration on `Model`:
//! - discovering & loading plugin catalogs asynchronously
//! - switching a photograph between the built-in Film pipeline and a plugin
//! - rendering previews (drag / quick / settled) through `PluginClient`
//! - full-resolution export through `plugin::run_external_export`

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::ensure;
use serde_json::{Value, json};

use crate::engine::{self, ExportHandle};
use crate::host;
use crate::json;
use crate::picture::Picture;
use crate::plugin::{self, ExternalExportRequest, InstalledPlugin, PluginCatalog};
use crate::state::{self, Developer, Development, EditState};

use super::{ExportSize, FrameKind, Model, RenderStep, Rendered, SaveSettings, dirty, file_name, render_step};

/// Preview long-side targets for external developer plugins (CPU RAW engines
/// like vendor SDKs are much faster at 25%–50% during live editing, while
/// Export always develops at 100% full resolution).
const EXTERNAL_DRAG_LONG_SIDE: u32 = 1280;
const EXTERNAL_QUICK_LONG_SIDE: u32 = 1600;
const EXTERNAL_SETTLED_LONG_SIDE: u32 = 3024;
const EXTERNAL_LIMITED_LONG_SIDE: u32 = 2048;

const EXTERNAL_PREVIEW_CACHE_BYTES: usize = 128 * 1024 * 1024;
const EXTERNAL_PREVIEW_CACHE_ENTRIES: usize = 32;

#[derive(Clone, PartialEq)]
struct ExternalPreviewKey {
    generation: u64,
    catalog_epoch: u64,
    plugin: String,
    profile: String,
    params: Value,
    color_space: String,
    max_long_side: u32,
    quality: &'static str,
}

#[derive(Clone)]
struct ExternalPreview {
    id: u64,
    result: Value,
    picture: Picture,
}

impl ExternalPreview {
    fn bytes(&self) -> usize {
        // Account for the original pixels, the canvas image (CPU or GPU),
        // and the small histogram image retained by Picture.
        self.picture.width as usize * self.picture.height as usize * 8
            + self.picture.width.min(1024) as usize * self.picture.height.min(1024) as usize * 4
    }

    fn rendered(
        self,
        revision: u64,
        generation: u64,
        kind: FrameKind,
        comparing: bool,
    ) -> Rendered {
        // A settled external frame supplies Compare and the edited stores.
        // The launch cache is Film-only, since startup precedes discovery
        // of the current profile revision.
        let live = if kind == FrameKind::Settled || comparing { self.picture.with_pixels(<[u8]>::to_vec) } else { None };
        Rendered {
            id: self.id,
            revision,
            generation,
            interactive: matches!(kind, FrameKind::Drag | FrameKind::Quick),
            result: self.result,
            picture: self.picture,
            cached: None,
            live,
        }
    }
}

#[derive(Default)]
pub(super) struct ExternalPreviewCache {
    entries: VecDeque<(ExternalPreviewKey, ExternalPreview)>,
    bytes: usize,
    catalog_epoch: u64,
}

impl ExternalPreviewCache {
    fn get(&mut self, key: &ExternalPreviewKey) -> Option<ExternalPreview> {
        let index = self.entries.iter().position(|(existing, _)| existing == key)?;
        let entry = self.entries.remove(index)?;
        let preview = entry.1.clone();
        self.entries.push_back(entry);
        Some(preview)
    }

    fn lookup(
        &mut self,
        mut key: ExternalPreviewKey,
        requested: FrameKind,
    ) -> (FrameKind, ExternalPreviewKey, Option<ExternalPreview>) {
        if requested != FrameKind::Drag {
            if let Some(preview) = self.get(&key) {
                return (FrameKind::Settled, key, Some(preview));
            }
        }
        match requested {
            FrameKind::Drag => {
                key.max_long_side = EXTERNAL_DRAG_LONG_SIDE;
                key.quality = "preview";
            }
            FrameKind::Quick => {
                key.max_long_side = EXTERNAL_QUICK_LONG_SIDE;
                key.quality = "preview";
            }
            FrameKind::Settled | FrameKind::Cached => {}
        }
        let preview = if requested == FrameKind::Quick { self.get(&key) } else { None };
        (requested, key, preview)
    }

    fn insert(&mut self, key: ExternalPreviewKey, preview: ExternalPreview) {
        let bytes = preview.bytes();
        if bytes > EXTERNAL_PREVIEW_CACHE_BYTES {
            return;
        }
        // The settled picture can answer both requests. Keeping its quick
        // version too would evict other looks unnecessarily.
        self.entries.retain(|(existing, previous)| {
            let replaced = *existing == key || (key.quality == "high"
                && existing.quality == "preview"
                && existing.plugin == key.plugin
                && existing.profile == key.profile
                && existing.params == key.params
                && existing.generation == key.generation
                && existing.catalog_epoch == key.catalog_epoch
                && existing.color_space == key.color_space);
            if replaced {
                self.bytes -= previous.bytes();
            }
            !replaced
        });
        while self.bytes + bytes > EXTERNAL_PREVIEW_CACHE_BYTES
            || self.entries.len() >= EXTERNAL_PREVIEW_CACHE_ENTRIES
        {
            let (_, oldest) = self.entries.pop_front().unwrap();
            self.bytes -= oldest.bytes();
        }
        self.bytes += bytes;
        self.entries.push_back((key, preview));
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }
}

impl Model {
    pub fn external_job(&self, source: &std::path::Path, dev: &Developer) -> anyhow::Result<plugin::ExternalJob> {
        self.plugins.job(source, dev)
    }

    /// The look of this particular item, even if a different photo is open.
    pub fn development_label(&self, state: &EditState) -> (String, Option<String>) {
        match state.development() {
            Development::Original => (super::NO_FILM.into(), None),
            Development::External(dev) => (self.profile_label(dev), None),
            Development::Film => {
                let name = |id: &str, paper: bool| self.stocks.iter().find(|s| s.paper == paper && s.id == id)
                    .map_or_else(|| id.to_owned(), |s| s.name.clone());
                let output = if json::boolean(state.value("lab_scan.active")) {
                    Some(state::lab_scanner_name(json::string(state.value("lab_scan.scanner"))).to_owned())
                } else if !json::boolean(state.value("io.scan_film")) {
                    Some(name(&state.paper, true))
                } else {
                    None
                };
                (name(&state.film, false), output)
            }
        }
    }

    fn profile_label(&self, dev: &Developer) -> String {
        let Some(catalog) = self.plugins.catalog(&dev.plugin) else {
            return if dev.profile.is_empty() { "Loading…".into() } else { dev.profile.clone() };
        };
        let id = if dev.profile.is_empty() { &catalog.default_profile } else { &dev.profile };
        catalog.profile(id).map(|p| p.name.clone()).unwrap_or_else(|| format!("{id} (unavailable)"))
    }

    pub(super) fn development_filename(&self, state: &EditState) -> String {
        match state.development() {
            Development::External(dev) => self.profile_label(dev).chars().map(|c| {
                if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c }
            }).collect(),
            _ => state.film.clone(),
        }
    }

    /// Keep the sidecar hash portable. Only local image caches depend on
    /// the installed worker version and the contents of custom profiles.
    pub fn cache_look<'a>(&self, item: &negs_library::Item, look: &'a str) -> Option<std::borrow::Cow<'a, str>> {
        let Some((id, profile)) = self.shelf.library.as_ref()?.stored_developer(item) else {
            return Some(look.into());
        };
        self.plugins.resolve(&item.photo, id).ok()?;
        let revision = if let Some(catalog) = self.plugins.catalog(id) {
            let entry = catalog.saved_profile(profile).ok()?;
            (!catalog.version.is_empty() && !entry.revision.is_empty())
                .then(|| format!("{}:{}", catalog.version, entry.revision))
        } else {
            None
        };
        // Old workers and cold catalogs cannot prove identity across launches.
        static SESSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        let stamp = revision.unwrap_or_else(|| format!("{}:{}", SESSION.get_or_init(engine::unique_id), self.external_preview_cache.catalog_epoch));
        Some(format!("{look}:external:{stamp}").into())
    }

    pub fn pending_developer(&self) -> Option<&str> {
        self.pending_plugin.as_ref().map(|(id, _, _)| id.as_str())
    }

    /// Installed external developer plugins supporting the currently open photograph.
    pub fn available_plugins(&self) -> Vec<&InstalledPlugin> {
        let Some(source) = self.source.as_deref() else {
            return Vec::new();
        };
        self.plugins.for_path(source)
    }

    /// The photograph's active external developer, if it uses one instead of Film.
    pub fn active_developer(&self) -> Option<&Developer> {
        match self.state.development() { Development::External(dev) => Some(dev), _ => None }
    }

    /// Whether the current photograph is developed by an external plugin.
    pub fn uses_external_developer(&self) -> bool {
        self.active_developer().is_some()
    }

    /// The installed plugin currently active on the photograph, if installed.
    pub fn active_plugin(&self) -> Option<&InstalledPlugin> {
        let dev = self.state.developer.as_ref()?;
        self.plugins.resolve(self.source.as_deref()?, &dev.plugin).ok()
    }

    pub fn active_plugin_catalog(&self) -> Option<&PluginCatalog> {
        self.plugins.catalog(self.active_plugin()?.id())
    }

    /// A saved selection can be unavailable. Keep its edits without offering
    /// that developer as an option for an unsupported source.
    pub fn unavailable_developer(&self) -> Option<String> {
        let dev = self.active_developer()?;
        self.plugins.resolve(self.source.as_deref()?, &dev.plugin).err().map(|e| e.to_string())
    }

    pub fn active_developer_profile_name(&self) -> String {
        self.active_developer().map(|dev| self.profile_label(dev)).unwrap_or_default()
    }

    /// Loads `plugin_id`'s catalog asynchronously if it is not already loaded.
    pub fn ensure_plugin_catalog(&mut self, plugin_id: &str) {
        if self.plugins.catalog(plugin_id).is_some() || self.plugins.catalog_loading(plugin_id) {
            return;
        }
        self.request_plugin_catalog(plugin_id, "catalog");
    }

    /// Forces a plugin to re-scan its profiles (e.g. newly added `.NP3` files).
    pub fn reload_plugin_catalog(&mut self, plugin_id: &str) {
        self.request_plugin_catalog(plugin_id, "reload_catalog");
    }

    fn request_plugin_catalog(&mut self, plugin_id: &str, command_name: &'static str) {
        let client = match self.plugins.client(plugin_id) {
            Ok(client) => client,
            Err(error) => {
                if self.take_pending_plugin(plugin_id) {
                    self.report(&error);
                }
                self.plugins.set_catalog_error(plugin_id.to_string(), format!("{error:#}"));
                if self.active_developer().is_some_and(|d| d.plugin == plugin_id) {
                    self.external_render_failed(format!("{error:#}"));
                }
                self.mark(dirty::INSPECTOR | dirty::STATUS);
                return;
            }
        };
        self.plugins.set_catalog_loading(plugin_id, true);
        let id = plugin_id.to_string();
        client.request(json!({"command": command_name}), Duration::from_secs(60), move |result| {
            let parsed = result.and_then(|(_, val)| PluginCatalog::parse(&id, val));
            host::post(move |model: &mut Model| match parsed {
                Ok(catalog) => {
                    let default_profile = catalog.default_profile.clone();
                    model.plugins.set_catalog(id.clone(), catalog);
                    let reloaded = command_name == "reload_catalog";
                    if reloaded {
                        // The same profile id can now refer to different pixels.
                        model.invalidate_external_preview_cache();
                        model.invalidate_external_thumbnails();
                        model.refresh_compared_plugin(&id);
                    }
                    if model.take_pending_plugin(&id) {
                        model.select_developer_plugin(Some(&id));
                    } else if let Some(dev) = model.state.developer.as_mut().filter(|d| d.plugin == id) {
                        if dev.profile.is_empty() {
                            // Recover early sidecars written while the catalog was loading.
                            dev.profile = default_profile;
                            model.library_edited();
                            model.changed();
                        } else if reloaded {
                            model.changed();
                        } else {
                            model.schedule_render();
                        }
                    }
                    model.mark(dirty::INSPECTOR | dirty::STRUCTURE | dirty::TRAY | dirty::PREVIEWS | dirty::CHROME | dirty::COMPARE | dirty::STRIP);
                }
                Err(error) => {
                    if model.take_pending_plugin(&id) {
                        model.report(&error);
                    }
                    model.plugins.set_catalog_error(id.clone(), format!("{error:#}"));
                    if model.state.developer.as_ref().is_some_and(|d| d.plugin == id) {
                        model.external_render_failed(format!("{error:#}"));
                    }
                    model.mark(dirty::INSPECTOR | dirty::CANVAS | dirty::STATUS);
                }
            });
        });
    }

    fn take_pending_plugin(&mut self, id: &str) -> bool {
        if self.pending_developer() != Some(id) {
            return false;
        }
        self.pending_plugin.take().is_some_and(|(_, generation, revision)|
            !self.closing && generation == self.source_generation && revision == self.revision)
    }

    /// Switches the open photograph between the built-in Film pipeline (`None`)
    /// and an installed external developer plugin (`Some(plugin_id)`).
    /// Remembers the last profile and parameters per plugin on the open photo
    /// so A/B toggling preserves edits on both sides.
    pub fn select_developer_plugin(&mut self, plugin_id: Option<&str>) {
        if self.source.is_none() || self.cropping() || self.browsing() {
            return;
        }
        self.pending_plugin = None;
        let current = self.state.developer.as_ref().map(|d| d.plugin.as_str());
        if current == plugin_id {
            return;
        }
        if let Some(id) = plugin_id {
            if self.plugins.resolve(self.source.as_deref().unwrap(), id).is_err() {
                return;
            }
            // Only commit a selection once its default is known. A pending
            // click never enters undo, session storage or a .negs sidecar.
            if self.plugins.catalog(id).is_none() {
                self.pending_plugin = Some((id.to_owned(), self.source_generation, self.revision));
                self.ensure_plugin_catalog(id);
                self.mark(dirty::INSPECTOR);
                return;
            }
        }
        self.end_tray(true);
        if let Some(prev) = self.state.developer.clone() {
            self.remembered_developers.insert(prev.plugin.clone(), prev);
        }
        let mut next = self.state.clone();
        match plugin_id {
            None => {
                next.developer = None;
                self.mark(dirty::STRUCTURE | dirty::INSPECTOR | dirty::TRAY | dirty::PREVIEWS);
                self.apply(next, "Switch to Film");
            }
            Some(id) => {
                let Some(plugin) = self.plugins.get(id).cloned() else {
                    return;
                };
                let restored = self.remembered_developers.get(id).cloned().unwrap_or_else(|| {
                    let default_profile = self.plugins.catalog(id).unwrap().default_profile.clone();
                    Developer {
                        plugin: id.to_string(),
                        profile: default_profile,
                        params: json!({}),
                    }
                });
                next.developer = Some(restored);
                next.undeveloped = false;
                let action = format!("Switch to {}", plugin.name());
                self.mark(dirty::STRUCTURE | dirty::INSPECTOR | dirty::TRAY | dirty::PREVIEWS);
                self.apply(next, action);
                self.ensure_plugin_catalog(id);
            }
        }
    }

    /// Selects a profile within the active external developer plugin.
    pub fn set_developer_profile(&mut self, profile_id: &str) {
        let Some(dev) = self.state.developer.as_ref() else {
            return;
        };
        if dev.profile == profile_id || self.active_plugin_catalog().and_then(|c| c.profile(profile_id)).is_none() {
            return;
        }
        let mut next = self.state.clone();
        if let Some(d) = next.developer.as_mut() {
            d.profile = profile_id.to_string();
        }
        self.mark(dirty::INSPECTOR | dirty::TRAY);
        self.apply(next, "Change Profile");
    }

    /// Sets one parameter of the active external developer plugin.
    /// Removes the override when it matches the catalog default so sidecars stay clean.
    pub fn set_developer_param(&mut self, key: &str, value: Value) {
        let Some(dev) = self.state.developer.as_ref() else {
            return;
        };
        let is_default = self
            .plugins
            .catalog(&dev.plugin)
            .is_some_and(|cat| json::same(&cat.default_for(key), &value));
        let mut next = self.state.clone();
        let Some(d) = next.developer.as_mut() else {
            return;
        };
        if !d.params.is_object() {
            d.params = json!({});
        }
        if let Some(map) = d.params.as_object_mut() {
            if is_default {
                map.remove(key);
            } else {
                map.insert(key.to_string(), value);
            }
        }
        let title = self
            .plugins
            .catalog(&d.plugin)
            .and_then(|c| c.control(key))
            .map(|c| format!("Adjust {}", c.title()))
            .unwrap_or_else(|| "Adjust Setting".into());
        self.mark(dirty::INSPECTOR);
        self.apply(next, title);
    }

    /// Resets one external developer parameter to its catalog default.
    pub fn reset_developer_param(&mut self, key: &str) {
        let Some(dev) = self.state.developer.as_ref() else {
            return;
        };
        let default = self
            .plugins
            .catalog(&dev.plugin)
            .map(|c| c.default_for(key))
            .unwrap_or(Value::Null);
        self.set_developer_param(key, default);
    }

    /// Resets all parameters of the active external developer plugin to their defaults.
    pub fn reset_developer_params(&mut self) {
        let Some(dev) = self.state.developer.as_ref() else {
            return;
        };
        if dev.params.as_object().is_none_or(|o| o.is_empty()) {
            return;
        }
        let mut next = self.state.clone();
        if let Some(d) = next.developer.as_mut() {
            d.params = json!({});
        }
        self.mark(dirty::INSPECTOR);
        self.apply(next, "Reset Adjustments");
    }

    /// Discards preview frames and rejects outstanding results from the old catalog.
    pub(super) fn invalidate_external_preview_cache(&mut self) {
        self.external_preview_cache.catalog_epoch += 1;
        self.external_preview_cache.clear();
    }

    fn external_preview_key(&self, dev: &Developer, catalog: &PluginCatalog) -> ExternalPreviewKey {
        let generation = self.source_generation;
        let settled_side = if self.state.limit_preview {
            EXTERNAL_LIMITED_LONG_SIDE
        } else {
            EXTERNAL_SETTLED_LONG_SIDE
        };
        ExternalPreviewKey {
            generation,
            catalog_epoch: self.external_preview_cache.catalog_epoch,
            plugin: dev.plugin.clone(),
            profile: dev.profile.clone(),
            params: catalog.resolved_params(&dev.params),
            color_space: self.preview_space().to_string(),
            max_long_side: settled_side,
            quality: "high",
        }
    }

    /// Show a cached look even while the worker is finishing a superseded
    /// request. The normal render path handles bookkeeping once it is free.
    pub(super) fn cached_profile_picture(&mut self) -> Option<Picture> {
        let dev = self.state.developer.as_ref()?;
        if self.plugins.catalog_loading(&dev.plugin) {
            return None;
        }
        let key = self.external_preview_key(dev, self.plugins.catalog(&dev.plugin)?);
        self.external_preview_cache.lookup(key, FrameKind::Quick).2.map(|p| p.picture)
    }

    fn external_render_failed(&mut self, message: String) {
        self.render_failed = true;
        self.develop_error = Some(message);
        self.hide_activity();
        self.mark(dirty::CANVAS | dirty::STATUS | dirty::INSPECTOR);
        self.pump_compared();
    }

    /// Renders the open photograph through its active external developer plugin.
    pub(super) fn render_external(&mut self) {
        let Some(dev) = self.state.developer.clone() else {
            return;
        };
        let Some(source) = self.source.clone() else {
            return;
        };
        if let Err(error) = self.plugins.resolve(&source, &dev.plugin) {
            self.external_render_failed(format!("{error} Saved edits were left untouched."));
            return;
        }
        if self.plugins.catalog_loading(&dev.plugin) {
            return;
        }
        let Some(catalog) = self.plugins.catalog(&dev.plugin) else {
            if let Some(err) = self.plugins.catalog_error(&dev.plugin).map(str::to_string) {
                self.external_render_failed(err);
            } else {
                self.ensure_plugin_catalog(&dev.plugin);
            }
            return;
        };
        if dev.profile.is_empty() {
            let default = catalog.default_profile.clone();
            self.state.developer.as_mut().unwrap().profile = default;
            self.library_edited();
            self.changed();
            return;
        }
        let profile = match catalog.require_profile(&dev.profile) {
            Ok(profile) => profile,
            Err(error) => {
                self.external_render_failed(error.to_string());
                return;
            }
        };
        let profile_revision = profile.revision.clone();
        let (revision, generation) = (self.revision, self.source_generation);
        let frame = (revision, generation);
        let step = render_step(
            self.interacting(),
            host::canvas_scale(),
            self.image_size.width * self.image_size.height,
            self.has_developed_frame(),
            self.quick_step == Some(frame),
            false,
        );
        let screen = step == RenderStep::Settled
            && self.image.is_none()
            && !self.shows_exact_screen()
            && !self.interacting()
            && self.quick_step != Some(frame);
        let requested_kind = if screen { FrameKind::Quick } else { step.kind() };
        let settled_key = self.external_preview_key(&dev, catalog);
        let (kind, key, hit) = self.external_preview_cache.lookup(settled_key, requested_kind);
        let comparing = self.comparison().is_some();

        if let Some(preview) = hit {
            if kind == FrameKind::Settled {
                self.rendering = true;
                std::thread::spawn(move || {
                    let rendered = preview.rendered(revision, generation, kind, comparing);
                    host::post(move |model: &mut Model| {
                        model.finish_external_preview(Ok(rendered), revision, &key, kind);
                    });
                });
            } else {
                let rendered = preview.rendered(revision, generation, kind, comparing);
                self.finish_external_preview(Ok(rendered), revision, &key, kind);
            }
            return;
        }

        let client = match self.plugins.client(&dev.plugin) {
            Ok(client) => client,
            Err(error) => {
                self.external_render_failed(format!("{error:#}"));
                return;
            }
        };

        let buffer = client.directory().join("preview.rgba");
        let mut command = json!({
            "command": "render",
            "input": source,
            "source_generation": generation,
            "profile": key.profile,
            "params": key.params,
            "output_path": buffer,
            "max_long_side": key.max_long_side,
            "quality": key.quality,
            "bit_depth": 8,
            "color_space": key.color_space,
        });

        if !profile_revision.is_empty() {
            command["profile_revision"] = json!(profile_revision);
        }
        self.rendering = true;
        self.helper_output = None;
        self.mark(dirty::CHROME);

        let started = Instant::now();
        let current = self.open_generation.clone();
        let wanted = move || current.load(std::sync::atomic::Ordering::Relaxed) == generation;

        std::thread::spawn(move || {
            client.request_while(command, Duration::from_secs(10 * 60), wanted, move |result| {
                let rendered = result.and_then(|(id, mut result)| {
                    let w = json::number(&result["width"]) as u32;
                    let h = json::number(&result["height"]) as u32;
                    ensure!(
                        w > 0 && h > 0 && w <= crate::picture::MAX_PREVIEW && h <= crate::picture::MAX_PREVIEW,
                        "Invalid plugin preview dimensions"
                    );
                    let pixels = std::fs::read(&buffer)?;
                    ensure!(pixels.len() == w as usize * h as usize * 4, "Invalid plugin preview buffer");

                    // Fill in standard result fields expected by `Model::present`.
                    let src_w = json::number(&result["source_width"]).max(w as f64);
                    let src_h = json::number(&result["source_height"]).max(h as f64);
                    let photo_w = json::number(&result["photo_width"]).max(src_w);
                    let photo_h = json::number(&result["photo_height"]).max(src_h);
                    if let Some(obj) = result.as_object_mut() {
                        obj.entry("photo_width").or_insert_with(|| json!(photo_w));
                        obj.entry("photo_height").or_insert_with(|| json!(photo_h));
                        obj.entry("source_width").or_insert_with(|| json!(src_w));
                        obj.entry("source_height").or_insert_with(|| json!(src_h));
                        obj.entry("working_width").or_insert_with(|| json!(photo_w));
                        obj.entry("working_height").or_insert_with(|| json!(photo_h));
                        obj.entry("raw").or_insert_with(|| json!(true));
                        obj.entry("display_color_space").or_insert_with(|| json!("sRGB"));
                        obj.entry("output_color_space").or_insert_with(|| json!(key.color_space));
                        obj.entry("backend").or_insert_with(|| json!("plugin"));
                    }
                    let display_space = json::string(&result["display_color_space"]).to_string();
                    // Share the retained pixels with the cache and Compare.
                    // Drag frames are never cached.
                    let picture = if kind == FrameKind::Drag && !comparing {
                        Picture::new(pixels, w, h)
                    } else {
                        Picture::kept(pixels, w, h)
                    }.in_display_space(&display_space);
                    let preview = ExternalPreview { id, result, picture };
                    let rendered = preview.clone().rendered(revision, generation, kind, comparing);
                    Ok((preview, rendered))
                });
                crate::trace::event("plugin_render_done", || json!({"ms": engine::elapsed_ms(started), "ok": rendered.is_ok()}));
                host::post(move |model: &mut Model| {
                    let rendered = rendered.map(|(preview, rendered)| {
                        if kind != FrameKind::Drag && model.external_preview_is_current(&key) {
                            model.external_preview_cache.insert(key.clone(), preview);
                        }
                        rendered
                    });
                    model.finish_external_preview(rendered, revision, &key, kind);
                });
            });
        });
    }

    fn external_preview_is_current(&self, key: &ExternalPreviewKey) -> bool {
        !self.closing && key.generation == self.source_generation
            && !self.plugins.catalog_loading(&key.plugin)
            && key.catalog_epoch == self.external_preview_cache.catalog_epoch
            && key.color_space == self.preview_space()
    }

    fn finish_external_preview(
        &mut self,
        rendered: anyhow::Result<Rendered>,
        revision: u64,
        key: &ExternalPreviewKey,
        kind: FrameKind,
    ) {
        if self.external_preview_is_current(key) && self.uses_external_developer() {
            self.render_finished(rendered, revision, key.generation, kind);
        } else {
            self.rendering = false;
            self.mark(dirty::CHROME);
            if !self.closing {
                self.schedule_render();
            }
            self.settle_outputs();
            self.pump_ahead();
        }
    }

    /// Exports the open photograph at full resolution via its external developer plugin.
    pub(super) fn export_external(&mut self, destination: PathBuf, size: ExportSize, save: SaveSettings) {
        if !self.check_destination(&destination) || self.exporting || self.saving {
            return;
        }
        let Some(dev) = self.state.developer.clone() else {
            return;
        };
        let Some(source) = self.source.clone() else {
            return;
        };
        let job = match self.external_job(&source, &dev) {
            Ok(job) => job,
            Err(error) => return self.report(&error),
        };
        let photo = self.photo_size();
        let request = ExternalExportRequest {
            job,
            destination: destination.clone(),
            crop: self.state.crop.cropped().then_some(self.state.crop),
            rotation: self.rotation(),
            flip: self.state.flip(),
            vignette: self.state.vignette(),
            border: self.state.border.exported(photo.width as u32, photo.height as u32),
            data_dir: self.paths.as_ref().map(|p| p.data.clone()),
            size,
            save,
            rating: self.export_rating(),
        };
        let handle = ExportHandle::default();
        self.export = Some(handle.clone());
        self.exporting = true;
        self.export_started = Instant::now();
        self.mark(dirty::CHROME | dirty::STATUS);
        std::thread::spawn(move || {
            let outcome = plugin::run_external_export(&request, &handle);
            host::post(move |model: &mut Model| {
                model.exporting = false;
                model.export = None;
                model.mark(dirty::CHROME | dirty::STATUS);
                match outcome {
                    Ok(()) => {
                        model.status = format!("Exported {}", file_name(&destination));
                        host::export_finished();
                    }
                    Err(error) if error.is::<engine::Cancelled>() => model.status = "Export cancelled".into(),
                    Err(error) => model.report(&error),
                }
            });
        });
    }

    /// Builds a thumbnail command for a profile tile in an external developer plugin.
    pub(super) fn external_tile_command(&self, profile_id: &str, source: &std::path::Path, generation: u64) -> Option<Value> {
        let dev = self.state.developer.as_ref()?;
        let catalog = self.active_plugin_catalog()?;
        let profile = catalog.profile(profile_id)?;
        let params = catalog.resolved_params(&dev.params);
        let mut command = json!({
            "command": "thumbnail",
            "input": source,
            "source_generation": generation,
            "profile": profile_id,
            "params": params,
            "long_side": crate::previews::LONG_SIDE,
            "color_space": "sRGB",
        });
        if !profile.revision.is_empty() {
            command["profile_revision"] = json!(profile.revision);
        }
        Some(command)
    }
}

#[cfg(test)]
mod external_preview_tests {
    use super::*;

    fn settled_key(profile: &str) -> ExternalPreviewKey {
        ExternalPreviewKey {
            generation: 1,
            catalog_epoch: 0,
            plugin: "developer".into(),
            profile: profile.into(),
            params: json!({"exposure": 0.5}),
            color_space: "sRGB".into(),
            max_long_side: EXTERNAL_SETTLED_LONG_SIDE,
            quality: "high",
        }
    }

    fn preview(id: u64, side: u32) -> ExternalPreview {
        let pixels = vec![255; side as usize * side as usize * 4];
        ExternalPreview {
            id,
            result: Value::Null,
            picture: Picture::kept(pixels, side, side),
        }
    }

    #[test]
    fn returning_to_a_look_prefers_its_settled_preview() {
        let mut cache = ExternalPreviewCache::default();
        let a = settled_key("a");
        let b = settled_key("b");
        let (_, quick_a, _) = cache.lookup(a.clone(), FrameKind::Quick);
        cache.insert(quick_a, preview(1, 1));
        let (kind, _, hit) = cache.lookup(a.clone(), FrameKind::Quick);
        assert_eq!(kind, FrameKind::Quick);
        assert_eq!(hit.unwrap().id, 1);

        cache.insert(a.clone(), preview(2, 1));
        assert_eq!(cache.entries.len(), 1);
        cache.insert(b, preview(3, 1));
        let (kind, _, hit) = cache.lookup(a.clone(), FrameKind::Quick);
        assert_eq!(kind, FrameKind::Settled);
        assert_eq!(hit.unwrap().id, 2);

        let mut reloaded = a;
        reloaded.catalog_epoch += 1;
        assert!(cache.lookup(reloaded, FrameKind::Quick).2.is_none());
    }

    #[test]
    fn byte_budget_evicts_the_least_recently_used_preview() {
        let mut cache = ExternalPreviewCache::default();
        let image = preview(1, 1024);
        let capacity = EXTERNAL_PREVIEW_CACHE_BYTES / image.bytes();
        for index in 0..capacity {
            cache.insert(settled_key(&index.to_string()), image.clone());
        }

        let first = settled_key("0");
        assert!(cache.get(&first).is_some());
        cache.insert(settled_key("new"), image);
        assert!(cache.get(&first).is_some());
        assert!(cache.get(&settled_key("1")).is_none());
        assert_eq!(cache.entries.len(), capacity);
        assert!(cache.bytes <= EXTERNAL_PREVIEW_CACHE_BYTES);

        cache.clear();
        assert_eq!(cache.bytes, 0);
        assert!(cache.get(&first).is_none());
    }
}
