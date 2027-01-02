//! Out-of-process external developer plugins.
//!
//! A plugin is an external executable (discovered via `plugin.json` under the
//! user's `plugins/` folder or `NEGS_PLUGINS_DIR`) that develops camera RAW
//! files into unturned RGB8/RGB16 (or legacy RGBA8) buffers streamed directly
//! over `stdout` after each newline-delimited JSON reply. Negs remains
//! completely agnostic to any vendor SDK: it renders the inspector from the
//! plugin's declarative `catalog` response and finishes previews and exports
//! with its own `spektrafilm-io` crop, vignette, border, resize, EXIF and ICC
//! pipeline.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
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
/// Maximum raw pixel payload accepted in a single plugin frame reply (1.5 GiB).
pub const MAX_FRAME_BYTES: u64 = 256 * 1024 * 1024 * 6;
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_millis(250);
const STDOUT_BUF_CAPACITY: usize = 256 * 1024;

/// Converts a raw 8-bit plugin frame (`RGB8` or `RGBA8`) into `RGBA8`,
/// validating dimensions and exact byte count.
pub(crate) fn decode_rgba8(raw: Vec<u8>, width: u32, height: u32, channels: usize) -> Result<Vec<u8>> {
    ensure!(
        width > 0 && height > 0 && width <= crate::picture::MAX_PREVIEW && height <= crate::picture::MAX_PREVIEW,
        "Invalid plugin preview dimensions"
    );
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| anyhow!("Invalid plugin preview dimensions"))?;
    match channels {
        3 => {
            let expected = pixels.checked_mul(3).ok_or_else(|| anyhow!("Invalid plugin preview dimensions"))?;
            ensure!(raw.len() == expected, "Invalid plugin preview buffer (expected {expected}, got {})", raw.len());
            let mut rgba = Vec::with_capacity(pixels * 4);
            for rgb in raw.chunks_exact(3) {
                rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
            Ok(rgba)
        }
        4 => {
            let expected = pixels.checked_mul(4).ok_or_else(|| anyhow!("Invalid plugin preview dimensions"))?;
            ensure!(raw.len() == expected, "Invalid plugin preview buffer (expected {expected}, got {})", raw.len());
            Ok(raw)
        }
        other => bail!("Developer plugin returned unsupported channel count {other}"),
    }
}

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

// MARK: Out-of-process JSON + binary-frame worker client (mirrors `EngineClient`)

type Reply = Box<dyn FnOnce(Result<(u64, Value)>) + Send>;
type FrameReply = Box<dyn FnOnce(Result<(u64, Value, Vec<u8>)>) + Send>;
type Wanted = Box<dyn Fn() -> bool + Send>;

enum Message {
    Request {
        command: Value,
        timeout: Duration,
        wanted: Option<Wanted>,
        cancel: Option<ExportHandle>,
        reply: FrameReply,
    },
    Stop,
}

struct Helper {
    child: Child,
    stdin: Option<ChildStdin>,
    replies: Receiver<Result<(Value, Vec<u8>)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Priority {
    Open,
    Thumbnails,
}

struct BusyGuard(Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

struct PidGuard<'a>(Option<&'a ExportHandle>);

impl Drop for PidGuard<'_> {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            handle.set_pid(None);
        }
    }
}

