//! The engine's processes: `spektrafilm-native` for previews and Save
//! Preview, `spektrafilm-f64` / `spektrafilm` for exports. Mirrors
//! `Engine.swift`. Every process joins the app's job object, so Windows kills
//! them if Negs dies; pipe I/O runs on worker threads, never the UI thread.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::platform::{self, Job};

pub const STOPPED: &str = "The image engine stopped unexpectedly. Open the image again to retry.";

#[cfg(windows)]
const HELPER_EXE: &str = "spektrafilm-native.exe";
#[cfg(not(windows))]
const HELPER_EXE: &str = "spektrafilm-native";

#[cfg(windows)]
const EXPORTER_EXE: &str = "spektrafilm-f64.exe";
#[cfg(not(windows))]
const EXPORTER_EXE: &str = "spektrafilm-f64";

#[cfg(windows)]
const FAST_EXPORTER_EXE: &str = "spektrafilm.exe";
#[cfg(not(windows))]
const FAST_EXPORTER_EXE: &str = "spektrafilm";

#[derive(Clone, Debug)]
pub struct EnginePaths {
    pub helper: PathBuf,
    /// The reference exporter, `spektrafilm-f64`.
    pub exporter: PathBuf,
    pub data: PathBuf,
    /// The f32 command-line tool `spektrafilm`, for Fast (GPU) export. The
    /// app still starts without it; only a fast export then fails.
    pub fast_exporter: Option<PathBuf>,
}

impl EnginePaths {
    /// Each tool comes from its environment override, else next to the app's
    /// executable (the data also in a Mac bundle's `Contents/Resources`), else `target\release` under `SPEKTRAFILM_ROOT` (default:
    /// the working directory, then the checkout the app was built in).
    pub fn locate() -> Result<Self> {
        let exe_dir = std::env::current_exe()?.parent().map(Path::to_path_buf).unwrap_or_default();
        let mut roots: Vec<PathBuf> = vec![];
        if let Some(root) = std::env::var_os("SPEKTRAFILM_ROOT") {
            roots.push(root.into());
        } else {
            roots.push(std::env::current_dir()?);
            // windows\target\release\Negs.exe in a checkout.
            if let Some(checkout) = exe_dir.ancestors().find(|d| d.join("data").join("profiles").is_dir()) {
                roots.push(checkout.to_path_buf());
            }
        }
        let find = |name: &str, override_var: &str, executable: bool| -> Result<PathBuf> {
            if let Some(path) = std::env::var_os(override_var) {
                return Ok(path.into());
            }
            let mut candidates = vec![exe_dir.join(name)];
            // Negs.app keeps its data in Contents/Resources, beside Contents/MacOS.
            if !executable && let Some(contents) = exe_dir.parent() {
                candidates.push(contents.join("Resources").join(name));
            }
            // A Linux package: the executables in <prefix>/lib/negs, the data
            // in <prefix>/share/negs (`linux/stage.py`), also named by the
            // GTK app's launcher as NEGS_DATA_DIR.
            if !executable && cfg!(not(any(windows, target_os = "macos"))) {
                if let Some(dir) = std::env::var_os("NEGS_DATA_DIR").filter(|_| name == "data") {
                    candidates.push(dir.into());
                }
                if let Some(prefix) = exe_dir.parent().and_then(Path::parent) {
                    candidates.push(prefix.join("share").join("negs").join(name));
                }
            }
            for root in &roots {
                candidates.push(if executable { root.join("target").join("release").join(name) } else { root.join(name) });
            }
            candidates.into_iter().find(|p| p.exists()).ok_or_else(|| {
                anyhow!("Missing {override_var}. Install Negs again, or set SPEKTRAFILM_ROOT to your checkout.")
            })
        };
        Ok(Self {
            helper: find(HELPER_EXE, "SPEKTRAFILM_NATIVE_HELPER", true)?,
            exporter: find(EXPORTER_EXE, "SPEKTRAFILM_F64_CLI", true)?,
            data: find("data", "SPEKTRAFILM_DATA_DIR", false)?,
            fast_exporter: find(FAST_EXPORTER_EXE, "SPEKTRAFILM_F32_CLI", true).ok(),
        })
    }
}

