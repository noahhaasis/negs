//! Out-of-process external developer plugins.
//!
//! A plugin is an external executable (discovered via `plugin.json` under the
//! user's `plugins/` folder or `NEGS_PLUGINS_DIR`) that develops camera RAW
//! files into unturned RGBA8/RGB16 buffers over the same newline-delimited
//! JSON-lines protocol as `spektrafilm-native`. Negs remains completely
//! agnostic to any vendor SDK: it renders the inspector from the plugin's
//! declarative `catalog` response and finishes previews and exports with its
//! own `spektrafilm-io` crop, vignette, border, resize, EXIF and ICC pipeline.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use spektrafilm_io::border::{BorderOptions, Rgb, add_border, extend_for_instagram};
use spektrafilm_io::encoding::Encoding;
use spektrafilm_io::resize::{self, Fit};
use spektrafilm_io::save::SaveOptions;
use spektrafilm_io::vignette::{self, VignetteParams};
use spektrafilm_math::colorspace::RgbColourspace;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::from_f32;

use crate::border::BorderSettings;
use crate::crop::CropSettings;
use crate::engine::{self, Cancelled, ExportHandle, ScratchSpace, Superseded};
use crate::json;
use crate::model::{Edge, ExportSize, SaveSettings};
use crate::platform::{self, Job};
use crate::tray_rules::{Entry, Section};

pub const PROTOCOL_VERSION: u32 = 1;
pub const PLUGIN_STOPPED: &str = "The developer plugin stopped unexpectedly. Try again to restart it.";

fn default_protocol() -> u32 {
    PROTOCOL_VERSION
}

/// Manifest read from `<plugins_dir>/<folder>/plugin.json`.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub executable: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    /// Lowercased file extensions without a leading dot (e.g. `["nef", "nrw"]`).
    pub extensions: Vec<String>,
    #[serde(default = "default_protocol")]
    pub protocol: u32,
}

/// A discovered plugin on disk with its resolved executable path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledPlugin {
    pub manifest: PluginManifest,
    pub dir: PathBuf,
    pub executable: PathBuf,
}

impl InstalledPlugin {
    pub fn id(&self) -> &str {
        &self.manifest.id
    }

    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    pub fn supports_extension(&self, ext: &str) -> bool {
        let lower = ext.to_ascii_lowercase();
        self.manifest.extensions.iter().any(|e| e.eq_ignore_ascii_case(&lower))
    }

    pub fn supports_path(&self, path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| self.supports_extension(ext))
    }
}

/// Default folder scanned for external developer plugins.
pub fn plugins_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NEGS_PLUGINS_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    crate::session::settings_dir().join("plugins")
}

/// Discovers all valid plugins inside `root` (`<root>/<name>/plugin.json`).
pub fn discover_in(root: &Path) -> Vec<InstalledPlugin> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join("plugin.json");
        let Ok(bytes) = std::fs::read(&manifest_path) else {
            continue;
        };
        let Ok(mut manifest) = serde_json::from_slice::<PluginManifest>(&bytes) else {
            continue;
        };
        if manifest.id.trim().is_empty() || manifest.name.trim().is_empty() || manifest.protocol != PROTOCOL_VERSION {
            continue;
        }
        manifest.extensions = manifest
            .extensions
            .into_iter()
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty())
            .collect();
        if manifest.extensions.is_empty() {
            continue;
        }
        let executable = if manifest.executable.is_absolute() {
            manifest.executable.clone()
        } else {
            dir.join(&manifest.executable)
        };
        if !executable.is_file() {
            continue;
        }
        found.push(InstalledPlugin { manifest, dir, executable });
    }
    found.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name).then_with(|| a.manifest.id.cmp(&b.manifest.id)));
    found
}

/// Discovers installed plugins from [`plugins_dir`].
pub fn discover() -> Vec<InstalledPlugin> {
    discover_in(&plugins_dir())
}