/// Long-lived binary-framed client for one external developer plugin process.
pub struct PluginClient {
    pub plugin: InstalledPlugin,
    pub scratch: Arc<ScratchSpace>,
    sender: Sender<Message>,
    child: Arc<Mutex<Option<u32>>>,
    busy: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    catalog_cache: Arc<Mutex<Option<(u64, PluginCatalog)>>>,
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
        let busy = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        let catalog_cache = Arc::new(Mutex::new(None));
        let worker = Worker {
            plugin: plugin.clone(),
            scratch: scratch.clone(),
            helper: None,
            sequence: 0,
            pid: child.clone(),
            busy: busy.clone(),
            epoch: epoch.clone(),
            priority,
            stopped: stopped.clone(),
        };
        std::thread::Builder::new()
            .name(format!("plugin-{}", plugin.id()))
            .spawn(move || worker.run(receiver))?;
        Ok(Self { plugin, scratch, sender, child, busy, stopped, epoch, catalog_cache })
    }

    pub fn request(&self, command: Value, timeout: Duration, reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static) {
        self.send_json(command, timeout, None, reply);
    }

    pub fn request_while(
        &self,
        command: Value,
        timeout: Duration,
        wanted: impl Fn() -> bool + Send + 'static,
        reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static,
    ) {
        self.send_json(command, timeout, Some(Box::new(wanted)), reply);
    }

    pub fn request_frame(
        &self,
        command: Value,
        timeout: Duration,
        reply: impl FnOnce(Result<(u64, Value, Vec<u8>)>) + Send + 'static,
    ) {
        self.send_frame(command, timeout, None, None, reply);
    }

    pub fn request_frame_while(
        &self,
        command: Value,
        timeout: Duration,
        wanted: impl Fn() -> bool + Send + 'static,
        reply: impl FnOnce(Result<(u64, Value, Vec<u8>)>) + Send + 'static,
    ) {
        self.send_frame(command, timeout, Some(Box::new(wanted)), None, reply);
    }

    /// Blocking JSON-only call for background threads and tests.
    pub fn call(&self, command: Value, timeout: Duration) -> Result<(u64, Value)> {
        let (id, val, _) = self.call_frame(command, timeout)?;
        Ok((id, val))
    }

    /// Blocking frame call returning `(id, result, raw_bytes)`.
    pub fn call_frame(&self, command: Value, timeout: Duration) -> Result<(u64, Value, Vec<u8>)> {
        self.call_frame_with_cancel(command, timeout, None)
    }

    fn call_frame_with_cancel(
        &self,
        command: Value,
        timeout: Duration,
        cancel: Option<ExportHandle>,
    ) -> Result<(u64, Value, Vec<u8>)> {
        let (tx, rx) = mpsc::channel();
        self.send_frame(command, timeout, None, cancel, move |r| {
            let _ = tx.send(r);
        });
        rx.recv().map_err(|_| anyhow!(PLUGIN_STOPPED))?
    }

    /// Returns the validated catalog for the current helper epoch, querying
    /// `"catalog"` only once per spawned worker process.
    pub fn validated_catalog(&self) -> Result<PluginCatalog> {
        self.validated_catalog_with_cancel(None)
    }

    pub(crate) fn validated_catalog_with_cancel(&self, handle: Option<&ExportHandle>) -> Result<PluginCatalog> {
        let epoch = self.helper_epoch();
        if let Some((cached_epoch, catalog)) = self.catalog_cache.lock().unwrap().as_ref()
            && *cached_epoch == epoch
        {
            return Ok(catalog.clone());
        }
        let (_, value, _) = self.call_frame_with_cancel(
            json!({"command": "catalog"}),
            Duration::from_secs(60),
            handle.cloned(),
        )?;
        let actual_epoch = self.helper_epoch();
        let catalog = PluginCatalog::parse(self.plugin.id(), value)?;
        *self.catalog_cache.lock().unwrap() = Some((actual_epoch, catalog.clone()));
        Ok(catalog)
    }

    pub(crate) fn clear_catalog_cache(&self) {
        *self.catalog_cache.lock().unwrap() = None;
    }

    fn send_json(&self, command: Value, timeout: Duration, wanted: Option<Wanted>, reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static) {
        let reply: Reply = Box::new(reply);
        self.send_frame(command, timeout, wanted, None, move |res| {
            reply(res.map(|(id, val, _)| (id, val)));
        });
    }

    fn send_frame(
        &self,
        command: Value,
        timeout: Duration,
        wanted: Option<Wanted>,
        cancel: Option<ExportHandle>,
        reply: impl FnOnce(Result<(u64, Value, Vec<u8>)>) + Send + 'static,
    ) {
        let message = Message::Request { command, timeout, wanted, cancel, reply: Box::new(reply) };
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
        if self.busy.load(Ordering::SeqCst)
            && let Some(pid) = *self.child.lock().unwrap()
        {
            platform::kill_pid(pid);
        }
        let _ = self.sender.send(Message::Stop);
    }
}

/// Thread-safe pool of warm plugin worker clients, keyed by plugin id.
pub struct PluginPool {
    priority: Priority,
    clients: Mutex<HashMap<String, Arc<PluginClient>>>,
}

impl Default for PluginPool {
    fn default() -> Self {
        Self::open()
    }
}

impl PluginPool {
    pub fn open() -> Self {
        Self { priority: Priority::Open, clients: Mutex::new(HashMap::new()) }
    }

    pub fn thumbnails() -> Self {
        Self { priority: Priority::Thumbnails, clients: Mutex::new(HashMap::new()) }
    }

    pub fn client(&self, plugin: &InstalledPlugin) -> Result<Arc<PluginClient>> {
        let mut map = self.clients.lock().unwrap();
        if let Some(existing) = map.get(plugin.id())
            && !existing.stopped.load(Ordering::Relaxed)
        {
            return Ok(existing.clone());
        }
        let client = Arc::new(PluginClient::start_at(plugin.clone(), self.priority)?);
        map.insert(plugin.id().to_string(), client.clone());
        Ok(client)
    }

    pub fn stop_plugin(&self, id: &str) {
        if let Some(client) = self.clients.lock().unwrap().remove(id) {
            client.stop();
        }
    }

    pub fn stop_all(&self) {
        let clients: Vec<_> = self.clients.lock().unwrap().drain().map(|(_, c)| c).collect();
        for client in clients {
            client.stop();
        }
    }
}

impl Drop for PluginPool {
    fn drop(&mut self) {
        self.stop_all();
    }
}

struct Worker {
    plugin: InstalledPlugin,
    scratch: Arc<ScratchSpace>,
    helper: Option<Helper>,
    sequence: u64,
    pid: Arc<Mutex<Option<u32>>>,
    busy: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    priority: Priority,
    stopped: Arc<AtomicBool>,
}