pub(crate) fn unique_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}-{:x}-{:x}", std::process::id(), nanos, COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// Temporary files live in per-launch folders under `%TEMP%\Negs`, each beside
/// a lock file held open (and not shared for writing or deletion) while the
/// folder is in use. A folder whose lock opens was left by a crash; making a
/// new folder removes those, with the export staging files they recorded.
/// The job object already killed their processes.
pub struct ScratchSpace {
    pub directory: PathBuf,
    lock_path: PathBuf,
    lock: Mutex<Option<std::fs::File>>,
}

impl ScratchSpace {
    pub fn new() -> Result<Self> {
        let root = std::env::temp_dir().join("Negs");
        Self::in_root(&root)
    }

    pub fn in_root(root: &Path) -> Result<Self> {
        static CREATE_LOCK: Mutex<()> = Mutex::new(());
        let _guard = CREATE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::fs::create_dir_all(root).context("Could not create temporary files")?;
        Self::sweep(root);
        let id = unique_id();
        let lock_path = root.join(format!("{id}.lock"));
        let lock = platform::open_exclusive_lock(&lock_path, true).context("Could not create temporary files")?;
        let directory = root.join(&id);
        std::fs::create_dir(&directory).context("Could not create temporary files")?;
        Ok(Self { directory, lock_path, lock: Mutex::new(Some(lock)) })
    }

    /// Deletes the folder. The engine calls this when it stops.
    pub fn remove(&self) {
        if self.lock.lock().unwrap().take().is_some() {
            let _ = std::fs::remove_dir_all(&self.directory);
            let _ = std::fs::remove_file(&self.lock_path);
        }
    }

    fn sweep(root: &Path) {
        let Ok(entries) = std::fs::read_dir(root) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("lock") {
                continue;
            }
            // Opening exclusively fails while its launch still holds it.
            let Ok(file) = platform::open_exclusive_lock(&path, false) else { continue };
            let folder = path.with_extension("");
            ExportRecord::abandon(&folder);
            let _ = std::fs::remove_dir_all(&folder);
            drop(file);
            let _ = std::fs::remove_file(&path);
        }
    }
}

impl Drop for ScratchSpace {
    fn drop(&mut self) {
        self.remove();
    }
}

/// What an export puts outside its scratch folder: the staging file beside
/// the destination. Recorded so a crash can be cleaned up.
#[derive(Serialize, Deserialize)]
struct ExportRecord {
    staging: PathBuf,
}

impl ExportRecord {
    const FILE: &'static str = "export.json";

    fn abandon(folder: &Path) {
        let Ok(jobs) = std::fs::read_dir(folder) else { return };
        for job in jobs.flatten() {
            let Ok(data) = std::fs::read(job.path().join(Self::FILE)) else { continue };
            let Ok(record) = serde_json::from_slice::<ExportRecord>(&data) else { continue };
            if record.staging.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".negs-")) {
                let _ = std::fs::remove_file(&record.staging);
            }
        }
    }
}

type Reply = Box<dyn FnOnce(Result<(u64, Value)>) + Send>;
type Wanted = Box<dyn Fn() -> bool + Send>;

/// The answer to a request nobody wanted any more by its turn: it never
/// went to the helper (`EngineClient::request_while`).
#[derive(Clone, Copy, Debug)]
pub struct Superseded;

impl std::fmt::Display for Superseded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("superseded")
    }
}

impl std::error::Error for Superseded {}

enum Message {
    Request { command: Value, timeout: Duration, wanted: Option<Wanted>, reply: Reply },
    Stop,
}

struct Helper {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

/// The helper's JSON-lines protocol on a worker thread. One request at a
/// time, in order; each has a timeout, and a helper that dies or hangs is
/// replaced by the next request.
pub struct EngineClient {
    #[cfg(test)]
    pub paths: EnginePaths,
    pub scratch: Arc<ScratchSpace>,
    sender: Sender<Message>,
    child: Arc<Mutex<Option<u32>>>,
    stopped: Arc<AtomicBool>,
    /// How many helper processes the worker has started. A new helper keeps
    /// nothing of the last one, such as its last render (`Model::render`'s
    /// reuse key).
    epoch: Arc<AtomicU64>,
    /// Tests only: requests whose reply hasn't run yet, and every command
    /// in the order it went to the helper (with its `id`).
    #[cfg(test)]
    pub inflight: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    pub commands: Arc<Mutex<Vec<Value>>>,
}

/// How a helper ranks against the open photograph's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Priority {
    Open,
    /// Below the open photograph's, but its work may soon be waited on.
    Ahead,
    /// Nobody waits: as little power as the system can do it with.
    Thumbnails,
}