// MARK: Declarative catalog returned by a plugin

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct PluginCatalog {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    pub default_profile: String,
    #[serde(default)]
    pub profiles: Vec<PluginProfile>,
    #[serde(default)]
    pub controls: Vec<PluginSection>,
    #[serde(default)]
    pub defaults: Value,
    #[serde(default)]
    pub color_spaces: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PluginProfile {
    pub id: String,
    pub name: String,
    pub group: String,
    #[serde(default)]
    pub bw: bool,
    /// Content identity of a recipe, independent of its display name.
    #[serde(default)]
    pub revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct PluginSection {
    pub title: String,
    #[serde(default)]
    pub controls: Vec<PluginControl>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginControl {
    Slider {
        key: String,
        title: String,
        min: f64,
        max: f64,
        step: f64,
        default: f64,
        #[serde(default)]
        unit: String,
        #[serde(default)]
        when: Option<PluginCondition>,
    },
    Choice {
        key: String,
        title: String,
        options: Vec<PluginOption>,
        default: String,
        #[serde(default)]
        when: Option<PluginCondition>,
    },
    Toggle {
        key: String,
        title: String,
        default: bool,
        #[serde(default)]
        when: Option<PluginCondition>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PluginOption {
    pub value: String,
    pub title: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct PluginCondition {
    pub key: String,
    pub equals: Value,
}

impl PluginControl {
    pub fn key(&self) -> &str {
        match self {
            PluginControl::Slider { key, .. }
            | PluginControl::Choice { key, .. }
            | PluginControl::Toggle { key, .. } => key,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            PluginControl::Slider { title, .. }
            | PluginControl::Choice { title, .. }
            | PluginControl::Toggle { title, .. } => title,
        }
    }

    pub fn default_value(&self) -> Value {
        match self {
            PluginControl::Slider { default, .. } => json::num(*default),
            PluginControl::Choice { default, .. } => Value::String(default.clone()),
            PluginControl::Toggle { default, .. } => Value::Bool(*default),
        }
    }

    pub fn condition(&self) -> Option<&PluginCondition> {
        match self {
            PluginControl::Slider { when, .. }
            | PluginControl::Choice { when, .. }
            | PluginControl::Toggle { when, .. } => when.as_ref(),
        }
    }
}

impl PluginCatalog {
    /// Effective value of `key` given sparse overrides in `params`.
    pub fn value(&self, params: &Value, key: &str) -> Value {
        let v = json::get(params, key);
        if !v.is_null() {
            return v.clone();
        }
        let d = json::get(&self.defaults, key);
        if !d.is_null() {
            return d.clone();
        }
        self.control(key).map(PluginControl::default_value).unwrap_or(Value::Null)
    }

    pub fn default_for(&self, key: &str) -> Value {
        let d = json::get(&self.defaults, key);
        if !d.is_null() {
            return d.clone();
        }
        self.control(key).map(PluginControl::default_value).unwrap_or(Value::Null)
    }

    pub fn control(&self, key: &str) -> Option<&PluginControl> {
        self.controls
            .iter()
            .flat_map(|s| s.controls.iter())
            .find(|c| c.key() == key)
    }

    pub fn control_visible(&self, control: &PluginControl, params: &Value) -> bool {
        let Some(cond) = control.condition() else {
            return true;
        };
        json::same(&self.value(params, &cond.key), &cond.equals)
    }

    pub fn is_modified(&self, params: &Value, key: &str) -> bool {
        let current = self.value(params, key);
        let default = self.default_for(key);
        !json::same(&current, &default)
    }

    pub fn modified_count(&self, params: &Value) -> usize {
        self.controls
            .iter()
            .flat_map(|s| s.controls.iter())
            .filter(|c| self.control_visible(c, params) && self.is_modified(params, c.key()))
            .count()
    }

    /// Complete parameter object with defaults filled in for every declared control.
    pub fn resolved_params(&self, params: &Value) -> Value {
        let mut out = match self.defaults.as_object() {
            Some(map) => map.clone(),
            None => Map::new(),
        };
        for section in &self.controls {
            for control in &section.controls {
                out.entry(control.key().to_string()).or_insert_with(|| control.default_value());
            }
        }
        if let Some(overrides) = params.as_object() {
            for (k, v) in overrides {
                if !v.is_null() {
                    out.insert(k.clone(), v.clone());
                }
            }
        }
        Value::Object(out)
    }

    pub fn parse(id: &str, value: Value) -> Result<Self> {
        let catalog: Self = serde_json::from_value(value).context("Invalid plugin catalog")?;
        ensure!(catalog.id == id, "Unexpected developer catalog for “{}”", catalog.id);
        let mut ids = std::collections::HashSet::new();
        ensure!(catalog.profiles.iter().all(|p| !p.id.trim().is_empty() && ids.insert(&p.id)),
                "Developer profile IDs must be unique and nonempty");
        catalog.require_profile(&catalog.default_profile)?;
        Ok(catalog)
    }

    /// The prototype stored an empty ID for the default before catalog
    /// arrival. Only that legacy value means the default, never a missing ID.
    pub fn saved_profile(&self, id: &str) -> Result<&PluginProfile> {
        self.require_profile(if id.is_empty() { &self.default_profile } else { id })
    }

    pub fn require_profile(&self, id: &str) -> Result<&PluginProfile> {
        self.profile(id).ok_or_else(|| anyhow!("{} profile “{id}” is unavailable. Restore it or choose another profile.", self.name))
    }

    pub fn profile(&self, id: &str) -> Option<&PluginProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn profile_name(&self, id: &str) -> String {
        self.profile(id)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| id.to_string())
    }

    /// Grouped profile sections for the two-column profile picker, filtered by `query`.
    pub fn profile_sections(&self, query: &str) -> Vec<Section> {
        let q = query.trim().to_ascii_lowercase();
        let mut order: Vec<String> = Vec::new();
        let mut buckets: HashMap<String, Vec<Entry>> = HashMap::new();
        for profile in &self.profiles {
            if !q.is_empty()
                && !profile.name.to_ascii_lowercase().contains(&q)
                && !profile.group.to_ascii_lowercase().contains(&q)
                && !profile.id.to_ascii_lowercase().contains(&q)
            {
                continue;
            }
            if !buckets.contains_key(&profile.group) {
                order.push(profile.group.clone());
            }
            buckets
                .entry(profile.group.clone())
                .or_default()
                .push(Entry::new(&profile.id, &profile.name));
        }
        order
            .into_iter()
            .filter_map(|group| {
                let stocks = buckets.remove(&group)?;
                (!stocks.is_empty()).then(|| Section::group(group, stocks))
            })
            .collect()
    }
}

// MARK: Out-of-process JSON-lines worker client (mirrors `EngineClient`)

type Reply = Box<dyn FnOnce(Result<(u64, Value)>) + Send>;
type Wanted = Box<dyn Fn() -> bool + Send>;

enum Message {
    Request { command: Value, timeout: Duration, wanted: Option<Wanted>, reply: Reply },
    Stop,
}

struct Helper {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Priority {
    Open,
    Thumbnails,
}

/// Long-lived JSON-lines client for one external developer plugin process.
pub struct PluginClient {
    pub plugin: InstalledPlugin,
    pub scratch: Arc<ScratchSpace>,
    sender: Sender<Message>,
    child: Arc<Mutex<Option<u32>>>,
    stopped: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
}

impl PluginClient {
    pub fn start(plugin: InstalledPlugin) -> Result<Self> {
        Self::start_at(plugin, Priority::Open)
    }

    pub fn start_thumbnails(plugin: InstalledPlugin) -> Result<Self> {
        Self::start_at(plugin, Priority::Thumbnails)
    }

    fn start_at(plugin: InstalledPlugin, priority: Priority) -> Result<Self> {
        let scratch = Arc::new(ScratchSpace::new()?);
        let (sender, receiver) = mpsc::channel::<Message>();
        let child = Arc::new(Mutex::new(None));
        let stopped = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let worker = Worker {
            plugin: plugin.clone(),
            scratch: scratch.clone(),
            helper: None,
            sequence: 0,
            pid: child.clone(),
            epoch: epoch.clone(),
            priority,
            stopped: stopped.clone(),
        };
        std::thread::Builder::new()
            .name(format!("plugin-{}", plugin.id()))
            .spawn(move || worker.run(receiver))?;
        Ok(Self { plugin, scratch, sender, child, stopped, epoch })
    }

    pub fn request(&self, command: Value, timeout: Duration, reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static) {
        self.send(command, timeout, None, reply);
    }

    pub fn request_while(
        &self,
        command: Value,
        timeout: Duration,
        wanted: impl Fn() -> bool + Send + 'static,
        reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static,
    ) {
        self.send(command, timeout, Some(Box::new(wanted)), reply);
    }

    /// Blocking convenience call for background export threads and tests.
    pub fn call(&self, command: Value, timeout: Duration) -> Result<(u64, Value)> {
        let (tx, rx) = mpsc::channel();
        self.request(command, timeout, move |r| {
            let _ = tx.send(r);
        });
        rx.recv().map_err(|_| anyhow!(PLUGIN_STOPPED))?
    }

    fn send(&self, command: Value, timeout: Duration, wanted: Option<Wanted>, reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static) {
        let message = Message::Request { command, timeout, wanted, reply: Box::new(reply) };
        let rejected = {
            // Serialize submission with stop, releasing the PID lock before
            // invoking a callback that may itself call back into the client.
            let _child = self.child.lock().unwrap();
            if self.stopped.load(Ordering::Relaxed) {
                Some(message)
            } else {
                self.sender.send(message).err().map(|error| error.0)
            }
        };
        if let Some(Message::Request { reply, .. }) = rejected {
            reply(Err(anyhow!(PLUGIN_STOPPED)));
        }
    }

    pub fn directory(&self) -> &Path {
        &self.scratch.directory
    }

    pub fn helper_epoch(&self) -> u64 {
        let epoch = self.epoch.load(Ordering::SeqCst);
        let running = (*self.child.lock().unwrap()).is_some_and(platform::pid_running);
        if running { epoch } else { epoch + 1 }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(pid) = *self.child.lock().unwrap() {
            platform::kill_pid(pid);
        }
        let _ = self.sender.send(Message::Stop);
    }
}

struct Worker {
    plugin: InstalledPlugin,
    scratch: Arc<ScratchSpace>,
    helper: Option<Helper>,
    sequence: u64,
    pid: Arc<Mutex<Option<u32>>>,
    epoch: Arc<AtomicU64>,
    priority: Priority,
    stopped: Arc<AtomicBool>,
}

impl Worker {
    fn run(mut self, receiver: Receiver<Message>) {
        while let Ok(message) = receiver.recv() {
            match message {
                Message::Request { command, timeout, wanted, reply } => {
                    if self.stopped.load(Ordering::Relaxed) {
                        reply(Err(anyhow!(PLUGIN_STOPPED)));
                        continue;
                    }
                    if wanted.is_some_and(|wanted| !wanted()) {
                        reply(Err(anyhow!(Superseded)));
                        continue;
                    }
                    let result = self.exchange(command, timeout);
                    reply(result);
                }
                Message::Stop => break,
            }
        }
        self.close();
        self.scratch.remove();
    }

    fn start(&mut self) -> Result<&mut Helper> {
        if self.helper.as_mut().is_some_and(|h| matches!(h.child.try_wait(), Ok(None))) {
            return Ok(self.helper.as_mut().unwrap());
        }
        self.close();
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.scratch.directory.join(format!("plugin-{}.log", self.plugin.id())))
            .context("Could not create plugin log")?;
        let utility = (self.priority == Priority::Thumbnails)
            .then(|| platform::utility_command(&self.plugin.executable))
            .flatten();
        let at_utility = utility.is_some();
        let mut cmd = utility.unwrap_or_else(|| Command::new(&self.plugin.executable));
        cmd.args(&self.plugin.manifest.args)
            .current_dir(&self.plugin.dir)
            .env("NEGS_PLUGIN_DIR", &self.plugin.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log));
        if self.priority == Priority::Thumbnails {
            platform::configure_command_below_normal(&mut cmd);
        } else {
            platform::configure_command_no_window(&mut cmd);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("Could not start developer plugin {} ({})", self.plugin.name(), self.plugin.executable.display()))?;
        Job::get().assign(&child);
        if self.priority == Priority::Thumbnails && !at_utility {
            platform::apply_background_qos(&child);
        }
        {
            let mut pid = self.pid.lock().unwrap();
            if self.stopped.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                bail!(PLUGIN_STOPPED);
            }
            *pid = Some(child.id());
        }
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        let reader_name = format!("plugin-reader-{}", self.plugin.id());
        if let Err(error) = std::thread::Builder::new().name(reader_name).spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        }) {
            let _ = child.kill();
            let _ = child.wait();
            *self.pid.lock().unwrap() = None;
            return Err(error.into());
        }
        Ok(self.helper.insert(Helper { child, stdin, lines }))
    }

    fn close(&mut self) {
        if let Some(mut helper) = self.helper.take() {
            let _ = helper.child.kill();
            let _ = helper.child.wait();
        }
        *self.pid.lock().unwrap() = None;
    }

    fn exchange(&mut self, mut command: Value, timeout: Duration) -> Result<(u64, Value)> {
        self.sequence += 1;
        let id = self.sequence;
        command["id"] = json!(id);
        let mut line = serde_json::to_vec(&command)?;
        line.push(b'\n');
        let plugin_id = self.plugin.id().to_string();
        let plugin_name = self.plugin.name().to_string();
        let helper = self.start()?;
        let started = crate::trace::enabled().then(Instant::now);
        crate::trace::event("plugin_send", || json!({"plugin": plugin_id, "request": id, "command": command["command"]}));
        let reply = (|| -> Result<String> {
            helper.stdin.write_all(&line).map_err(|_| anyhow!(PLUGIN_STOPPED))?;
            helper.stdin.flush().map_err(|_| anyhow!(PLUGIN_STOPPED))?;
            match helper.lines.recv_timeout(timeout) {
                Ok(line) => Ok(line),
                Err(RecvTimeoutError::Disconnected) => bail!(PLUGIN_STOPPED),
                Err(RecvTimeoutError::Timeout) => bail!(
                    "The {plugin_name} developer plugin stopped responding after {} s and was restarted.",
                    timeout.as_secs()
                ),
            }
        })();
        crate::trace::event("plugin_reply", || {
            json!({"plugin": self.plugin.id(), "request": id, "command": command["command"], "ok": reply.is_ok(), "ms": started.map(engine::elapsed_ms)})
        });
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                self.close();
                return Err(error);
            }
        };
        let reply: Value = serde_json::from_str(&reply).context("The developer plugin sent an invalid response.")?;
        if reply["id"].as_u64() != Some(id) {
            self.close();
            bail!("Developer plugin response is out of sequence.");
        }
        if let Some(error) = reply["error"].as_str().filter(|e| !e.is_empty()) {
            bail!("{error}");
        }
        Ok((id, reply["result"].clone()))
    }
}