fn read_stdout_packets(stdout: std::process::ChildStdout, sender: Sender<Result<(Value, Vec<u8>)>>) {
    let mut reader = BufReader::with_capacity(STDOUT_BUF_CAPACITY, stdout);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Err(_) => {
                let _ = sender.send(Err(anyhow!(PLUGIN_STOPPED)));
                break;
            }
            Ok(_) => {}
        }
        let reply: Value = match serde_json::from_str(&line) {
            Ok(value) => value,
            Err(error) => {
                let _ = sender.send(Err(anyhow!("The developer plugin sent an invalid response: {error}")));
                break;
            }
        };
        let has_error = reply["error"].as_str().is_some_and(|e| !e.is_empty());
        let byte_len = if has_error {
            0u64
        } else {
            match reply.get("result").and_then(|r| r.get("bytes")) {
                None | Some(Value::Null) => 0u64,
                Some(v) => match v.as_u64() {
                    Some(n) => n,
                    None => {
                        let _ = sender.send(Err(anyhow!("Developer plugin declared an invalid frame byte length.")));
                        break;
                    }
                },
            }
        };
        if byte_len > MAX_FRAME_BYTES {
            let _ = sender.send(Err(anyhow!("Developer plugin frame exceeds maximum size ({byte_len} bytes).")));
            break;
        }
        let mut pixels = Vec::new();
        if byte_len > 0 {
            let Ok(len) = usize::try_from(byte_len) else {
                let _ = sender.send(Err(anyhow!("Developer plugin frame exceeds maximum size ({byte_len} bytes).")));
                break;
            };
            if pixels.try_reserve_exact(len).is_err() {
                let _ = sender.send(Err(anyhow!("Developer plugin frame exceeds available memory ({byte_len} bytes).")));
                break;
            }
            pixels.resize(len, 0);
            if reader.read_exact(&mut pixels).is_err() {
                let _ = sender.send(Err(anyhow!(PLUGIN_STOPPED)));
                break;
            }
        }
        if !reader.buffer().is_empty() {
            let _ = sender.send(Err(anyhow!("Developer plugin wrote more bytes than declared.")));
            break;
        }
        if sender.send(Ok((reply, pixels))).is_err() {
            break;
        }
    }
}

impl Worker {
    fn run(mut self, receiver: Receiver<Message>) {
        while let Ok(message) = receiver.recv() {
            match message {
                Message::Request { command, timeout, wanted, cancel, reply } => {
                    if self.stopped.load(Ordering::Relaxed) {
                        reply(Err(anyhow!(PLUGIN_STOPPED)));
                        continue;
                    }
                    if cancel.as_ref().is_some_and(ExportHandle::cancelled) {
                        reply(Err(Cancelled.into()));
                        continue;
                    }
                    if wanted.is_some_and(|wanted| !wanted()) {
                        reply(Err(anyhow!(Superseded)));
                        continue;
                    }
                    let result = self.exchange(command, timeout, cancel.as_ref());
                    reply(result);
                }
                Message::Stop => break,
            }
        }
        self.close_gracefully();
        self.scratch.remove();
    }

    fn start(&mut self) -> Result<&mut Helper> {
        if self.helper.as_mut().is_some_and(|h| matches!(h.child.try_wait(), Ok(None))) {
            return Ok(self.helper.as_mut().unwrap());
        }
        self.kill_now();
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
            .env("NEGS_SCRATCH_DIR", &self.scratch.directory)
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
        let (sender, replies) = mpsc::channel();
        let reader_name = format!("plugin-reader-{}", self.plugin.id());
        if let Err(error) = std::thread::Builder::new().name(reader_name).spawn(move || {
            read_stdout_packets(stdout, sender);
        }) {
            let _ = child.kill();
            let _ = child.wait();
            *self.pid.lock().unwrap() = None;
            return Err(error.into());
        }
        Ok(self.helper.insert(Helper { child, stdin: Some(stdin), replies }))
    }