impl EngineClient {
    pub fn start(paths: EnginePaths) -> Result<Self> {
        Self::start_at(paths, Priority::Open)
    }

    /// A helper for work nobody waits on (the strip's and grid's
    /// thumbnails), below the photograph's own on the CPU and the GPU: a
    /// flight's or a scroll's frames aren't held behind its develop. The Mac
    /// runs it at utility QoS.
    pub fn start_thumbnails(paths: EnginePaths) -> Result<Self> {
        Self::start_at(paths, Priority::Thumbnails)
    }

    /// A helper for the photographs developed ahead: in the background too,
    /// but not at the Mac's utility QoS, since the next one may be opened
    /// while it develops.
    pub fn start_ahead(paths: EnginePaths) -> Result<Self> {
        Self::start_at(paths, Priority::Ahead)
    }

    fn start_at(paths: EnginePaths, priority: Priority) -> Result<Self> {
        let scratch = Arc::new(ScratchSpace::new()?);
        let (sender, receiver) = mpsc::channel::<Message>();
        let child = Arc::new(Mutex::new(None));
        let stopped = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(0));
        #[cfg(test)]
        let commands = Arc::new(Mutex::new(Vec::new()));
        let worker = Worker {
            paths: paths.clone(),
            scratch: scratch.clone(),
            helper: None,
            sequence: 0,
            pid: child.clone(),
            epoch: epoch.clone(),
            priority,
            lowered: 0,
            #[cfg(test)]
            commands: commands.clone(),
        };
        std::thread::Builder::new().name("engine".into()).spawn(move || worker.run(receiver))?;
        Ok(Self {
            #[cfg(test)]
            paths,
            scratch,
            sender,
            child,
            stopped,
            epoch,
            #[cfg(test)]
            inflight: Arc::default(),
            #[cfg(test)]
            commands,
        })
    }

    /// Sends `command`; `reply` runs on the worker thread with the request's
    /// id and result.
    pub fn request(&self, command: Value, timeout: Duration, reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static) {
        self.send(command, timeout, None, reply);
    }

    /// `request`, unless `wanted` no longer holds when its turn comes: then
    /// the helper never sees it and `reply` gets `Superseded`. The helper
    /// runs one request at a time and can't stop one, so work for a
    /// photograph already left mustn't wait in line (issue #40).
    pub fn request_while(&self, command: Value, timeout: Duration, wanted: impl Fn() -> bool + Send + 'static, reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static) {
        self.send(command, timeout, Some(Box::new(wanted)), reply);
    }

    fn send(&self, command: Value, timeout: Duration, wanted: Option<Wanted>, reply: impl FnOnce(Result<(u64, Value)>) + Send + 'static) {
        if self.stopped.load(Ordering::Relaxed) {
            return;
        }
        #[cfg(test)]
        let reply = {
            let inflight = self.inflight.clone();
            inflight.fetch_add(1, Ordering::SeqCst);
            move |result| {
                reply(result);
                inflight.fetch_sub(1, Ordering::SeqCst);
            }
        };
        #[cfg(test)]
        if self.sender.send(Message::Request { command, timeout, wanted, reply: Box::new(reply) }).is_err() {
            self.inflight.fetch_sub(1, Ordering::SeqCst);
        }
        #[cfg(not(test))]
        let _ = self.sender.send(Message::Request { command, timeout, wanted, reply: Box::new(reply) });
    }

    pub fn directory(&self) -> &Path {
        &self.scratch.directory
    }

    /// The helper process that answers the next request, counted from 1. The
    /// worker starts a new one lazily, at the next request after the last
    /// one exited or was closed (a crash, a timeout), so such a helper counts
    /// as the next epoch already. A reply callback reads the epoch of the
    /// helper that answered: the worker sends nothing else between a request
    /// and its reply.
    pub fn helper_epoch(&self) -> u64 {
        let epoch = self.epoch.load(Ordering::SeqCst);
        let running = (*self.child.lock().unwrap()).is_some_and(pid_running);
        if running { epoch } else { epoch + 1 }
    }

    /// A helper process runs now (a request wouldn't start one).
    pub fn helper_running(&self) -> bool {
        (*self.child.lock().unwrap()).is_some_and(pid_running)
    }

    /// Tests: kills the running helper, as a crash would; the next request
    /// starts another.
    #[cfg(test)]
    pub fn kill_helper(&self) {
        if let Some(pid) = *self.child.lock().unwrap() {
            kill_pid(pid);
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(pid) = *self.child.lock().unwrap() {
            kill_pid(pid);
        }
        let _ = self.sender.send(Message::Stop);
    }
}