pub(crate) const THUMBNAIL_WORKERS: usize = 2;

/// Manages discovered plugins, their cached catalogs, and lazily-started workers.
#[derive(Default)]
pub struct PluginManager {
    installed: Vec<InstalledPlugin>,
    catalogs: HashMap<String, PluginCatalog>,
    catalog_loading: HashMap<String, bool>,
    catalog_errors: HashMap<String, String>,
    clients: HashMap<String, Arc<PluginClient>>,
    thumb_clients: [Option<Arc<PluginClient>>; THUMBNAIL_WORKERS],
}

impl PluginManager {
    pub fn discover() -> Self {
        Self::from_installed(discover())
    }

    pub fn from_installed(installed: Vec<InstalledPlugin>) -> Self {
        Self { installed, ..Self::default() }
    }

    /// Freeze discovery and known recipe revisions for a batch. No live
    /// interactive workers are shared with the export threads.
    pub(crate) fn snapshot(&self) -> Self {
        Self { installed: self.installed.clone(), catalogs: self.catalogs.clone(), ..Self::default() }
    }

    pub fn installed(&self) -> &[InstalledPlugin] {
        &self.installed
    }

    pub fn get(&self, id: &str) -> Option<&InstalledPlugin> {
        self.installed.iter().find(|p| p.id() == id)
    }

