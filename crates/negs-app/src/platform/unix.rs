//! Unix (macOS + Linux) implementations of the OS helpers in `crate::platform`.

use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, anyhow};

use super::MoveError;

/// Renames `from` over `to`, atomically replacing it.
pub fn replace_file(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to).map_err(|e| anyhow!("Could not move the file to {}: {}", to.display(), e))
}

/// A preflight existence check cannot prevent another writer taking the
/// name before rename. Ask the filesystem to enforce exclusivity itself.
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn rename_exclusive(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let path = |p: &Path| CString::new(p.as_os_str().as_bytes());
    let (from, to) = (path(from)?, path(to)?);
    // SAFETY: both paths remain NUL-terminated and live for the call.
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let result = unsafe { libc::renameat2(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) };
    if result == 0 {
        return Ok(());
    }
    Err(std::io::Error::last_os_error())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn rename_exclusive(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// Moves `from` to `to` without replacing a distinct existing file.
/// Case-only renames of the same file (same dev+ino on case-insensitive APFS)
/// are allowed and performed via `rename`.
pub fn move_no_replace(from: &Path, to: &Path) -> std::result::Result<(), MoveError> {
    if let (Some(a), Some(b)) = (file_identity(from), file_identity(to)) {
        if a == b {
            return std::fs::rename(from, to).map_err(|e| MoveError::Other(e.to_string()));
        }
        return Err(MoveError::Exists);
    }
    match std::fs::hard_link(from, to) {
        Ok(()) => {
            if let Err(e) = std::fs::remove_file(from) {
                let _ = std::fs::remove_file(to);
                return Err(MoveError::Other(e.to_string()));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(MoveError::Exists),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) || e.raw_os_error() == Some(libc::EOPNOTSUPP) || e.raw_os_error() == Some(libc::EPERM) => {
            if to.exists() {
                return Err(MoveError::Exists);
            }
            std::fs::rename(from, to).map_err(|err| MoveError::Other(err.to_string()))
        }
        Err(e) => Err(MoveError::Other(e.to_string())),
    }
}

pub fn is_in_use_io_error(_error: &std::io::Error) -> bool {
    false
}

/// Device id and inode number: handles case differences and hard links.
pub fn file_identity(path: &Path) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

/// Whether two paths name the same file.
pub fn same_file(a: &Path, b: &Path) -> bool {
    if crate::session::same_path(a, b) {
        return true;
    }
    match (file_identity(a), file_identity(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// Marks a file hidden (`UF_HIDDEN` on macOS; dot-prefix convention on Linux).
pub fn hide_file(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        if let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) {
            let flags = std::fs::metadata(path).map(|m| std::os::macos::fs::MetadataExt::st_flags(&m)).unwrap_or(0);
            unsafe {
                let _ = libc::chflags(cpath.as_ptr(), flags | libc::UF_HIDDEN);
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
    }
}

pub fn is_hidden(path: &Path, metadata: &std::fs::Metadata) -> bool {
    if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.')) {
        return true;
    }
    #[cfg(target_os = "macos")]
    {
        std::os::macos::fs::MetadataExt::st_flags(metadata) & libc::UF_HIDDEN != 0
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = metadata;
        false
    }
}

/// Whether `path` is a cloud placeholder whose bytes are not downloaded locally
/// (macOS File Provider `SF_DATALESS`, e.g. iCloud Drive "Optimise Mac Storage",
/// Dropbox, OneDrive, Google Drive). Uses `stat` only, never hydrating the file.
pub fn is_cloud_placeholder(path: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        // <sys/stat.h>: SF_DATALESS = 0x40000000 (macOS 10.15+).
        const SF_DATALESS: u32 = 0x4000_0000;
        std::fs::metadata(path)
            .map(|m| std::os::macos::fs::MetadataExt::st_flags(&m) & SF_DATALESS != 0)
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        false
    }
}

pub fn normalize_nfc(text: &str) -> String {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(text).into_owned()
}

/// Case- and diacritic-insensitive substring match (matches Win32
/// `FindNLSStringEx` with `LINGUISTIC_IGNORECASE | LINGUISTIC_IGNOREDIACRITIC`).
pub fn contains_folded(text: &str, word: &str) -> bool {
    fn fold(s: &str) -> String {
        use icu_properties::CodePointMapData;
        use icu_properties::props::GeneralCategory;
        let nfd = icu_normalizer::DecomposingNormalizerBorrowed::new_nfd();
        let gc = CodePointMapData::<GeneralCategory>::new();
        nfd.normalize(s)
            .chars()
            .filter(|&c| gc.get(c) != GeneralCategory::NonspacingMark)
            .flat_map(char::to_lowercase)
            .collect()
    }
    fold(text).contains(&fold(word))
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

pub fn settings_dir() -> PathBuf {
    if let Some(dir) = super::profile_override() {
        return dir;
    }
    #[cfg(target_os = "macos")]
    {
        home_dir().join("Library").join("Application Support").join("Negs")
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".config"))
            .join("negs")
    }
}

pub fn cache_dir() -> PathBuf {
    if let Some(dir) = super::profile_override() {
        return dir.join("Cache");
    }
    #[cfg(target_os = "macos")]
    {
        home_dir().join("Library").join("Caches").join("Negs")
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".cache"))
            .join("negs")
    }
}

pub fn pictures_dir() -> PathBuf {
    #[cfg(not(target_os = "macos"))]
    if let Some(dir) = std::env::var_os("XDG_PICTURES_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    home_dir().join("Pictures")
}

pub fn downloads_dir() -> PathBuf {
    #[cfg(not(target_os = "macos"))]
    if let Some(dir) = std::env::var_os("XDG_DOWNLOAD_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    home_dir().join("Downloads")
}

fn clock_epoch() -> Instant {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

pub fn monotonic_ticks() -> i64 {
    clock_epoch().elapsed().as_nanos() as i64
}

pub fn ticks_per_second() -> i64 {
    1_000_000_000
}

pub fn ticks_ms(from: i64, to: i64) -> f64 {
    (to - from) as f64 / 1_000_000.0
}

pub struct Job;

impl Job {
    pub fn get() -> &'static Job {
        static JOB: Job = Job;
        &JOB
    }

    pub fn assign(&self, _child: &std::process::Child) {}
}

pub fn configure_command_no_window(_command: &mut Command) {}

pub fn configure_command_below_normal(_command: &mut Command) {}

/// `program`, to run at utility QoS with every thread it or a system
/// framework starts: the Mac then favours its efficiency cores and lower
/// clocks, which a nice value doesn't ask for. `taskpolicy` turns into
/// `program`, so the child's process id is the program's own.
#[cfg(target_os = "macos")]
pub fn utility_command(program: &Path) -> Option<Command> {
    const TASKPOLICY: &str = "/usr/sbin/taskpolicy";
    Path::new(TASKPOLICY).exists().then(|| {
        let mut command = Command::new(TASKPOLICY);
        command.args(["-c", "utility"]).arg(program);
        command
    })
}

#[cfg(not(target_os = "macos"))]
pub fn utility_command(_program: &Path) -> Option<Command> {
    None
}

/// Lowers a background helper's scheduling priority on Unix (Linux, and the
/// Mac's helpers that aren't at utility QoS).
pub fn apply_background_qos(child: &std::process::Child) {
    unsafe {
        let _ = libc::setpriority(libc::PRIO_PROCESS, child.id(), 10);
    }
}

pub fn lower_gpu_priority(_child: &std::process::Child) {}

pub fn kill_pid(pid: u32) {
    if pid > 0 {
        unsafe {
            let _ = libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

/// Whether `pid` is still alive (not exited and not a zombie waiting to be reaped).
pub fn pid_running(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // Check if our own child has exited without reaping it (`WNOWAIT`), so
    // `helper_running()` immediately sees a killed helper before the worker reaps it.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if rc == 0 {
        // `si_pid != 0` means the child is already exited/zombied; `0` means still running.
        return unsafe { info.si_pid() == 0 };
    }
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

/// Opens a lock file with a non-blocking exclusive `flock`.
/// Because `flock` is per-open-file-description, even two instances in the same
/// process see each other's lock.
pub fn open_exclusive_lock(path: &Path, create_new: bool) -> std::io::Result<std::fs::File> {
    let file = if create_new {
        std::fs::OpenOptions::new().write(true).create_new(true).open(path)?
    } else {
        std::fs::OpenOptions::new().write(true).open(path)?
    };
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(file)
}

pub fn display_reset_since(_since: SystemTime) -> bool {
    false
}

pub fn watch_memory_pressure(_on_low: impl Fn() + Send + 'static) {}

/// Active monitor's ICC profile bytes (macOS CoreGraphics main display; Linux placeholder).
pub fn monitor_icc_profile_bytes() -> Option<(Vec<u8>, PathBuf)> {
    #[cfg(target_os = "macos")]
    {
        monitor_icc_macos(None)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

/// Monitor ICC profile bytes for a specific platform display ID (macOS `CGDirectDisplayID`).
pub fn monitor_icc_profile_bytes_for_display(display_id: u32) -> Option<(Vec<u8>, PathBuf)> {
    #[cfg(target_os = "macos")]
    {
        monitor_icc_macos(Some(display_id)).or_else(|| monitor_icc_macos(None))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = display_id;
        None
    }
}

/// macOS CoreGraphics ICC lookup for a specific display ID (or the main display if `None`).
#[cfg(target_os = "macos")]
pub fn monitor_icc_macos(display_id: Option<u32>) -> Option<(Vec<u8>, PathBuf)> {
    use std::ffi::c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayCopyColorSpace(display: u32) -> *mut c_void;
        fn CGColorSpaceCopyICCData(space: *const c_void) -> *const c_void;
        fn CFDataGetLength(the_data: *const c_void) -> isize;
        fn CFDataGetBytePtr(the_data: *const c_void) -> *const u8;
        fn CFRelease(cf: *const c_void);
    }

    unsafe {
        let id = display_id.unwrap_or_else(|| CGMainDisplayID());
        let space = CGDisplayCopyColorSpace(id);
        if space.is_null() {
            return None;
        }
        let data = CGColorSpaceCopyICCData(space);
        CFRelease(space);
        if data.is_null() {
            return None;
        }
        let len = CFDataGetLength(data);
        let ptr = CFDataGetBytePtr(data);
        let bytes = if len > 0 && !ptr.is_null() {
            Some(std::slice::from_raw_parts(ptr, len as usize).to_vec())
        } else {
            None
        };
        CFRelease(data);
        bytes.map(|b| {
            let label = crate::icc::profile_name(&b).unwrap_or_else(|| format!("display-{id}.icc"));
            (b, PathBuf::from(label))
        })
    }
}

// MARK: FolderWatch

/// What the watcher's thread waits on.
#[derive(Default)]
struct WatchState {
    flags: Mutex<WatchFlags>,
    condvar: Condvar,
}

#[derive(Clone, Copy, Default)]
struct WatchFlags {
    stopped: bool,
    /// The system said something changed.
    changed: bool,
    /// The folder itself was moved, removed or unmounted.
    lost: bool,
}

impl WatchState {
    fn set(&self, change: impl FnOnce(&mut WatchFlags)) {
        change(&mut self.flags.lock().unwrap());
        self.condvar.notify_all();
    }

    /// Waits until something is set or `time` passes, and takes what was set.
    fn wait(&self, time: Duration) -> WatchFlags {
        let flags = self.flags.lock().unwrap();
        let (mut flags, _) = self.condvar.wait_timeout_while(flags, time, |f| !(f.stopped || f.changed || f.lost)).unwrap();
        let taken = *flags;
        (flags.changed, flags.lost) = (false, false);
        taken
    }
}

/// How often a folder whose changes the system doesn't report is listed: one
/// on a network volume, for the most part.
const POLL: Duration = Duration::from_secs(2);
/// And one whose changes it does report, in case one was missed.
const BACKSTOP: Duration = Duration::from_secs(30);

/// Lightweight folder watcher for POSIX platforms (notifies immediately on start,
/// then whenever directory contents or mtimes change).
///
/// FSEvents on the Mac and inotify on Linux say when to look. Listing the
/// folder twice a second instead was a tenth of the app's CPU time on the Mac.
pub struct FolderWatch(Arc<WatchState>);

impl FolderWatch {
    pub fn start(folder: &Path, mut changed: impl FnMut() + Send + 'static) -> std::io::Result<Self> {
        let state = Arc::new(WatchState::default());
        let worker_state = state.clone();
        let folder = folder.to_path_buf();
        std::thread::Builder::new().name("filmstrip-folder".into()).spawn(move || {
            // Before the first listing, so nothing falls between the two.
            let mut watched = file_identity(&folder);
            let mut events = FolderEvents::start(&folder, &worker_state);
            let mut last = snapshot(&folder);
            changed();
            loop {
                let flags = worker_state.wait(if events.is_some() { BACKSTOP } else { POLL });
                if flags.stopped {
                    break;
                }
                // Another folder may have taken its place, such as a card
                // mounted over it, and the events would be the old one's.
                let found = file_identity(&folder);
                if flags.lost || found != watched {
                    events = None;
                }
                if events.is_none() {
                    watched = found;
                    events = FolderEvents::start(&folder, &worker_state);
                }
                let next = snapshot(&folder);
                if next != last {
                    last = next;
                    changed();
                }
            }
        })?;
        Ok(Self(state))
    }
}

/// Neither FSEvents nor inotify: the folder is polled.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
struct FolderEvents;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
impl FolderEvents {
    fn start(_: &Path, _: &Arc<WatchState>) -> Option<Self> {
        None
    }
}

#[cfg(target_os = "linux")]
use inotify::FolderEvents;

#[cfg(target_os = "linux")]
mod inotify {
    use super::{Arc, Duration, Path, WatchState};
    use std::ffi::{CStr, CString};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::thread::JoinHandle;

    /// What counts as a change. Not `IN_MODIFY`, which a copy in progress sends
    /// thousands of: the file is looked at again once its writer closes it.
    const CHANGED: u32 = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE | libc::IN_ATTRIB;
    const LOST: u32 = libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_UNMOUNT | libc::IN_IGNORED;
    /// Events come together when they come this close, as with FSEvents.
    const LATENCY: Duration = Duration::from_millis(300);

    /// File systems whose changes can be made where this kernel doesn't see
    /// them, by `statfs`'s `f_type` (linux/magic.h and the file systems' own
    /// sources). FUSE covers sshfs, rclone, gvfs and Flatpak's document portal,
    /// and with them local disks through ntfs-3g.
    const UNREPORTED: [u32; 10] = [
        0x6969,      // NFS
        0x517b,      // SMB
        0xff53_4d42, // CIFS
        0xfe53_4d42, // SMB 2 and later
        0x0102_1997, // 9p
        0x6573_5546, // FUSE
        0x00c3_6400, // Ceph
        0x5346_414f, // AFS
        0x6b41_4653, // AFS, the kernel's own
        0x786f_4256, // VirtualBox shared folders
    ];

    /// The system's word on changes in one folder. Dropping it stops it.
    pub struct FolderEvents {
        /// An eventfd: written to, it ends the thread.
        stop: Arc<OwnedFd>,
        thread: Option<JoinHandle<()>>,
    }

    fn owned(fd: libc::c_int) -> Option<OwnedFd> {
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn reports_changes(path: &CStr) -> bool {
        let mut volume: libc::statfs = unsafe { std::mem::zeroed() };
        unsafe { libc::statfs(path.as_ptr(), &mut volume) == 0 && !UNREPORTED.contains(&(volume.f_type as u32)) }
    }

    /// Waits until one of `fds` can be read, or `timeout` milliseconds (-1:
    /// for ever) pass. Which ones can; None when waiting failed.
    fn wait<const N: usize>(fds: [&OwnedFd; N], timeout: libc::c_int) -> Option<[bool; N]> {
        let mut polled = fds.map(|fd| libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        while unsafe { libc::poll(polled.as_mut_ptr(), N as libc::nfds_t, timeout) } < 0 {
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return None;
            }
        }
        Some(polled.map(|p| p.revents != 0))
    }

    /// The kinds of all the events waiting, together.
    fn drain(inotify: &OwnedFd) -> u32 {
        const HEADER: usize = size_of::<libc::inotify_event>();
        let mut kinds = 0;
        let mut buffer = [0u8; 4096];
        loop {
            let read = unsafe { libc::read(inotify.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
            // Nothing left is an error too: the descriptor doesn't block.
            let Some(mut events) = usize::try_from(read).ok().filter(|&n| n > 0).map(|n| &buffer[..n]) else { return kinds };
            while events.len() >= HEADER {
                let event: libc::inotify_event = unsafe { events.as_ptr().cast::<libc::inotify_event>().read_unaligned() };
                kinds |= event.mask;
                events = events.get(HEADER + event.len as usize..).unwrap_or_default();
            }
        }
    }

    fn run(inotify: &OwnedFd, stop: &OwnedFd, state: &WatchState) {
        while let Some([false, _]) = wait([stop, inotify], -1) {
            // More may follow.
            let Some([false]) = wait([stop], LATENCY.as_millis() as libc::c_int) else { return };
            let kinds = drain(inotify);
            state.set(|f| {
                // Too many at once, and some were dropped: look again.
                f.changed |= kinds & (CHANGED | libc::IN_Q_OVERFLOW) != 0;
                f.lost |= kinds & LOST != 0;
            });
        }
    }

    impl FolderEvents {
        /// None when the folder isn't there, when it's on a file system that
        /// doesn't report every change, or when the user's inotify limits are
        /// used up.
        pub fn start(folder: &Path, state: &Arc<WatchState>) -> Option<Self> {
            let path = folder.canonicalize().ok()?;
            let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
            if !reports_changes(&c_path) {
                return None;
            }
            let inotify = owned(unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) })?;
            let watch = |path: &CStr, kinds: u32| unsafe { libc::inotify_add_watch(inotify.as_raw_fd(), path.as_ptr(), kinds | libc::IN_ONLYDIR) };
            if watch(&c_path, CHANGED | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF) < 0 {
                return None;
            }
            // A watch follows its folder, so one above it that's renamed must
            // say so itself. One that can't be watched waits for the backstop.
            for above in path.ancestors().skip(1) {
                if let Ok(above) = CString::new(above.as_os_str().as_bytes()) {
                    watch(&above, libc::IN_MOVE_SELF);
                }
            }
            let stop = Arc::new(owned(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) })?);
            let (thread_stop, state) = (stop.clone(), state.clone());
            let thread = std::thread::Builder::new().name("folder-events".into()).spawn(move || run(&inotify, &thread_stop, &state)).ok()?;
            Some(Self { stop, thread: Some(thread) })
        }
    }

    impl Drop for FolderEvents {
        fn drop(&mut self) {
            unsafe { libc::eventfd_write(self.stop.as_raw_fd(), 1) };
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

#[cfg(target_os = "macos")]
use fsevents::FolderEvents;

#[cfg(target_os = "macos")]
mod fsevents {
    use super::{Arc, Path, WatchState};
    use std::ffi::{CStr, CString, c_char, c_void};
    use std::os::unix::ffi::OsStrExt;

    type Callback = extern "C" fn(*const c_void, *mut c_void, usize, *const *const c_char, *const u32, *const u64);

    #[repr(C)]
    struct Context {
        version: isize,
        info: *const c_void,
        retain: Option<extern "C" fn(*const c_void) -> *const c_void>,
        release: Option<extern "C" fn(*const c_void)>,
        describe: *const c_void,
    }

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        fn FSEventStreamCreate(allocator: *const c_void, callback: Callback, context: *const Context, paths: *const c_void, since: u64, latency: f64, flags: u32) -> *mut c_void;
        fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
        fn FSEventStreamStart(stream: *mut c_void) -> u8;
        fn FSEventStreamStop(stream: *mut c_void);
        fn FSEventStreamInvalidate(stream: *mut c_void);
        fn FSEventStreamRelease(stream: *mut c_void);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFTypeArrayCallBacks: c_void;
        fn CFStringCreateWithFileSystemRepresentation(allocator: *const c_void, path: *const c_char) -> *const c_void;
        fn CFArrayCreate(allocator: *const c_void, values: *const *const c_void, count: isize, callbacks: *const c_void) -> *const c_void;
        fn CFRelease(object: *const c_void);
    }

    unsafe extern "C" {
        fn dispatch_queue_create(label: *const c_char, attributes: *const c_void) -> *mut c_void;
        fn dispatch_release(queue: *mut c_void);
    }

    const SINCE_NOW: u64 = u64::MAX;
    const WATCH_ROOT: u32 = 0x4;
    /// Events come together when they come this close, in seconds.
    const LATENCY: f64 = 0.3;
    const ROOT_CHANGED: u32 = 0x20;
    const UNMOUNTED: u32 = 0x80;

    /// The system's word on changes in one folder. Dropping it stops it.
    pub struct FolderEvents {
        stream: *mut c_void,
        queue: *mut c_void,
    }

    /// Lives as long as the stream, which retains and releases it.
    struct Info {
        state: Arc<WatchState>,
        /// Folders in the watched folder's path.
        depth: usize,
    }

    fn depth(path: &[u8]) -> usize {
        path.split(|&b| b == b'/').filter(|part| !part.is_empty()).count()
    }

    extern "C" fn retain(info: *const c_void) -> *const c_void {
        unsafe { Arc::increment_strong_count(info.cast::<Info>()) };
        info
    }

    extern "C" fn release(info: *const c_void) {
        unsafe { Arc::decrement_strong_count(info.cast::<Info>()) };
    }

    extern "C" fn happened(_: *const c_void, info: *mut c_void, count: usize, paths: *const *const c_char, flags: *const u32, _: *const u64) {
        let info = unsafe { &*info.cast::<Info>() };
        let (mut changed, mut lost) = (false, false);
        for i in 0..count {
            let (path, flags) = unsafe { (CStr::from_ptr(*paths.add(i)), *flags.add(i)) };
            lost |= flags & (ROOT_CHANGED | UNMOUNTED) != 0;
            // An event names the folder it happened in. Those below the
            // watched one don't count; their depth says so whatever the
            // path's capitals or Unicode form.
            changed |= depth(path.to_bytes()) <= info.depth;
        }
        if changed || lost {
            info.state.set(|f| {
                f.changed |= changed;
                f.lost |= lost;
            });
        }
    }

    impl FolderEvents {
        /// None when the folder isn't there or is on a network volume, whose
        /// changes from other computers the system doesn't report.
        pub fn start(folder: &Path, state: &Arc<WatchState>) -> Option<Self> {
            let path = folder.canonicalize().ok()?;
            let c_path = CString::new(path.as_os_str().as_bytes()).ok()?;
            let mut volume: libc::statfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statfs(c_path.as_ptr(), &mut volume) } != 0 || volume.f_flags & libc::MNT_LOCAL as u32 == 0 {
                return None;
            }
            let info = Arc::new(Info { state: state.clone(), depth: depth(c_path.as_bytes()) });
            let context = Context { version: 0, info: Arc::as_ptr(&info).cast(), retain: Some(retain), release: Some(release), describe: std::ptr::null() };
            unsafe {
                let string = CFStringCreateWithFileSystemRepresentation(std::ptr::null(), c_path.as_ptr());
                if string.is_null() {
                    return None;
                }
                let paths = CFArrayCreate(std::ptr::null(), &string, 1, &raw const kCFTypeArrayCallBacks);
                CFRelease(string);
                if paths.is_null() {
                    return None;
                }
                let stream = FSEventStreamCreate(std::ptr::null(), happened, &context, paths, SINCE_NOW, LATENCY, WATCH_ROOT);
                CFRelease(paths);
                if stream.is_null() {
                    return None;
                }
                let queue = dispatch_queue_create(c"dev.negs.folder-watch".as_ptr(), std::ptr::null());
                FSEventStreamSetDispatchQueue(stream, queue);
                let events = Self { stream, queue };
                if FSEventStreamStart(stream) == 0 {
                    return None;
                }
                Some(events)
            }
        }
    }

    impl Drop for FolderEvents {
        fn drop(&mut self) {
            unsafe {
                FSEventStreamStop(self.stream);
                FSEventStreamInvalidate(self.stream);
                FSEventStreamRelease(self.stream);
                dispatch_release(self.queue);
            }
        }
    }
}

fn snapshot(folder: &Path) -> Vec<(String, u64, Option<SystemTime>)> {
    let Ok(entries) = std::fs::read_dir(folder) else { return vec![] };
    let mut list: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), meta.len(), meta.modified().ok()))
        })
        .collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    list
}

impl Drop for FolderWatch {
    fn drop(&mut self) {
        self.0.set(|f| f.stopped = true);
    }
}

/// Shows `files` selected in Finder.
#[cfg(target_os = "macos")]
pub fn reveal_in_file_manager(files: &[PathBuf]) {
    if files.is_empty() {
        return;
    }
    let _ = Command::new("open").arg("-R").args(files).spawn();
}

/// Opens `folder` in Finder.
#[cfg(target_os = "macos")]
pub fn open_folder_in_file_manager(folder: &Path) {
    let _ = Command::new("open").arg(folder).spawn();
}

/// Shows `files` selected in the desktop's file manager
/// (`org.freedesktop.FileManager1.ShowItems`: Nautilus, Dolphin, Nemo,
/// Thunar…), else opens the first one's folder.
#[cfg(not(target_os = "macos"))]
pub fn reveal_in_file_manager(files: &[PathBuf]) {
    let Some(first) = files.first() else { return };
    let uris: Vec<String> = files.iter().map(|f| file_uri(f)).collect();
    let folder = if first.is_dir() { first.clone() } else { first.parent().map(Path::to_path_buf).unwrap_or_default() };
    // Off the caller's thread: a file manager started by D-Bus activation
    // can take a second to answer.
    std::thread::spawn(move || {
        let shown = Command::new("dbus-send")
            .args(["--session", "--print-reply", "--reply-timeout=3000", "--dest=org.freedesktop.FileManager1", "--type=method_call", "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"])
            .arg(format!("array:string:{}", uris.join(",")))
            .arg("string:")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if !shown.is_ok_and(|s| s.success()) {
            let _ = Command::new("xdg-open").arg(folder).spawn();
        }
    });
}

/// Opens `folder` in the desktop's file manager.
#[cfg(not(target_os = "macos"))]
pub fn open_folder_in_file_manager(folder: &Path) {
    let _ = Command::new("xdg-open").arg(folder).spawn();
}

/// `file://` URI with the bytes RFC 3986 doesn't allow in a path escaped
/// (also commas: `dbus-send` splits its arrays at them).
pub fn file_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::from("file://");
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~!$&'()*+;=:@".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod watch_tests {
    use super::*;
    use std::sync::mpsc;

    /// Well under [`BACKSTOP`], so only the system's events can be what's seen,
    /// or the poll where there are none.
    const SOON: Duration = Duration::from_secs(5);
    /// Nothing more is coming, polled or not.
    const QUIET: Duration = POLL.saturating_add(Duration::from_millis(500));

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("negs-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn watch(folder: &Path) -> (FolderWatch, mpsc::Receiver<()>) {
        let (sender, receiver) = mpsc::channel();
        let watch = FolderWatch::start(folder, move || {
            let _ = sender.send(());
        })
        .unwrap();
        receiver.recv_timeout(SOON).expect("told once at the start");
        (watch, receiver)
    }

    /// Something was noticed, and nothing more follows.
    fn noticed(receiver: &mpsc::Receiver<()>, what: &str) {
        receiver.recv_timeout(SOON).unwrap_or_else(|_| panic!("{what} wasn't noticed"));
        while receiver.recv_timeout(Duration::from_millis(900)).is_ok() {}
    }

    #[test]
    fn a_folder_watch_notices_every_kind_of_change() {
        // Accents and capitals: the system may spell the path its own way.
        let folder = folder("Café Été");
        let (watch, receiver) = watch(&folder);
        let photo = folder.join("a.dng");
        std::fs::write(&photo, b"1234").unwrap();
        noticed(&receiver, "a new file");
        // In place, the same size: only its date tells.
        {
            use std::io::Write;
            std::fs::OpenOptions::new().write(true).open(&photo).unwrap().write_all(b"5678").unwrap();
        }
        noticed(&receiver, "a file changed in place");
        std::fs::rename(&photo, folder.join("b.dng")).unwrap();
        noticed(&receiver, "a renamed file");
        std::fs::remove_file(folder.join("b.dng")).unwrap();
        noticed(&receiver, "a removed file");
        drop(watch);
        std::fs::write(&photo, b"1").unwrap();
        // The watcher's thread ends, and with it the sender.
        assert_eq!(receiver.recv_timeout(SOON), Err(mpsc::RecvTimeoutError::Disconnected), "a dropped watch is silent");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_watch_follows_a_folder_that_goes_and_returns() {
        let folder = folder("returns");
        std::fs::write(folder.join("a.dng"), b"1").unwrap();
        let (_watch, receiver) = watch(&folder);
        let away = folder.with_extension("away");
        let _ = std::fs::remove_dir_all(&away);
        std::fs::rename(&folder, &away).unwrap();
        noticed(&receiver, "a folder that went");
        std::fs::rename(&away, &folder).unwrap();
        noticed(&receiver, "a folder that returned");
        std::fs::write(folder.join("b.dng"), b"1").unwrap();
        noticed(&receiver, "a new file in the folder that returned");
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// The other tests pass while polling too. Fails where the temporary folder
    /// is on a network volume, rightly.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn the_system_reports_a_local_folders_changes() {
        let folder = folder("reported");
        let state = Arc::new(WatchState::default());
        let events = FolderEvents::start(&folder, &state).expect("events, not the poll");
        std::fs::write(folder.join("a.dng"), b"1").unwrap();
        assert!(state.wait(SOON).changed);
        drop(events);
        assert!(FolderEvents::start(&folder.join("missing"), &state).is_none());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_watch_notices_a_copy_start_and_finish() {
        use std::io::Write;
        let folder = folder("copy");
        let (_watch, receiver) = watch(&folder);
        let mut photo = std::fs::File::create(folder.join("a.dng")).unwrap();
        photo.write_all(b"half").unwrap();
        noticed(&receiver, "a file being copied");
        photo.write_all(b"whole").unwrap();
        drop(photo);
        noticed(&receiver, "a finished copy");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_watch_follows_a_folder_replaced_from_above() {
        let above = folder("above");
        let folder = above.join("card/DCIM");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.dng"), b"1").unwrap();
        let (_watch, receiver) = watch(&folder);
        std::fs::rename(above.join("card"), above.join("away")).unwrap();
        noticed(&receiver, "a folder whose parent went");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("b.dng"), b"1").unwrap();
        noticed(&receiver, "another folder in its place");
        std::fs::write(folder.join("c.dng"), b"1").unwrap();
        noticed(&receiver, "a new file in the folder that replaced it");
        std::fs::remove_dir_all(above).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_watch_gathers_what_comes_together() {
        let folder = folder("burst");
        let (_watch, receiver) = watch(&folder);
        let start = Instant::now();
        for i in 0..200 {
            std::fs::write(folder.join(format!("{i}.dng")), b"1").unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut told = 0;
        while receiver.recv_timeout(QUIET).is_ok() {
            told += 1;
        }
        let most = start.elapsed().as_millis() / 300 + 1;
        assert!((1..=most).contains(&told), "told {told} times, at most {most} expected");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_watch_ignores_its_subfolders_files() {
        let folder = folder("below");
        std::fs::create_dir(folder.join("exports")).unwrap();
        let (_watch, receiver) = watch(&folder);
        std::fs::create_dir(folder.join("exports/more")).unwrap();
        // Its own date changes with what's in it, as before.
        while receiver.recv_timeout(QUIET).is_ok() {}
        std::fs::write(folder.join("exports/more/a.jpg"), b"1").unwrap();
        assert!(receiver.recv_timeout(QUIET).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