fn kill_pid(pid: u32) {
    platform::kill_pid(pid);
}

fn pid_running(pid: u32) -> bool {
    platform::pid_running(pid)
}

struct Worker {
    paths: EnginePaths,
    scratch: Arc<ScratchSpace>,
    helper: Option<Helper>,
    sequence: u64,
    pid: Arc<Mutex<Option<u32>>>,
    epoch: Arc<AtomicU64>,
    /// The helper's rank, and the helper (by `epoch`) whose GPU priority was
    /// lowered.
    priority: Priority,
    lowered: u64,
    #[cfg(test)]
    commands: Arc<Mutex<Vec<Value>>>,
}

impl Worker {
    fn run(mut self, receiver: Receiver<Message>) {
        while let Ok(message) = receiver.recv() {
            match message {
                Message::Request { command, timeout, wanted, reply } => {
                    if wanted.is_some_and(|wanted| !wanted()) {
                        crate::trace::event("helper_skipped", || json!({"command": command["command"]}));
                        reply(Err(anyhow!(Superseded)));
                        continue;
                    }
                    let result = self.exchange(command, timeout);
                    // Once the helper has the GPU open (before, Windows
                    // has no GPU process to set it on).
                    let epoch = self.epoch.load(Ordering::SeqCst);
                    if self.priority != Priority::Open && result.is_ok() && self.lowered != epoch {
                        self.lowered = epoch;
                        if let Some(helper) = &self.helper {
                            platform::lower_gpu_priority(&helper.child);
                        }
                    }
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
            .open(self.scratch.directory.join("engine.log"))
            .context("Could not create the engine log")?;
        let background = self.priority != Priority::Open;
        let utility = (self.priority == Priority::Thumbnails).then(|| platform::utility_command(&self.paths.helper)).flatten();
        let at_utility = utility.is_some();
        let mut cmd = utility.unwrap_or_else(|| Command::new(&self.paths.helper));
        cmd.arg("--data-dir")
            .arg(&self.paths.data)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log));
        if background {
            platform::configure_command_below_normal(&mut cmd);
            // Cap Rayon threads on background thumbnail helpers so developing
            // off-screen thumbnails doesn't spin up 4+ cores or ramp fans while
            // the user is browsing or idle. Foreground previews stay uncapped.
            if std::env::var_os("RAYON_NUM_THREADS").is_none() {
                let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
                cmd.env("RAYON_NUM_THREADS", background_rayon_threads(cores).to_string());
            }
        } else {
            platform::configure_command_no_window(&mut cmd);
        }
        let mut child = cmd
            .spawn()
            .with_context(|| format!("Could not start the image engine ({})", self.paths.helper.display()))?;
        Job::get().assign(&child);
        if background && !at_utility {
            platform::apply_background_qos(&child);
        }
        *self.pid.lock().unwrap() = Some(child.id());
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        std::thread::Builder::new().name("engine-reader".into()).spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        })?;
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
        #[cfg(test)]
        self.commands.lock().unwrap().push(command.clone());
        let mut line = serde_json::to_vec(&command)?;
        line.push(b'\n');
        let helper = self.start()?;
        let sent = crate::trace::enabled().then(Instant::now);
        crate::trace::event("helper_send", || json!({"request": id, "command": command["command"]}));
        let reply = (|| -> Result<String> {
            helper.stdin.write_all(&line).map_err(|_| anyhow!(STOPPED))?;
            helper.stdin.flush().map_err(|_| anyhow!(STOPPED))?;
            match helper.lines.recv_timeout(timeout) {
                Ok(line) => Ok(line),
                Err(RecvTimeoutError::Disconnected) => bail!(STOPPED),
                Err(RecvTimeoutError::Timeout) => bail!(
                    "The image engine stopped responding after {} s and was restarted. The graphics driver may have reset; open the image again to retry.",
                    timeout.as_secs()
                ),
            }
        })();
        crate::trace::event("helper_reply", || json!({"request": id, "command": command["command"], "ok": reply.is_ok(), "ms": sent.map(elapsed_ms)}));
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                self.close();
                return Err(error);
            }
        };
        let reply: Value = serde_json::from_str(&reply).context("The image engine sent an invalid response.")?;
        if reply["id"].as_u64() != Some(id) {
            self.close();
            bail!("Image engine response is out of sequence.");
        }
        if let Some(error) = reply["error"].as_str().filter(|e| !e.is_empty()) {
            bail!("{error}");
        }
        Ok((id, reply["result"].clone()))
    }
}