    /// All dispatch paths, including restored sidecars, must check the input.
    pub fn resolve(&self, path: &Path, id: &str) -> Result<&InstalledPlugin> {
        let plugin = self.get(id).ok_or_else(|| anyhow!("Developer plugin “{id}” is not installed."))?;
        ensure!(plugin.supports_path(path), "{} cannot develop this file type.", plugin.name());
        Ok(plugin)
    }

    pub fn for_path(&self, path: &Path) -> Vec<&InstalledPlugin> {
        self.installed.iter().filter(|p| p.supports_path(path)).collect()
    }

    pub fn catalog(&self, id: &str) -> Option<&PluginCatalog> {
        self.catalogs.get(id)
    }

    pub fn catalog_error(&self, id: &str) -> Option<&str> {
        self.catalog_errors.get(id).map(String::as_str)
    }

    pub fn catalog_loading(&self, id: &str) -> bool {
        self.catalog_loading.get(id).copied().unwrap_or(false)
    }

    pub fn set_catalog_loading(&mut self, id: &str, loading: bool) {
        self.catalog_loading.insert(id.to_string(), loading);
    }

    pub fn set_catalog(&mut self, id: String, catalog: PluginCatalog) {
        self.catalog_loading.insert(id.clone(), false);
        self.catalog_errors.remove(&id);
        self.catalogs.insert(id, catalog);
    }

    pub fn set_catalog_error(&mut self, id: String, error: String) {
        self.catalog_loading.insert(id.clone(), false);
        self.catalog_errors.insert(id, error);
    }