    fn close_gracefully(&mut self) {
        if let Some(mut helper) = self.helper.take() {
            drop(helper.stdin.take());
            let deadline = Instant::now() + GRACEFUL_STOP_TIMEOUT;
            loop {
                match helper.child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    _ => {
                        let _ = helper.child.kill();
                        let _ = helper.child.wait();
                        break;
                    }
                }
            }
        }
        *self.pid.lock().unwrap() = None;
    }

    fn kill_now(&mut self) {
        if let Some(mut helper) = self.helper.take() {
            drop(helper.stdin.take());
            let _ = helper.child.kill();
            let _ = helper.child.wait();
        }
        *self.pid.lock().unwrap() = None;
    }

    fn exchange(
        &mut self,
        mut command: Value,
        timeout: Duration,
        cancel: Option<&ExportHandle>,
    ) -> Result<(u64, Value, Vec<u8>)> {
        self.busy.store(true, Ordering::SeqCst);
        let _busy = BusyGuard(self.busy.clone());
        let _pid_guard = PidGuard(cancel);

        self.sequence += 1;
        let id = self.sequence;
        command["id"] = json!(id);
        let mut line = serde_json::to_vec(&command)?;
        line.push(b'\n');
        let plugin_id = self.plugin.id().to_string();
        let plugin_name = self.plugin.name().to_string();
        if cancel.is_some_and(ExportHandle::cancelled) {
            return Err(Cancelled.into());
        }
        let helper = self.start()?;
        if let Some(handle) = cancel {
            handle.set_pid(Some(helper.child.id()));
        }
        let started = crate::trace::enabled().then(Instant::now);
        crate::trace::event("plugin_send", || json!({"plugin": plugin_id, "request": id, "command": command["command"]}));
        let packet = (|| -> Result<(Value, Vec<u8>)> {
            let stdin = helper.stdin.as_mut().ok_or_else(|| anyhow!(PLUGIN_STOPPED))?;
            stdin.write_all(&line).map_err(|_| anyhow!(PLUGIN_STOPPED))?;
            stdin.flush().map_err(|_| anyhow!(PLUGIN_STOPPED))?;
            match helper.replies.recv_timeout(timeout) {
                Ok(packet) => packet,
                Err(RecvTimeoutError::Disconnected) => bail!(PLUGIN_STOPPED),
                Err(RecvTimeoutError::Timeout) => bail!(
                    "The {plugin_name} developer plugin stopped responding after {} s and was restarted.",
                    timeout.as_secs()
                ),
            }
        })();
        crate::trace::event("plugin_reply", || {
            json!({"plugin": self.plugin.id(), "request": id, "command": command["command"], "ok": packet.is_ok(), "ms": started.map(engine::elapsed_ms)})
        });
        let (reply, pixels) = match packet {
            Ok(packet) => packet,
            Err(error) => {
                self.kill_now();
                return Err(error);
            }
        };
        if reply["id"].as_u64() != Some(id) {
            self.kill_now();
            bail!("Developer plugin response is out of sequence.");
        }
        if let Some(error) = reply["error"].as_str().filter(|e| !e.is_empty()) {
            bail!("{error}");
        }
        Ok((id, reply["result"].clone(), pixels))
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

#[cfg(unix)]
fn sweep_legacy_nikon_swap() {
    static SWEPT: std::sync::Once = std::sync::Once::new();
    SWEPT.call_once(|| {
        let Ok(entries) = std::fs::read_dir("/tmp") else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(pid_str) = name.strip_prefix("negs_nikon_vm_").and_then(|s| s.strip_suffix(".tmp")) else {
                continue;
            };
            let Ok(pid) = pid_str.parse::<u32>() else { continue };
            if !platform::pid_running(pid) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    });
}

impl PluginManager {
    pub fn discover() -> Self {
        #[cfg(unix)]
        sweep_legacy_nikon_swap();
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
    fn request(
        &self,
        client: &PluginClient,
        mut command: Value,
        timeout: Duration,
        cancel: Option<&ExportHandle>,
    ) -> Result<(Value, Vec<u8>)> {
        let catalog = client.validated_catalog_with_cancel(cancel)?;
        let profile = catalog.saved_profile(&self.dev.profile)?;
        ensure!(self.revision.as_ref().is_none_or(|rev| *rev == profile.revision),
                "Profile “{}” changed on disk. Reload profiles before continuing.", profile.name);
        command["input"] = json!(self.source);
        command["profile"] = json!(profile.id);
        if !profile.revision.is_empty() {
            command["profile_revision"] = json!(profile.revision);
        }
        command["params"] = catalog.resolved_params(&self.dev.params);
        let (_, result, raw) = client.call_frame_with_cancel(command, timeout, cancel.cloned())?;
        Ok((result, raw))
    }

    pub fn preview(&self, generation: u64, long_side: u32, space: &str) -> Result<(Vec<u8>, u32, u32, bool)> {
        let pool = PluginPool::thumbnails();
        self.preview_with(&pool, generation, long_side, space)
    }

    pub fn preview_with(&self, pool: &PluginPool, generation: u64, long_side: u32, space: &str) -> Result<(Vec<u8>, u32, u32, bool)> {
        self.frame_with(pool, generation, long_side, space, false)
    }

    pub fn thumbnail(&self, generation: u64, long_side: u32) -> Result<(Vec<u8>, u32, u32, bool)> {
        let pool = PluginPool::thumbnails();
        self.thumbnail_with(&pool, generation, long_side)
    }

    pub fn thumbnail_with(&self, pool: &PluginPool, generation: u64, long_side: u32) -> Result<(Vec<u8>, u32, u32, bool)> {
        self.frame_with(pool, generation, long_side, "sRGB", true)
    }

    fn frame_with(&self, pool: &PluginPool, generation: u64, side: u32, space: &str, thumbnail: bool) -> Result<(Vec<u8>, u32, u32, bool)> {
        let client = pool.client(&self.plugin)?;
        let (mut command, timeout) = if thumbnail {
            (json!({"command":"thumbnail", "long_side":side}), engine::timeout_for("thumbnail"))
        } else {
            (json!({"command":"render", "max_long_side":side, "bit_depth":8, "quality":"high"}), engine::timeout_for("render"))
        };
        command["source_generation"] = json!(generation);
        command["color_space"] = json!(space);
        let (result, raw) = self.request(&client, command, timeout, None)?;
        let (w, h) = (json::number(&result["width"]) as u32, json::number(&result["height"]) as u32);
        let channels = result["channels"].as_u64().unwrap_or(3) as usize;
        let rgba = decode_rgba8(raw, w, h, channels)?;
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

/// Runs a full-resolution external developer export using a dedicated worker.
pub fn run_external_export(request: &ExternalExportRequest, handle: &ExportHandle) -> Result<()> {
    run_external_export_with(request, handle, None)
}

/// Runs a full-resolution external developer export and finishes it with
/// Negs's `spektrafilm-io` crop, vignette, flip/rotate, border, resize, EXIF,
/// ICC and XMP pipeline. When `pool` is `Some`, reuses its warm worker across
/// items in a batch. Runs on a worker thread.
pub fn run_external_export_with(
    request: &ExternalExportRequest,
    handle: &ExportHandle,
    pool: Option<&PluginPool>,
) -> Result<()> {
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

    let owned_client;
    let client = match pool {
        Some(pool) => pool.client(&request.job.plugin)?,
        None => {
            owned_client = Arc::new(PluginClient::start(request.job.plugin.clone())?);
            owned_client.clone()
        }
    };
    let command = json!({
        "command": "render",
        "source_generation": 1,
        "bit_depth": bit_depth,
        "color_space": color_space,
    });
    let outcome = request.job.request(&client, command, Duration::from_secs(20 * 60), Some(handle));
    if pool.is_none() {
        client.stop();
    }
    let (result, raw) = match outcome {
        Ok(pair) => pair,
        Err(_) if handle.cancelled() => return Err(Cancelled.into()),
        Err(error) => return Err(error),
    };
    if handle.cancelled() {
        return Err(Cancelled.into());
    }

    let width = json::number(&result["width"]) as u32;
    let height = json::number(&result["height"]) as u32;
    let channels = result["channels"].as_u64().unwrap_or(3) as usize;
    let actual_space = result["color_space"].as_str().unwrap_or(color_space);
    ensure!(width > 0 && height > 0, "Developer plugin returned invalid dimensions");
    ensure!(channels == 3 || channels == 4, "Developer plugin returned unsupported channel count {channels}");

    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| anyhow!("Developer plugin returned invalid dimensions"))?;
    let expected_bytes = pixels
        .checked_mul(channels)
        .and_then(|n| n.checked_mul(if bit_depth == 16 { 2 } else { 1 }))
        .ok_or_else(|| anyhow!("Developer plugin returned invalid dimensions"))?;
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

    fn find_python() -> PathBuf {
        for candidate in ["python3", "python"] {
            let mut cmd = Command::new(candidate);
            cmd.arg("--version").stdout(Stdio::null()).stderr(Stdio::null());
            platform::configure_command_no_window(&mut cmd);
            if cmd.status().is_ok_and(|s| s.success()) {
                return PathBuf::from(candidate);
            }
        }
        panic!("python3 or python is required on PATH for plugin framing tests");
    }

    fn write_python_plugin(dir: &Path, id: &str, script_body: &str) -> InstalledPlugin {
        std::fs::create_dir_all(dir).unwrap();
        let script = dir.join("mock_worker.py");
        std::fs::write(&script, script_body).unwrap();
        let python = find_python();
        InstalledPlugin {
            manifest: PluginManifest {
                id: id.into(),
                name: "Mock".into(),
                executable: python.clone(),
                args: vec!["mock_worker.py".into()],
                extensions: vec!["nef".into()],
                protocol: PROTOCOL_VERSION,
            },
            dir: dir.to_path_buf(),
            executable: python,
        }
    }

    #[test]
    fn client_roundtrips_stdout_frames_and_export_finishes_image() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-roundtrip-{}", engine::unique_id()));
        let installed = write_python_plugin(
            &dir,
            "mock",
            r#"import json, struct, sys

out = sys.stdout.buffer
def send(obj, payload=b""):
    out.write((json.dumps(obj) + "\n").encode("utf-8"))
    if payload:
        out.write(payload)
    out.flush()

for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    assert "output_path" not in req and "preview_path" not in req
    cmd = req.get("command")
    rid = req.get("id")
    if cmd == "catalog":
        send({"id": rid, "result": {"id": "mock", "name": "Mock", "default_profile": "std", "profiles": [{"id": "std", "name": "Standard", "group": "Built-in"}], "controls": [], "defaults": {}}})
    elif cmd == "render":
        w, h = 8, 6
        depth = req.get("bit_depth", 8)
        if depth == 16:
            buf = struct.pack(f"<{w*h*3}H", *([32768, 16384, 8192] * (w * h)))
        else:
            buf = bytes([128, 64, 32] * (w * h))
        send({"id": rid, "result": {"width": w, "height": h, "photo_width": w, "photo_height": h, "source_width": w, "source_height": h, "channels": 3, "bytes": len(buf), "color_space": "sRGB", "display_color_space": "sRGB"}}, buf)
    else:
        send({"id": rid, "error": f"unknown {cmd}"})
"#,
        );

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

        // The host must refuse a missing profile before replacing an existing file.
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

    #[test]
    fn adversarial_error_keeps_same_worker_pid_alive() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-adv-err-{}", engine::unique_id()));
        let installed = write_python_plugin(
            &dir,
            "adv-err",
            r#"import json, os, sys
out = sys.stdout.buffer
for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    rid = req["id"]
    if req.get("fail"):
        out.write((json.dumps({"id": rid, "error": "bad params"}) + "\n").encode("utf-8"))
        out.flush()
    else:
        buf = bytes([10, 20, 30] * 4)
        res = {"width": 2, "height": 2, "channels": 3, "bytes": len(buf), "pid": os.getpid()}
        out.write((json.dumps({"id": rid, "result": res}) + "\n").encode("utf-8"))
        out.write(buf)
        out.flush()
"#,
        );
        let client = PluginClient::start(installed).unwrap();
        let (_, r1, b1) = client.call_frame(json!({"command": "render"}), Duration::from_secs(10)).unwrap();
        assert_eq!(b1.len(), 12);
        let err = client.call_frame(json!({"command": "render", "fail": true}), Duration::from_secs(10)).unwrap_err();
        assert!(err.to_string().contains("bad params"));
        let (_, r2, b2) = client.call_frame(json!({"command": "render"}), Duration::from_secs(10)).unwrap();
        assert_eq!(r1["pid"], r2["pid"], "JSON error must keep aligned worker alive");
        assert_eq!(b2.len(), 12);
        client.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adversarial_mid_frame_death_restarts_worker() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-adv-die-{}", engine::unique_id()));
        let installed = write_python_plugin(
            &dir,
            "adv-die",
            r#"import json, os, sys
out = sys.stdout.buffer
for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    rid = req["id"]
    if req.get("die"):
        res = {"width": 4, "height": 4, "channels": 3, "bytes": 48}
        out.write((json.dumps({"id": rid, "result": res}) + "\n").encode("utf-8"))
        out.write(b"12345")
        out.flush()
        os._exit(2)
    buf = bytes([1, 2, 3] * 12)
    res = {"width": 2, "height": 2, "channels": 3, "bytes": 12, "pid": os.getpid()}
    out.write((json.dumps({"id": rid, "result": res}) + "\n").encode("utf-8"))
    out.write(buf[:12])
    out.flush()
"#,
        );
        let client = PluginClient::start(installed).unwrap();
        let (_, r1, _) = client.call_frame(json!({"command": "render"}), Duration::from_secs(10)).unwrap();
        let err = client.call_frame(json!({"command": "render", "die": true}), Duration::from_secs(10)).unwrap_err();
        assert!(err.to_string().contains(PLUGIN_STOPPED), "{err}");
        let (_, r2, b2) = client.call_frame(json!({"command": "render"}), Duration::from_secs(10)).unwrap();
        assert_ne!(r1["pid"], r2["pid"]);
        assert_eq!(b2.len(), 12);
        client.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adversarial_hang_mid_frame_times_out_and_restarts() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-adv-hang-{}", engine::unique_id()));
        let installed = write_python_plugin(
            &dir,
            "adv-hang",
            r#"import json, os, sys, time
out = sys.stdout.buffer
for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    rid = req["id"]
    if req.get("hang"):
        res = {"width": 4, "height": 4, "channels": 3, "bytes": 48}
        out.write((json.dumps({"id": rid, "result": res}) + "\n").encode("utf-8"))
        out.write(b"123")
        out.flush()
        time.sleep(30)
    buf = bytes([7, 8, 9] * 4)
    res = {"width": 2, "height": 2, "channels": 3, "bytes": len(buf), "pid": os.getpid()}
    out.write((json.dumps({"id": rid, "result": res}) + "\n").encode("utf-8"))
    out.write(buf)
    out.flush()
"#,
        );
        let client = PluginClient::start(installed).unwrap();
        let (_, r1, _) = client.call_frame(json!({"command": "render"}), Duration::from_secs(10)).unwrap();
        let start = Instant::now();
        let err = client.call_frame(json!({"command": "render", "hang": true}), Duration::from_millis(400)).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(err.to_string().contains("stopped responding"), "{err}");
        let (_, r2, b2) = client.call_frame(json!({"command": "render"}), Duration::from_secs(10)).unwrap();
        assert_ne!(r1["pid"], r2["pid"]);
        assert_eq!(b2.len(), 12);
        client.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adversarial_short_and_truncated_frames_error_without_hanging() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-adv-short-{}", engine::unique_id()));
        let installed = write_python_plugin(
            &dir,
            "adv-short",
            r#"import json, sys
out = sys.stdout.buffer
for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    rid = req["id"]
    mode = req["mode"]
    if mode == "short_decl":
        buf = bytes([1, 2, 3, 4])
        res = {"width": 2, "height": 2, "channels": 3, "bytes": len(buf)}
        out.write((json.dumps({"id": rid, "result": res}) + "\n").encode("utf-8"))
        out.write(buf)
        out.flush()
    elif mode == "eof_early":
        res = {"width": 2, "height": 2, "channels": 3, "bytes": 12}
        out.write((json.dumps({"id": rid, "result": res}) + "\n").encode("utf-8"))
        out.write(b"1234")
        out.flush()
        sys.exit(0)
"#,
        );
        let client = PluginClient::start(installed).unwrap();
        let (_, res, raw) = client.call_frame(json!({"command": "render", "mode": "short_decl"}), Duration::from_secs(10)).unwrap();
        let err = decode_rgba8(raw, res["width"].as_u64().unwrap() as u32, res["height"].as_u64().unwrap() as u32, 3).unwrap_err();
        assert!(err.to_string().contains("Invalid plugin preview buffer"), "{err}");
        let err = client.call_frame(json!({"command": "render", "mode": "eof_early"}), Duration::from_secs(10)).unwrap_err();
        assert!(err.to_string().contains(PLUGIN_STOPPED), "{err}");
        client.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adversarial_oversized_and_trailing_bytes_rejected_and_restarted() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-adv-big-{}", engine::unique_id()));
        let installed = write_python_plugin(
            &dir,
            "adv-big",
            &format!(
                r#"import json, os, sys
out = sys.stdout.buffer
for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    rid = req["id"]
    mode = req["mode"]
    if mode == "too_big_dims":
        buf = bytes([0] * 20)
        res = {{"width": 2, "height": 2, "channels": 3, "bytes": len(buf)}}
        out.write((json.dumps({{"id": rid, "result": res}}) + "\n").encode("utf-8"))
        out.write(buf)
        out.flush()
    elif mode == "too_big_max":
        res = {{"width": 2, "height": 2, "channels": 3, "bytes": {too_big}}}
        out.write((json.dumps({{"id": rid, "result": res}}) + "\n").encode("utf-8"))
        out.flush()
    elif mode == "trailing":
        buf = bytes([1, 2, 3] * 4) + b"EXTRA"
        res = {{"width": 2, "height": 2, "channels": 3, "bytes": 12}}
        out.write((json.dumps({{"id": rid, "result": res}}) + "\n").encode("utf-8"))
        out.write(buf)
        out.flush()
    elif mode == "ok":
        buf = bytes([5, 6, 7] * 4)
        res = {{"width": 2, "height": 2, "channels": 3, "bytes": 12, "pid": os.getpid()}}
        out.write((json.dumps({{"id": rid, "result": res}}) + "\n").encode("utf-8"))
        out.write(buf)
        out.flush()
"#,
                too_big = MAX_FRAME_BYTES + 1
            ),
        );
        let client = PluginClient::start(installed).unwrap();

        let (_, res, raw) = client.call_frame(json!({"command": "render", "mode": "too_big_dims"}), Duration::from_secs(10)).unwrap();
        assert!(decode_rgba8(raw, res["width"].as_u64().unwrap() as u32, res["height"].as_u64().unwrap() as u32, 3).is_err());

        let err = client.call_frame(json!({"command": "render", "mode": "too_big_max"}), Duration::from_secs(10)).unwrap_err();
        assert!(err.to_string().contains("maximum size"), "{err}");

        let (_, r1, _) = client.call_frame(json!({"command": "render", "mode": "ok"}), Duration::from_secs(10)).unwrap();
        let err = client.call_frame(json!({"command": "render", "mode": "trailing"}), Duration::from_secs(10)).unwrap_err();
        assert!(err.to_string().contains("more bytes than declared"), "{err}");
        let (_, r2, b2) = client.call_frame(json!({"command": "render", "mode": "ok"}), Duration::from_secs(10)).unwrap();
        assert_ne!(r1["pid"], r2["pid"], "desynced worker must be restarted");
        assert_eq!(b2.len(), 12);

        client.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adversarial_superseded_request_skipped_and_inflight_drained() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-adv-sup-{}", engine::unique_id()));
        let installed = write_python_plugin(
            &dir,
            "adv-sup",
            r#"import json, os, sys, time
out = sys.stdout.buffer
for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    rid = req["id"]
    if req.get("slow"):
        time.sleep(0.15)
    buf = bytes([req.get("tag", 1)] * 12)
    res = {"width": 2, "height": 2, "channels": 3, "bytes": 12, "pid": os.getpid()}
    out.write((json.dumps({"id": rid, "result": res}) + "\n").encode("utf-8"))
    out.write(buf)
    out.flush()
"#,
        );
        let client = PluginClient::start(installed).unwrap();
        let (tx1, rx1) = mpsc::channel();
        let (tx2, rx2) = mpsc::channel();
        let (tx3, rx3) = mpsc::channel();

        let keep_first = Arc::new(AtomicBool::new(true));
        let k1 = keep_first.clone();
        client.request_frame_while(json!({"command": "render", "slow": true, "tag": 1}), Duration::from_secs(10), move || k1.load(Ordering::SeqCst), move |r| { let _ = tx1.send(r); });
        // Queued second request becomes unwanted before its turn.
        client.request_frame_while(json!({"command": "render", "tag": 2}), Duration::from_secs(10), || false, move |r| { let _ = tx2.send(r); });
        client.request_frame(json!({"command": "render", "tag": 3}), Duration::from_secs(10), move |r| { let _ = tx3.send(r); });
        // Flip wanted=false after first was sent; in-flight frame must still drain cleanly.
        std::thread::sleep(Duration::from_millis(30));
        keep_first.store(false, Ordering::SeqCst);

        let (_, r1, b1) = rx1.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(b1[0], 1);
        let e2 = rx2.recv_timeout(Duration::from_secs(5)).unwrap().unwrap_err();
        assert!(e2.is::<Superseded>(), "{e2}");
        let (_, r3, b3) = rx3.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(b3[0], 3);
        assert_eq!(r1["pid"], r3["pid"], "worker stays alive after draining in-flight frame");

        client.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plugin_pool_reuses_worker_and_stops_gracefully_on_stdin_eof() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-pool-{}", engine::unique_id()));
        let marker = dir.join("cleanup.ok");
        let pid_log = dir.join("pids.log");
        let cat_log = dir.join("catalogs.log");
        let installed = write_python_plugin(
            &dir,
            "adv-pool",
            &format!(
                r#"import json, os, pathlib, sys
scratch = os.environ.get("NEGS_SCRATCH_DIR", "")
assert scratch and pathlib.Path(scratch).is_dir()
swap = pathlib.Path(scratch) / f"negs_nikon_vm_{{os.getpid()}}.tmp"
swap.write_bytes(b"swap")
with open({pid_log:?}, "a") as f:
    f.write(f"{{os.getpid()}}\n")
out = sys.stdout.buffer
for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    rid = req["id"]
    if req["command"] == "catalog":
        with open({cat_log:?}, "a") as f:
            f.write("1\n")
        res = {{"id": "adv-pool", "name": "Mock", "default_profile": "std", "profiles": [{{"id": "std", "name": "Standard", "group": "Test"}}], "controls": [], "defaults": {{}}}}
        out.write((json.dumps({{"id": rid, "result": res}}) + "\n").encode("utf-8"))
        out.flush()
    else:
        buf = bytes([9, 8, 7] * 4)
        res = {{"width": 2, "height": 2, "channels": 3, "bytes": 12, "display_color_space": "sRGB"}}
        out.write((json.dumps({{"id": rid, "result": res}}) + "\n").encode("utf-8"))
        out.write(buf)
        out.flush()
# Clean stdin EOF exit path (must run without SIGKILL).
swap.unlink(missing_ok=True)
pathlib.Path({marker:?}).write_text("clean")
"#,
                pid_log = pid_log.to_string_lossy(),
                cat_log = cat_log.to_string_lossy(),
                marker = marker.to_string_lossy(),
            ),
        );
        let src = dir.join("fake.nef");
        std::fs::write(&src, b"x").unwrap();
        let manager = PluginManager::from_installed(vec![installed]);
        let job = manager.job(&src, &crate::state::Developer {
            plugin: "adv-pool".into(), profile: "std".into(), params: json!({}),
        }).unwrap();
        let pool = PluginPool::open();
        let (p1, w1, h1, _) = job.preview_with(&pool, 1, 320, "sRGB").unwrap();
        let (p2, w2, h2, _) = job.preview_with(&pool, 2, 320, "sRGB").unwrap();
        assert_eq!((w1, h1, p1.len()), (2, 2, 16));
        assert_eq!((w2, h2, p2.len()), (2, 2, 16));
        assert_eq!(std::fs::read_to_string(&pid_log).unwrap().lines().count(), 1, "two renders must share one PID");
        assert_eq!(std::fs::read_to_string(&cat_log).unwrap().lines().count(), 1, "two renders must share one catalog call");
        pool.stop_all();
        let deadline = Instant::now() + Duration::from_secs(2);
        while !marker.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(marker.exists(), "worker must exit gracefully on stdin EOF and clean up its swap marker");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_cancel_kills_inflight_worker_promptly_and_preserves_destination() {
        let dir = std::env::temp_dir().join(format!("negs-plugin-adv-cancel-{}", engine::unique_id()));
        let started = dir.join("started");
        let installed = write_python_plugin(
            &dir,
            "adv-cancel",
            &format!(
                r#"import json, pathlib, sys, time
out = sys.stdout.buffer
for line in sys.stdin.buffer:
    req = json.loads(line.decode("utf-8"))
    rid = req["id"]
    if req["command"] == "catalog":
        res = {{"id": "adv-cancel", "name": "Mock", "default_profile": "std", "profiles": [{{"id": "std", "name": "Standard", "group": "Test"}}], "controls": [], "defaults": {{}}}}
        out.write((json.dumps({{"id": rid, "result": res}}) + "\n").encode("utf-8"))
        out.flush()
    else:
        pathlib.Path({started:?}).write_text("1")
        time.sleep(10)
"#,
                started = started.to_string_lossy(),
            ),
        );
        let src = dir.join("fake.nef");
        std::fs::write(&src, b"x").unwrap();
        let dst = dir.join("keep.jpg");
        std::fs::write(&dst, b"original-bytes").unwrap();
        let job = PluginManager::from_installed(vec![installed]).job(&src, &crate::state::Developer {
            plugin: "adv-cancel".into(), profile: "std".into(), params: json!({}),
        }).unwrap();
        let req = ExternalExportRequest {
            job,
            destination: dst.clone(),
            crop: None,
            rotation: 0,
            flip: false,
            vignette: VignetteParams::default(),
            border: None,
            data_dir: None,
            size: ExportSize::FULL,
            save: SaveSettings { bit_depth: 8, color_space: 0, jpeg_quality: 95 },
            rating: None,
        };
        let handle = ExportHandle::default();
        let h_cancel = handle.clone();
        let canceller = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !started.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            let t0 = Instant::now();
            h_cancel.cancel();
            t0
        });
        let err = run_external_export(&req, &handle).unwrap_err();
        let cancelled_at = canceller.join().unwrap();
        let elapsed = cancelled_at.elapsed();
        assert!(err.is::<Cancelled>(), "expected Cancelled, got {err}");
        assert!(elapsed < Duration::from_millis(500), "cancel took {elapsed:?}");
        assert_eq!(std::fs::read(&dst).unwrap(), b"original-bytes");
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