/// Which engine renders an export. Both use the same parameters, crop and border.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportEngine {
    /// `spektrafilm-f64` on the CPU, the reference implementation.
    Reference,
    /// `spektrafilm` (32-bit) on the GPU through wgpu/Vulkan, like the preview.
    Fast,
}

impl ExportEngine {
    pub const ALL: [ExportEngine; 2] = [ExportEngine::Reference, ExportEngine::Fast];

    pub fn title(self) -> &'static str {
        match self {
            Self::Reference => "Reference (CPU, 64-bit)",
            Self::Fast => "Fast (GPU)",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Fast => "fast",
        }
    }

    pub fn from_key(key: &str) -> Self {
        if key == "reference" { Self::Reference } else { Self::Fast }
    }

    /// `SPEKTRAFILM_BACKEND` for the exporter process.
    pub fn backend(self) -> &'static str {
        match self {
            Self::Reference => "cpu",
            Self::Fast => "wgpu",
        }
    }

    pub fn executable(self, paths: &EnginePaths) -> Result<PathBuf> {
        match self {
            Self::Reference => Ok(paths.exporter.clone()),
            Self::Fast => paths.fast_exporter.clone().ok_or_else(|| {
                anyhow!("Fast (GPU) export needs {FAST_EXPORTER_EXE} next to Negs (or SPEKTRAFILM_F32_CLI). Export with Reference (CPU, 64-bit) instead, or install Negs again.")
            }),
        }
    }

    /// The exporter prints the backend that actually rendered, after the
    /// render. A fast export that didn't fit the GPU reports `CPU (rayon)`.
    pub fn ran_on_gpu_log(log: &str) -> bool {
        log.contains("Backend: wgpu")
    }

    /// Whether the helper's reported backend is the wgpu GPU backend.
    pub fn ran_on_gpu(backend: &str) -> bool {
        backend.starts_with("wgpu")
    }
}

/// An export's request, everything the exporter's command line needs.
pub struct ExportRequest {
    pub executable: PathBuf,
    pub engine: ExportEngine,
    pub data: PathBuf,
    pub scratch: PathBuf,
    pub source: PathBuf,
    pub destination: PathBuf,
    pub film: String,
    pub paper: String,
    pub params: Value,
    pub scan_film: bool,
    pub repairs: Vec<crate::repair::Repair>,
    pub dodge_burn: Vec<crate::dodge_burn::Adjustment>,
    pub crop: Option<crate::crop::CropSettings>,
    pub border: Option<crate::border::BorderSettings>,
    pub size_arguments: Vec<String>,
    pub save_arguments: Vec<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct ExportOutcome {
    /// A fast export ran on the CPU because the GPU couldn't take it.
    pub fell_back_to_cpu: bool,
}

/// A running export. It writes to a hidden sibling of the destination and
/// renames it into place on success; cancel or failure leave an existing
/// destination untouched.
#[derive(Clone, Default)]
pub struct ExportHandle {
    child: Arc<Mutex<Option<u32>>>,
    cancelled: Arc<AtomicBool>,
}

impl ExportHandle {
    pub(crate) fn set_pid(&self, pid: Option<u32>) {
        let mut slot = self.child.lock().unwrap();
        *slot = pid;
        if self.cancelled.load(Ordering::Relaxed)
            && let Some(pid) = pid
        {
            kill_pid(pid);
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        if let Some(pid) = *self.child.lock().unwrap() {
            kill_pid(pid);
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Whether `other` is this export's handle too.
    pub fn is(&self, other: &ExportHandle) -> bool {
        Arc::ptr_eq(&self.cancelled, &other.cancelled)
    }
}

pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Export cancelled")
    }
}
impl std::fmt::Debug for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Cancelled")
    }
}
impl std::error::Error for Cancelled {}