    pub fn client(&mut self, id: &str) -> Result<Arc<PluginClient>> {
        if let Some(client) = self.clients.get(id) {
            return Ok(client.clone());
        }
        let installed = self
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("Developer plugin “{id}” is not installed."))?;
        let client = Arc::new(PluginClient::start(installed)?);
        self.clients.insert(id.to_string(), client.clone());
        Ok(client)
    }

    /// Reuses the client for a free scheduler slot, replacing it on a plugin switch.
    pub(crate) fn thumb_client(&mut self, slot: usize, id: &str) -> Result<Arc<PluginClient>> {
        if let Some(client) = &self.thumb_clients[slot]
            && client.plugin.id() == id
        {
            return Ok(client.clone());
        }
        let installed = self
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("Developer plugin “{id}” is not installed."))?;
        if let Some(client) = self.thumb_clients[slot].take() {
            client.stop();
        }
        let client = Arc::new(PluginClient::start_thumbnails(installed)?);
        self.thumb_clients[slot] = Some(client.clone());
        Ok(client)
    }

    pub(crate) fn clear_thumbnail_clients(&mut self) {
        for slot in &mut self.thumb_clients {
            if let Some(client) = slot.take() {
                client.stop();
            }
        }
    }

    pub fn stop_all(&mut self) {
        for client in self.clients.values() {
            client.stop();
        }
        self.clients.clear();
        self.clear_thumbnail_clients();
    }
}

/// A background request bound to one input and its own developer, never
/// to the current editor. A fresh worker validates its catalog before use,
/// even on a cold batch export or with a legacy plugin that guesses defaults.
#[derive(Clone)]
pub struct ExternalJob {
    plugin: InstalledPlugin,
    source: PathBuf,
    dev: crate::state::Developer,
    revision: Option<String>,
}

impl PluginManager {
    pub fn job(&self, source: &Path, dev: &crate::state::Developer) -> Result<ExternalJob> {
        let plugin = self.resolve(source, &dev.plugin)?.clone();
        let profile = self.catalog(&dev.plugin).map(|c| c.saved_profile(&dev.profile)).transpose()?;
        let revision = profile.filter(|p| !p.revision.is_empty()).map(|p| p.revision.clone());
        Ok(ExternalJob { plugin, source: source.to_owned(), dev: dev.clone(), revision })
    }
}

impl ExternalJob {
    fn request(&self, client: &PluginClient, mut command: Value, timeout: Duration) -> Result<Value> {
        let (_, catalog) = client.call(json!({"command": "catalog"}), Duration::from_secs(60))?;
        let catalog = PluginCatalog::parse(&self.dev.plugin, catalog)?;
        let profile = catalog.saved_profile(&self.dev.profile)?;
        ensure!(self.revision.as_ref().is_none_or(|rev| *rev == profile.revision),
                "Profile “{}” changed on disk. Reload profiles before continuing.", profile.name);
        command["input"] = json!(self.source);
        command["profile"] = json!(profile.id);
        if !profile.revision.is_empty() {
            command["profile_revision"] = json!(profile.revision);
        }
        command["params"] = catalog.resolved_params(&self.dev.params);
        Ok(client.call(command, timeout)?.1)
    }

    pub fn preview(&self, generation: u64, long_side: u32, space: &str) -> Result<(Vec<u8>, u32, u32, bool)> {
        self.frame(generation, long_side, space, false)
    }

    pub fn thumbnail(&self, generation: u64, long_side: u32) -> Result<(Vec<u8>, u32, u32, bool)> {
        self.frame(generation, long_side, "sRGB", true)
    }

    fn frame(&self, generation: u64, side: u32, space: &str, thumbnail: bool) -> Result<(Vec<u8>, u32, u32, bool)> {
        let client = PluginClient::start_thumbnails(self.plugin.clone())?;
        let path = client.directory().join("frame.rgba");
        let (mut command, timeout) = if thumbnail {
            (json!({"command":"thumbnail", "long_side":side}), engine::timeout_for("thumbnail"))
        } else {
            (json!({"command":"render", "max_long_side":side, "bit_depth":8, "quality":"high"}), engine::timeout_for("render"))
        };
        command["source_generation"] = json!(generation);
        command["output_path"] = json!(path);
        command["color_space"] = json!(space);
        let result = self.request(&client, command, timeout)?;
        let (w, h) = (json::number(&result["width"]) as u32, json::number(&result["height"]) as u32);
        ensure!(w > 0 && h > 0 && w.max(h) <= crate::picture::MAX_PREVIEW, "Invalid plugin frame dimensions");
        let rgba = std::fs::read(path)?;
        ensure!(rgba.len() == w as usize * h as usize * 4, "Invalid plugin frame buffer");
        Ok((rgba, w, h, crate::picture::is_wide(json::string(&result["display_color_space"]))))
    }
}

// MARK: Shared finishing & export pipeline for external developers

pub struct ExternalExportRequest {
    pub job: ExternalJob,
    pub destination: PathBuf,
    pub crop: Option<CropSettings>,
    pub rotation: i32,
    pub flip: bool,
    pub vignette: VignetteParams,
    pub border: Option<BorderSettings>,
    pub data_dir: Option<PathBuf>,
    pub size: ExportSize,
    pub save: SaveSettings,
    pub rating: Option<i32>,
}