pub fn staging_path(destination: &Path) -> PathBuf {
    let ext = destination.extension().and_then(|e| e.to_str()).unwrap_or("png");
    destination.with_file_name(format!(".negs-{}.{ext}", unique_id()))
}

/// Runs the exporter to completion on the calling (worker) thread.
pub fn run_export(request: &ExportRequest, handle: &ExportHandle) -> Result<ExportOutcome> {
    let work = request.scratch.join(format!("export-{}", unique_id()));
    std::fs::create_dir_all(&work)?;
    let staging = staging_path(&request.destination);
    let cleanup = || {
        let _ = std::fs::remove_dir_all(&work);
        let _ = std::fs::remove_file(&staging);
    };
    let result = (|| -> Result<ExportOutcome> {
        std::fs::write(work.join(ExportRecord::FILE), serde_json::to_vec(&ExportRecord { staging: staging.clone() })?)?;
        let params = work.join("params.json");
        std::fs::write(&params, serde_json::to_vec(&request.params)?)?;
        let log_path = work.join("export.log");
        let log = std::fs::File::create(&log_path)?;
        let mut command = Command::new(&request.executable);
        command
            .arg("process")
            .arg(&request.source)
            .arg("-o")
            .arg(&staging)
            .args(["--film", &request.film, "--paper", &request.paper])
            .arg("--params")
            .arg(&params)
            .arg("--data-dir")
            .arg(&request.data);
        if request.scan_film {
            command.arg("--scan-film");
        }
        if !request.repairs.is_empty() {
            let repairs = work.join("repairs.json");
            std::fs::write(&repairs, serde_json::to_vec(&request.repairs)?)?;
            command.arg("--repairs").arg(&repairs);
        }
        if !request.dodge_burn.is_empty() {
            let dodge_burn = work.join("dodge_burn.json");
            std::fs::write(&dodge_burn, serde_json::to_vec(&request.dodge_burn)?)?;
            command.arg("--dodge-burn").arg(&dodge_burn);
        }
        if let Some(crop) = request.crop {
            let r = crop.rect;
            command.args(["--crop".to_string(), format!("{},{},{},{},{}", r.x, r.y, r.width, r.height, crop.angle)]);
        }
        if let Some(border) = request.border {
            let film_seed = spektrafilm_io::film120::seed_from_path(&request.source);
            command.args(border.arguments_for(film_seed));
        }
        command.args(&request.size_arguments);
        command.args(&request.save_arguments);
        command
            .env("SPEKTRAFILM_BACKEND", request.engine.backend())
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log));
        platform::configure_command_no_window(&mut command);
        if handle.cancelled() {
            return Err(Cancelled.into());
        }
        let started = SystemTime::now();
        let mut child = command.spawn().with_context(|| format!("Could not start {}", request.executable.display()))?;
        Job::get().assign(&child);
        *handle.child.lock().unwrap() = Some(child.id());
        let status = child.wait()?;
        *handle.child.lock().unwrap() = None;
        if handle.cancelled() {
            return Err(Cancelled.into());
        }
        let diagnostic = std::fs::read_to_string(&log_path).unwrap_or_default();
        if !status.success() {
            let hint = if request.engine == ExportEngine::Fast {
                " If the GPU ran out of memory, export with Reference (CPU, 64-bit) instead."
            } else {
                ""
            };
            let tail: String = if diagnostic.is_empty() {
                "Unknown exporter error".into()
            } else {
                let chars: Vec<char> = diagnostic.chars().collect();
                chars[chars.len().saturating_sub(4000)..].iter().collect()
            };
            bail!("Export failed.{hint}\n{tail}");
        }
        let gpu = ExportEngine::ran_on_gpu_log(&diagnostic);
        // Exit code 0 is not proof: a driver reset during the render can
        // still leave an image of unknown validity.
        if request.engine == ExportEngine::Fast && gpu && crate::host::display_reset_since(started) {
            bail!("The graphics driver reset during the export, so the file may be damaged and was not saved. Export again, or with Reference (CPU, 64-bit).");
        }
        platform::replace_file(&staging, &request.destination)?;
        Ok(ExportOutcome { fell_back_to_cpu: request.engine == ExportEngine::Fast && !gpu })
    })();
    cleanup();
    result
}

/// How long a request may take before the helper counts as hung. Renders of
/// very large photographs on the CPU take minutes.
pub fn timeout_for(command: &str) -> Duration {
    match command {
        "catalog" => Duration::from_secs(60),
        _ => Duration::from_secs(20 * 60),
    }
}

pub fn elapsed_ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.0
}

/// Rayon thread cap for a background thumbnail helper: a quarter of the
/// machine's logical cores, clamped to 1..=2.
fn background_rayon_threads(cores: usize) -> usize {
    (cores / 4).clamp(1, 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_folders_of_crashed_launches_are_swept() {
        let root = std::env::temp_dir().join(format!("negs-scratch-{}", unique_id()));
        let live = ScratchSpace::in_root(&root).unwrap();
        // A crashed launch: its lock file exists but nobody holds it.
        let crashed = root.join("crashed");
        std::fs::create_dir_all(crashed.join("export-1")).unwrap();
        let staging = root.join(".negs-abandoned.png");
        std::fs::write(&staging, b"partial").unwrap();
        std::fs::write(crashed.join("export-1").join("export.json"), serde_json::to_vec(&ExportRecord { staging: staging.clone() }).unwrap()).unwrap();
        std::fs::write(root.join("crashed.lock"), b"").unwrap();
        let second = ScratchSpace::in_root(&root).unwrap();
        assert!(!crashed.exists() && !staging.exists(), "the crashed launch's files are gone");
        assert!(live.directory.exists(), "a running launch's folder stays");
        second.remove();
        assert!(!second.directory.exists());
        drop(live);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn engines_report_the_backend_that_rendered() {
        assert!(ExportEngine::ran_on_gpu_log("…\nBackend: wgpu (Vulkan, NVIDIA)\n"));
        assert!(!ExportEngine::ran_on_gpu_log("Backend: CPU (rayon)"));
        assert!(ExportEngine::ran_on_gpu("wgpu (Vulkan)") && !ExportEngine::ran_on_gpu("CPU (rayon)"));
        assert_eq!(ExportEngine::from_key("reference"), ExportEngine::Reference);
        assert_eq!(ExportEngine::from_key("anything"), ExportEngine::Fast);
    }

    /// Priority 20 is utility's; a program at the default runs at 31.
    #[cfg(target_os = "macos")]
    #[test]
    fn thumbnail_helpers_run_at_utility_qos_as_their_own_process() {
        let mut command = platform::utility_command(Path::new("/bin/sh")).unwrap();
        let child = command.args(["-c", "echo $$; ps -o pri= -p $$"]).stdout(Stdio::piped()).spawn().unwrap();
        let id = child.id();
        let output = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        let fields: Vec<u32> = output.split_whitespace().map(|f| f.parse().unwrap()).collect();
        assert_eq!(fields[0], id, "stopping the child stops the helper");
        assert!(fields[1] <= 20, "priority {}", fields[1]);
    }

    #[test]
    fn background_helpers_cap_rayon_threads() {
        assert_eq!(background_rayon_threads(2), 1);
        assert_eq!(background_rayon_threads(4), 1);
        assert_eq!(background_rayon_threads(8), 2);
        assert_eq!(background_rayon_threads(12), 2);
        assert_eq!(background_rayon_threads(32), 2);
    }
}