/// Runs a full-resolution external developer export and finishes it with
/// Negs's `spektrafilm-io` crop, vignette, flip/rotate, border, resize, EXIF,
/// ICC and XMP pipeline. Runs on a worker thread.
pub fn run_external_export(request: &ExternalExportRequest, handle: &ExportHandle) -> Result<()> {
    if handle.cancelled() {
        return Err(Cancelled.into());
    }
    let save_opts = SaveOptions {
        jpeg_quality: request.save.jpeg_quality as u8,
        copy_metadata: true,
        bit_depth: Some(request.save.bit_depth as u8),
        color_space: request.save.space_name().to_string(),
        linear: false,
    };
    save_opts.check(&request.destination)?;
    let bit_depth = save_opts.resolved_bit_depth(&request.destination)?;
    let color_space = request.save.space_name();

    // Start a dedicated one-shot or short-lived worker so export can be
    // cancelled cleanly without disrupting the interactive preview worker.
    let client = PluginClient::start(request.job.plugin.clone())?;
    let buffer_path = client.directory().join(if bit_depth == 16 { "export.rgb16" } else { "export.rgba" });
    let command = json!({
        "command": "render",
        "source_generation": 1,
        "output_path": buffer_path,
        "bit_depth": bit_depth,
        "color_space": color_space,
    });
    let result = request.job.request(&client, command, Duration::from_secs(20 * 60))?;
    if handle.cancelled() {
        return Err(Cancelled.into());
    }

    let width = json::number(&result["width"]) as u32;
    let height = json::number(&result["height"]) as u32;
    let channels = result["channels"].as_u64().unwrap_or(if bit_depth == 16 { 3 } else { 4 }) as usize;
    let actual_space = result["color_space"].as_str().unwrap_or(color_space);
    ensure!(width > 0 && height > 0, "Developer plugin returned invalid dimensions");
    ensure!(channels == 3 || channels == 4, "Developer plugin returned unsupported channel count {channels}");

    let raw = std::fs::read(&buffer_path).context("Could not read developer plugin export buffer")?;
    // Stopping the worker also removes its scratch directory.
    client.stop();
    let pixels = width as usize * height as usize;
    let expected_bytes = pixels * channels * if bit_depth == 16 { 2 } else { 1 };
    ensure!(raw.len() == expected_bytes, "Developer plugin export buffer size mismatch (expected {expected_bytes}, got {})", raw.len());

    let metadata = spektrafilm_io::read_metadata(&request.job.source);
    let staging = engine::staging_path(&request.destination);
    let finish_result = (|| -> Result<()> {
        let has_crop = request.crop.is_some_and(|c| c.cropped());
        let has_turn = request.flip || request.rotation.rem_euclid(4) != 0;
        let has_vignette = !request.vignette.is_identity();
        let has_border = request.border.is_some();
        let has_fit = request.size.edge != Edge::Full;
        let needs_processing = has_crop || has_turn || has_vignette || has_border || has_fit;

        let final_save_opts = SaveOptions {
            color_space: RgbColourspace::find(actual_space)
                .map(|s| s.name.to_string())
                .unwrap_or_else(|| save_opts.color_space.clone()),
            ..save_opts
        };

        if !needs_processing {
            if bit_depth == 16 {
                let mut rgb16 = Vec::with_capacity(pixels * 3);
                for px in raw.chunks_exact(channels * 2) {
                    rgb16.push(u16::from_ne_bytes([px[0], px[1]]));
                    rgb16.push(u16::from_ne_bytes([px[2], px[3]]));
                    rgb16.push(u16::from_ne_bytes([px[4], px[5]]));
                }
                spektrafilm_io::save::save_rgb16_with_options(&rgb16, width, height, &staging, metadata.as_ref(), &final_save_opts)?;
            } else if channels == 3 {
                spektrafilm_io::save::save_rgb8_with_options(&raw, width, height, &staging, metadata.as_ref(), &final_save_opts)?;
            } else {
                let mut rgb8 = Vec::with_capacity(pixels * 3);
                for px in raw.chunks_exact(4) {
                    rgb8.extend_from_slice(&px[..3]);
                }
                spektrafilm_io::save::save_rgb8_with_options(&rgb8, width, height, &staging, metadata.as_ref(), &final_save_opts)?;
            }
        } else {
            let mut data = Vec::with_capacity(pixels * 3);
            if bit_depth == 16 {
                for px in raw.chunks_exact(channels * 2) {
                    let r = u16::from_ne_bytes([px[0], px[1]]) as f32 / 65535.0;
                    let g = u16::from_ne_bytes([px[2], px[3]]) as f32 / 65535.0;
                    let b = u16::from_ne_bytes([px[4], px[5]]) as f32 / 65535.0;
                    data.push(from_f32(r));
                    data.push(from_f32(g));
                    data.push(from_f32(b));
                }
            } else {
                for px in raw.chunks_exact(channels) {
                    data.push(from_f32(px[0] as f32 / 255.0));
                    data.push(from_f32(px[1] as f32 / 255.0));
                    data.push(from_f32(px[2] as f32 / 255.0));
                }
            }
            let space = RgbColourspace::find(&final_save_opts.color_space).unwrap_or(&spektrafilm_math::colorspace::SRGB);
            let encoding = Encoding { space, encoded: true };
            let mut image = ImageBuf::from_data(width, height, data);
            if let Some(crop) = request.crop.filter(|c| c.cropped()) {
                let c = crop.engine();
                c.validate()?;
                image = c.apply(&image);
            }
            if has_vignette {
                let vig = request.vignette.clamped();
                vignette::apply_image(&mut image, &vig, encoding);
            }
            if has_turn {
                image = image.flipped_rotated_cw(request.flip, request.rotation);
            }
            if let Some(border) = request.border {
                let data_dir = request.data_dir.as_deref().unwrap_or_else(|| Path::new("."));
                let options = BorderOptions {
                    width: border.style_width(),
                    line: border.line,
                    color: Rgb(border.color.0),
                    line_color: Rgb(border.line_color.0),
                    seed: spektrafilm_io::film120::seed_from_path(&request.job.source),
                };
                image = add_border(&image, border.style, &options, &request.job.dev.profile, true, data_dir)?;
                if border.instagram {
                    image = extend_for_instagram(&image, border.style, &options, true);
                }
            }
            if let Some(fit) = match request.size.edge {
                Edge::Full => None,
                Edge::Long => Some(Fit::LongEdge(request.size.pixels)),
                Edge::Short => Some(Fit::ShortEdge(request.size.pixels)),
            } && let Some(resized) = resize::fit(&image, fit, encoding)
            {
                image = resized;
            }
            spektrafilm_io::save::save_image_with_options(&image, &staging, metadata.as_ref(), &final_save_opts)?;
        }

        if let Some(rating) = request.rating {
            negs_library::xmp::embed_in_file(&staging, rating)?;
        }
        platform::replace_file(&staging, &request.destination)?;
        Ok(())
    })();
    if finish_result.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    finish_result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_valid_plugin_manifests_and_filters_by_extension() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-discover-{}", engine::unique_id()));
        let good = dir.join("acme");
        std::fs::create_dir_all(&good).unwrap();
        let exe = good.join("worker");
        std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
        std::fs::write(
            good.join("plugin.json"),
            serde_json::to_vec(&json!({
                "id": "acme-raw",
                "name": "Acme RAW",
                "executable": "worker",
                "extensions": [".NEF", "nrw"],
                "protocol": 1
            }))
            .unwrap(),
        )
        .unwrap();
        // Invalid: missing executable.
        let broken = dir.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(
            broken.join("plugin.json"),
            serde_json::to_vec(&json!({
                "id": "broken",
                "name": "Broken",
                "executable": "missing",
                "extensions": ["nef"]
            }))
            .unwrap(),
        )
        .unwrap();

        let found = discover_in(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id(), "acme-raw");
        assert!(found[0].supports_path(Path::new("DSC_0001.NEF")));
        assert!(found[0].supports_path(Path::new("photo.nrw")));
        assert!(!found[0].supports_path(Path::new("photo.dng")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thumbnail_clients_reuse_slots_and_reload_keeps_the_interactive_client() {
        let plugin = |id: &str| InstalledPlugin {
            manifest: PluginManifest {
                id: id.into(),
                name: id.into(),
                executable: "worker".into(),
                args: vec![],
                extensions: vec![],
                protocol: PROTOCOL_VERSION,
            },
            dir: std::env::temp_dir(),
            executable: "worker".into(),
        };
        let mut manager = PluginManager::from_installed(vec![plugin("one"), plugin("two")]);
        let interactive = manager.client("one").unwrap();
        let first = manager.thumb_client(0, "one").unwrap();
        let second = manager.thumb_client(1, "one").unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(&first, &manager.thumb_client(0, "one").unwrap()));

        let replacement = manager.thumb_client(0, "two").unwrap();
        assert!(first.stopped.load(Ordering::Relaxed));
        assert!(!second.stopped.load(Ordering::Relaxed));
        manager.clear_thumbnail_clients();
        assert!(replacement.stopped.load(Ordering::Relaxed));
        assert!(second.stopped.load(Ordering::Relaxed));
        assert!(Arc::ptr_eq(&interactive, &manager.client("one").unwrap()));
        assert!(!interactive.stopped.load(Ordering::Relaxed));
        manager.stop_all();
    }

    #[test]
    fn catalog_evaluates_defaults_conditions_modifications_and_profile_groups() {
        let catalog: PluginCatalog = serde_json::from_value(json!({
            "id": "mock",
            "name": "Mock",
            "default_profile": "std",
            "profiles": [
                {"id": "np3:gold", "name": "Gold 200", "group": "Custom (.NP3)"},
                {"id": "std", "name": "Standard", "group": "Picture Controls"},
                {"id": "mono", "name": "Monochrome", "group": "Picture Controls", "bw": true}
            ],
            "controls": [
                {
                    "title": "White Balance",
                    "controls": [
                        {
                            "kind": "choice",
                            "key": "wb_mode",
                            "title": "White balance",
                            "options": [{"value": "as_shot", "title": "As shot"}, {"value": "custom", "title": "Custom"}],
                            "default": "as_shot"
                        },
                        {
                            "kind": "slider",
                            "key": "wb_kelvin",
                            "title": "Temperature",
                            "min": 2500, "max": 10000, "step": 50, "default": 5500,
                            "when": {"key": "wb_mode", "equals": "custom"}
                        }
                    ]
                },
                {
                    "title": "Tone",
                    "controls": [
                        {"kind": "slider", "key": "exposure_ev", "title": "Exposure", "min": -5.0, "max": 5.0, "step": 0.05, "default": 0.0}
                    ]
                }
            ],
            "defaults": {"wb_mode": "as_shot", "wb_kelvin": 5500, "exposure_ev": 0.0}
        }))
        .unwrap();

        let empty = json!({});
        assert_eq!(catalog.modified_count(&empty), 0);
        let kelvin = catalog.control("wb_kelvin").unwrap();
        assert!(!catalog.control_visible(kelvin, &empty));

        let custom = json!({"wb_mode": "custom", "exposure_ev": 0.5});
        assert!(catalog.control_visible(kelvin, &custom));
        assert_eq!(catalog.modified_count(&custom), 2);
        assert_eq!(catalog.profile_name("np3:gold"), "Gold 200");

        let sections = catalog.profile_sections("");
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].title, "Custom (.NP3)");
        assert_eq!(sections[1].stocks.len(), 2);
        let filtered = catalog.profile_sections("gold");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].stocks[0].id, "np3:gold");
    }

    #[cfg(unix)]
    #[test]
    fn client_roundtrips_json_lines_and_export_finishes_image() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("negs-plugin-roundtrip-{}", engine::unique_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("mock_worker.py");
        std::fs::write(
            &script,
            r#"#!/usr/bin/env python3
import json, sys

for line in sys.stdin:
    req = json.loads(line)
    cmd = req.get("command")
    rid = req.get("id")
    if cmd == "catalog":
        res = {"id": "mock", "name": "Mock", "default_profile": "std", "profiles": [{"id": "std", "name": "Standard", "group": "Built-in"}], "controls": [], "defaults": {}}
    elif cmd == "render":
        w, h = 8, 6
        out = req["output_path"]
        depth = req.get("bit_depth", 8)
        if depth == 16:
            import struct
            buf = struct.pack(f"<{w*h*3}H", *([32768, 16384, 8192] * (w * h)))
            ch = 3
        else:
            buf = bytes([128, 64, 32, 255] * (w * h))
            ch = 4
        with open(out, "wb") as f:
            f.write(buf)
        res = {"width": w, "height": h, "photo_width": w, "photo_height": h, "source_width": w, "source_height": h, "channels": ch, "color_space": "sRGB", "display_color_space": "sRGB"}
    else:
        print(json.dumps({"id": rid, "error": f"unknown {cmd}"}), flush=True)
        continue
    print(json.dumps({"id": rid, "result": res}), flush=True)
"#,
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            dir.join("plugin.json"),
            serde_json::to_vec(&json!({
                "id": "mock",
                "name": "Mock",
                "executable": "mock_worker.py",
                "extensions": ["nef"]
            }))
            .unwrap(),
        )
        .unwrap();

        let installed = discover_in(&dir.parent().unwrap_or(&dir))
            .into_iter()
            .find(|p| p.dir == dir)
            .unwrap_or_else(|| InstalledPlugin {
                manifest: PluginManifest {
                    id: "mock".into(),
                    name: "Mock".into(),
                    executable: PathBuf::from("mock_worker.py"),
                    args: vec![],
                    extensions: vec!["nef".into()],
                    protocol: 1,
                },
                dir: dir.clone(),
                executable: script.clone(),
            });

        let client = PluginClient::start(installed.clone()).unwrap();
        let (_, cat_val) = client.call(json!({"command": "catalog"}), Duration::from_secs(10)).unwrap();
        let cat: PluginCatalog = serde_json::from_value(cat_val).unwrap();
        assert_eq!(cat.id, "mock");
        assert_eq!(cat.default_profile, "std");
        client.stop();

        // Test export finishing (with 90-degree rotation to exercise ImageBuf finishing path).
        let src = dir.join("fake.nef");
        std::fs::write(&src, b"not-a-real-nef").unwrap();
        let dst = dir.join("out.jpg");
        let req = ExternalExportRequest {
            job: PluginManager::from_installed(vec![installed]).job(&src, &crate::state::Developer {
                plugin: "mock".into(), profile: "std".into(), params: json!({}),
            }).unwrap(),
            destination: dst.clone(),
            crop: None,
            rotation: 1,
            flip: false,
            vignette: VignetteParams::default(),
            border: None,
            data_dir: None,
            size: ExportSize::FULL,
            save: SaveSettings { bit_depth: 8, color_space: 0, jpeg_quality: 95 },
            rating: None,
        };
        run_external_export(&req, &ExportHandle::default()).unwrap();
        let saved = image::open(&dst).unwrap();
        assert_eq!((saved.width(), saved.height()), (6, 8));

        // This legacy mock accepts arbitrary ids. The host must refuse a
        // missing profile before replacing an existing file.
        let original = std::fs::read(&dst).unwrap();
        let mut req = req;
        req.job.dev.profile = "gone".into();
        assert!(run_external_export(&req, &ExportHandle::default()).unwrap_err().to_string().contains("gone"));
        assert_eq!(std::fs::read(&dst).unwrap(), original);
        req.job.dev.profile = "std".into();
        req.job.revision = Some("old".into());
        assert!(req.job.preview(1, 320, "sRGB").unwrap_err().to_string().contains("changed"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Optional end-to-end check of a separately packaged developer. No
/// vendor code, sample files or personal plugin settings are required by CI.
#[cfg(test)]
#[test]
#[ignore = "set NEGS_TEST_PLUGINS_DIR and NEGS_TEST_RAW to an unpacked plugin folder and a sample"]
fn packaged_plugin_develops_and_exports() {
    let source = PathBuf::from(std::env::var_os("NEGS_TEST_RAW").unwrap());
    let root = PathBuf::from(std::env::var_os("NEGS_TEST_PLUGINS_DIR").unwrap());
    let mut plugins = PluginManager::from_installed(discover_in(&root));
    let plugin = plugins.for_path(&source)[0].clone();
    let client = PluginClient::start(plugin.clone()).unwrap();
    let (_, value) = client.call(json!({"command":"catalog"}), Duration::from_secs(60)).unwrap();
    let catalog = PluginCatalog::parse(plugin.id(), value).unwrap();
    client.stop();
    let dev = crate::state::Developer { plugin: plugin.id().into(), profile: catalog.default_profile.clone(), params: json!({}) };
    plugins.set_catalog(dev.plugin.clone(), catalog);
    let job = plugins.job(&source, &dev).unwrap();
    let (preview, w, h, _) = job.preview(1, 1500, "sRGB").unwrap();
    assert_eq!(preview.len(), (w * h * 4) as usize);
    let (thumb, tw, th, _) = job.thumbnail(2, 384).unwrap();
    assert_eq!(thumb.len(), (tw * th * 4) as usize);
    let destination = std::env::temp_dir().join(format!("negs-export-{}.jpg", engine::unique_id()));
    let request = ExternalExportRequest {
        job, destination: destination.clone(), crop: None, rotation: 0, flip: false,
        vignette: VignetteParams::default(), border: None, data_dir: None,
        size: ExportSize { edge: Edge::Long, pixels: 640 },
        save: SaveSettings { bit_depth: 8, color_space: 0, jpeg_quality: 95 }, rating: None,
    };
    run_external_export(&request, &ExportHandle::default()).unwrap();
    let (w, h) = image::image_dimensions(&destination).unwrap();
    std::fs::remove_file(destination).unwrap();
    assert_eq!(w.max(h), 640);
}
