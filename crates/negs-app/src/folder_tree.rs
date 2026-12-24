//! The folder tree beside the grid, with no platform code in its rules: which
//! folders it starts from, which are open, the rows that show, which folders
//! to read next and which answers still matter. The app reads them off the
//! UI thread (`negs_library::folder::contents`) and hands the answers back.
//!
//! Nothing is read that isn't asked for by a row in view or an expanded
//! folder. On the Mac, reading inside Desktop, Documents, Downloads, a cloud
//! folder or a volume can bring up a permission prompt, so those are read
//! only once the person has expanded or opened something in them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use negs_library::folder::Contents;

use crate::session::same_path;

/// A row's height, and a heading's (points).
pub const ROW: f64 = 25.0;
pub const HEADING: f64 = 30.0;
/// The space above the first heading and under the last row.
pub const PAD_TOP: f64 = 2.0;
pub const PAD_BOTTOM: f64 = 16.0;
/// How long a read counts against the number under way. One that takes
/// longer (a network drive, a card pulled out) doesn't hold the others up.
const STUCK: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Pinned,
    Places,
    Drives,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Pinned => "Pinned",
            Section::Places if cfg!(target_os = "macos") => "On this Mac",
            Section::Places if cfg!(windows) => "On this PC",
            Section::Places => "On this computer",
            Section::Drives => "Cards and drives",
        }
    }
}

/// A removable or external volume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub path: PathBuf,
    pub name: String,
}

/// Where the tree starts from on this computer.
#[derive(Clone, Debug, Default)]
pub struct Config {
    pub home: PathBuf,
    /// The roots of "On this Mac": Pictures and Downloads.
    pub places: Vec<PathBuf>,
    /// Folders the system guards with a permission prompt.
    pub guarded: Vec<PathBuf>,
    /// Where volumes mount, each one guarded too (`/Volumes` on the Mac).
    pub guarded_mounts: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub section: Section,
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    /// Has a chevron.
    pub expandable: bool,
    pub expanded: bool,
    /// Photographs directly in it, once read.
    pub photos: Option<usize>,
    /// The folder the grid shows.
    pub open: bool,
    /// It couldn't be read.
    pub failed: bool,
    /// Its contents may be read now.
    pub readable: bool,
    /// Renamed, deleted or unplugged since it was listed.
    pub gone: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Heading(Section),
    Folder(Folder),
}

impl Row {
    pub fn height(&self) -> f64 {
        match self {
            Row::Heading(_) => HEADING,
            Row::Folder(_) => ROW,
        }
    }

    pub fn folder(&self) -> Option<&Folder> {
        match self {
            Row::Folder(f) => Some(f),
            Row::Heading(_) => None,
        }
    }
}

/// Each row's top, and the whole height.
pub fn tops(rows: &[Row]) -> (Vec<f64>, f64) {
    let mut y = PAD_TOP;
    let tops = rows
        .iter()
        .map(|r| {
            let top = y;
            y += r.height();
            top
        })
        .collect();
    (tops, y + PAD_BOTTOM)
}

/// The rows reaching into a view `viewport` high scrolled to `scroll`.
pub fn visible(rows: &[Row], scroll: f64, viewport: f64) -> std::ops::Range<usize> {
    let (tops, _) = tops(rows);
    let first = (0..rows.len()).find(|&i| tops[i] + rows[i].height() > scroll).unwrap_or(rows.len());
    let last = tops.partition_point(|&t| t < scroll + viewport);
    first..last.max(first)
}

/// Where the keys are: a folder's row in a section (a folder can be listed
/// in two).
pub type Cursor = (Section, PathBuf);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
}

/// What opening a folder, once read, comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opening {
    /// Open it: its first photograph.
    Open(PathBuf),
    /// No photographs of its own: the grid shows it empty, and it unfolds if
    /// it holds folders (this many).
    Empty(usize),
    /// It can't be read: say so, and leave everything as it is.
    Say(String),
}

pub fn opening(path: &Path, read: &Result<Contents, ()>) -> Opening {
    let name = folder_name(path);
    match read {
        Err(()) => Opening::Say(format!("“{name}” can’t be read.")),
        Ok(c) => match &c.first {
            Some(first) => Opening::Open(first.clone()),
            None => Opening::Empty(c.folders.len()),
        },
    }
}

/// A folder's name, or its whole path where it has none (a drive's root).
pub fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// `session::same_path`, without its two copies of each path: rows are built
/// from many of these.
fn alike(a: &Path, b: &Path) -> bool {
    let (a, b) = (a.as_os_str(), b.as_os_str());
    a == b || a.to_string_lossy().chars().flat_map(char::to_lowercase).eq(b.to_string_lossy().chars().flat_map(char::to_lowercase))
}

fn under(path: &Path, root: &Path) -> bool {
    path.ancestors().any(|a| alike(a, root))
}

/// How far in a row at `depth` starts in a panel `width` wide: 14 a level,
/// held back so a deep row keeps room for its name beside its count.
pub fn indent(depth: usize, width: f64, digits: usize) -> f64 {
    let count = if digits == 0 { 0.0 } else { 8.0 + 7.0 * digits as f64 };
    let most = (width - ROW_PAD - count - NAME_LEAST).max(0.0);
    (14.0 * depth as f64).min(most)
}

/// What a row spends beside its indent, count and name: 6 before the chevron,
/// its 20, and 14 at the end.
pub const ROW_PAD: f64 = 40.0;
/// The least room a name is left: a few letters either side of its "…".
const NAME_LEAST: f64 = 80.0;

#[derive(Default)]
pub struct Tree {
    config: Config,
    volumes: Vec<Volume>,
    pins: Vec<PathBuf>,
    open: Option<PathBuf>,
    /// Roots added for folders opened outside the others.
    extra: Vec<PathBuf>,
    /// Per section: a folder unfolded in one is left as it is in another.
    expanded: HashSet<(Section, PathBuf)>,
    /// The guarded folders the person has been into.
    granted: HashSet<PathBuf>,
    /// Folders read: `None` if reading failed. `stale` ones show as they
    /// were until read again.
    read: HashMap<PathBuf, (Result<Contents, ()>, bool)>,
    reading: HashMap<PathBuf, (u64, Instant)>,
    ticket: u64,
    /// Folders that weren't there when last read.
    gone: HashSet<PathBuf>,
    /// The rows, kept until something they're made of changes.
    rows: RefCell<Option<Rc<Vec<Row>>>>,
    /// How often they have been built (counted by tests).
    built: Cell<u64>,
}

impl Tree {
    pub fn new(config: Config) -> Self {
        Self { config, ..Self::default() }
    }

    pub fn open(&self) -> Option<&Path> {
        self.open.as_deref()
    }

    /// True if they changed.
    pub fn set_volumes(&mut self, volumes: Vec<Volume>) -> bool {
        if self.volumes == volumes {
            return false;
        }
        self.volumes = volumes;
        self.changed();
        // One plugged in again may hold something else.
        self.refresh();
        true
    }

    /// The folders `path` holds, as last read.
    pub fn held(&self, path: &Path) -> usize {
        self.read.get(path).and_then(|(r, _)| r.as_ref().ok()).map_or(0, |c| c.folders.len())
    }

    /// Reads are under way.
    pub fn busy(&self) -> bool {
        !self.reading.is_empty()
    }

    pub fn set_pins(&mut self, pins: &[PathBuf]) {
        if self.pins != pins {
            self.pins = pins.to_vec();
            self.changed();
        }
    }

    /// The folder the grid shows: its row is made findable, its parents
    /// expanded. True if it's another than before.
    pub fn set_open(&mut self, path: Option<&Path>) -> bool {
        if self.open.as_deref() == path {
            return false;
        }
        self.open = path.map(Path::to_path_buf);
        self.changed();
        let Some(path) = self.open.clone() else { return true };
        self.grant(&path);
        let root = match self.root_of(&path) {
            Some(root) => root,
            None => {
                // Outside every root: from the home folder's child that
                // holds it, else the folder above.
                let root = match path.strip_prefix(&self.config.home).ok().and_then(|rest| rest.components().next()) {
                    Some(first) if !self.config.home.as_os_str().is_empty() => self.config.home.join(first),
                    _ => path.parent().unwrap_or(&path).to_path_buf(),
                };
                self.extra.push(root.clone());
                root
            }
        };
        self.unfold_to(&path, &root);
        true
    }

    fn unfold_to(&mut self, path: &Path, root: &Path) {
        let section = if self.volume_of(root).is_some() { Section::Drives } else { Section::Places };
        for parent in path.ancestors().skip(1).take_while(|p| under(p, root)) {
            self.expanded.insert((section, parent.to_path_buf()));
        }
    }

    /// Unfolds the tree down to the open folder again.
    pub fn show_open(&mut self) {
        if let Some(path) = self.open.clone()
            && let Some(root) = self.root_of(&path)
        {
            self.unfold_to(&path, &root);
            self.changed();
        }
    }

    /// The mounted volume a path is on, listed or not.
    fn volume_of(&self, path: &Path) -> Option<PathBuf> {
        if let Some(v) = self.volumes.iter().find(|v| under(path, &v.path)) {
            return Some(v.path.clone());
        }
        let mounts = self.config.guarded_mounts.as_deref()?;
        let first = path.strip_prefix(mounts).ok()?.components().next()?;
        Some(mounts.join(first))
    }

    /// The nearest root holding `path`.
    fn root_of(&self, path: &Path) -> Option<PathBuf> {
        self.volume_of(path)
            .into_iter()
            .chain(self.config.places.iter().cloned())
            .chain(self.extra.iter().cloned())
            .filter(|root| under(path, root))
            .max_by_key(|root| root.components().count())
    }

    /// The guarded folder `path` is in, if any.
    fn zone(&self, path: &Path) -> Option<PathBuf> {
        if let Some(z) = self.config.guarded.iter().find(|z| under(path, z)) {
            return Some(z.clone());
        }
        let mounts = self.config.guarded_mounts.as_deref()?;
        let first = path.strip_prefix(mounts).ok()?.components().next()?;
        Some(mounts.join(first))
    }

    /// The person opened `path`: its guarded folder may be read.
    pub fn enter(&mut self, path: &Path) {
        self.grant(path);
    }

    fn grant(&mut self, path: &Path) {
        if let Some(zone) = self.zone(path)
            && self.granted.insert(zone)
        {
            self.changed();
        }
    }

    pub fn is_expanded(&self, section: Section, path: &Path) -> bool {
        self.expanded.contains(&(section, path.to_path_buf()))
    }

    /// False if it already was.
    pub fn expand(&mut self, section: Section, path: &Path) -> bool {
        self.grant(path);
        let newly = self.expanded.insert((section, path.to_path_buf()));
        // Looked into again: read afresh, a failed one too.
        if let Some(entry) = self.read.get_mut(path) {
            entry.1 = true;
        }
        if newly {
            self.changed();
        }
        newly
    }

    pub fn fold(&mut self, section: Section, path: &Path) {
        if self.expanded.remove(&(section, path.to_path_buf())) {
            self.changed();
        }
    }

    pub fn toggle(&mut self, section: Section, path: &Path) {
        if self.is_expanded(section, path) { self.fold(section, path) } else { self.expand(section, path); }
    }

    fn changed(&self) {
        self.rows.borrow_mut().take();
    }

    /// Notes whether `path` was there when last looked at.
    pub fn set_gone(&mut self, path: &Path, gone: bool) {
        let new = if gone { self.gone.insert(path.to_path_buf()) } else { self.gone.remove(path) };
        if new {
            self.changed();
        }
    }

    pub fn is_gone(&self, path: &Path) -> bool {
        self.gone.contains(path)
    }

    /// How often the rows have been built.
    pub fn builds(&self) -> u64 {
        self.built.get()
    }

    /// The rows as they show.
    pub fn rows(&self) -> Rc<Vec<Row>> {
        self.rows.borrow_mut().get_or_insert_with(|| Rc::new(self.build())).clone()
    }

    fn build(&self) -> Vec<Row> {
        self.built.set(self.built.get() + 1);
        let mut rows = Vec::new();
        if !self.pins.is_empty() {
            rows.push(Row::Heading(Section::Pinned));
            for pin in &self.pins {
                self.push(&mut rows, Section::Pinned, pin, folder_name(pin), 0, false);
            }
        }
        let inside_another = |root: &Path| self.config.places.iter().any(|p| under(root, p)) || self.volumes.iter().any(|v| under(root, &v.path));
        let on_volume = |root: &Path| self.volume_of(root).is_some();
        rows.push(Row::Heading(Section::Places));
        for root in self.config.places.iter().chain(self.extra.iter().filter(|r| !inside_another(r) && !on_volume(r))) {
            self.push(&mut rows, Section::Places, root, folder_name(root), 0, false);
        }
        let mut drives: Vec<Volume> = self.volumes.clone();
        // The open folder's volume, before the volumes have been listed.
        if let Some(path) = self.open.as_deref().and_then(|p| self.volume_of(p))
            && !drives.iter().any(|v| same_path(&v.path, &path))
        {
            drives.push(Volume { name: folder_name(&path), path });
        }
        if !drives.is_empty() {
            rows.push(Row::Heading(Section::Drives));
            for v in &drives {
                self.push(&mut rows, Section::Drives, &v.path, v.name.clone(), 0, false);
            }
        }
        rows
    }

    fn readable(&self, section: Section, path: &Path, link: bool) -> bool {
        self.is_expanded(section, path) || (!link && self.zone(path).is_none_or(|z| self.granted.contains(&z)))
    }

    fn folder(&self, section: Section, path: &Path, name: String, depth: usize, link: bool) -> Folder {
        let readable = self.readable(section, path, link);
        let open = self.open.as_deref().is_some_and(|o| same_path(o, path));
        let holds_open = !open && self.open.as_deref().is_some_and(|o| under(o, path));
        let (photos, has_folders, failed) = match self.read.get(path) {
            Some((Ok(c), _)) => (Some(c.photos), Some(!c.folders.is_empty()), false),
            Some((Err(()), _)) => (None, Some(false), true),
            None => (None, None, false),
        };
        // Unread and left alone, it may well have folders.
        let unfolded = self.is_expanded(section, path);
        let expandable = holds_open || has_folders.unwrap_or_else(|| !readable || unfolded);
        Folder { section, path: path.to_path_buf(), name, depth, expandable, expanded: expandable && unfolded, photos, open, failed, readable, gone: self.is_gone(path) }
    }

    fn push(&self, rows: &mut Vec<Row>, section: Section, path: &Path, name: String, depth: usize, link: bool) {
        let folder = self.folder(section, path, name, depth, link);
        let expanded = folder.expanded;
        rows.push(Row::Folder(folder));
        if !expanded {
            return;
        }
        let mut children: Vec<(String, PathBuf, bool)> = match self.read.get(path) {
            Some((Ok(c), _)) => c.folders.iter().map(|f| (f.name.clone(), f.path.clone(), f.link)).collect(),
            _ => Vec::new(),
        };
        // The way to the open folder shows even where the listing doesn't
        // have it (not read yet, hidden, a package).
        if let Some(open) = self.open.as_deref()
            && let Some(next) = open.ancestors().find(|a| a.parent().is_some_and(|p| same_path(p, path)))
            && !children.iter().any(|c| same_path(&c.1, next))
        {
            children.push((folder_name(next), next.to_path_buf(), false));
            children.sort_by(|a, b| negs_library::folder::standard_compare(&a.0, &b.0));
        }
        for (name, child, link) in children {
            self.push(rows, section, &child, name, depth + 1, link);
        }
    }

    /// Starts the reads the rows ask for: those in `visible` and every
    /// expanded folder, at most `cap` recent ones under way at once. Each is
    /// answered with its ticket (`apply`).
    pub fn take_jobs(&mut self, rows: &[Row], visible: std::ops::Range<usize>, now: Instant, cap: usize) -> Vec<(PathBuf, u64)> {
        let mut busy = self.reading.values().filter(|(_, at)| now.duration_since(*at) < STUCK).count();
        let mut jobs = Vec::new();
        let in_view = rows.iter().enumerate().filter(|(i, _)| visible.contains(i));
        let elsewhere = rows.iter().enumerate().filter(|(i, r)| !visible.contains(i) && r.folder().is_some_and(|f| f.expanded));
        for folder in in_view.chain(elsewhere).filter_map(|(_, r)| r.folder()) {
            if busy >= cap {
                break;
            }
            let wanted = self.read.get(&folder.path).is_none_or(|e| e.1);
            if !folder.readable || !wanted || self.reading.contains_key(&folder.path) {
                continue;
            }
            self.ticket += 1;
            self.reading.insert(folder.path.clone(), (self.ticket, now));
            jobs.push((folder.path.clone(), self.ticket));
            busy += 1;
        }
        jobs
    }

    /// A read's answer. Dropped (false) if it's been superseded or its row
    /// is gone.
    pub fn apply(&mut self, path: &Path, ticket: u64, result: Result<Contents, ()>) -> bool {
        if self.reading.get(path).is_none_or(|(t, _)| *t != ticket) {
            return false;
        }
        self.reading.remove(path);
        if !self.rows().iter().any(|r| r.folder().is_some_and(|f| f.path == path)) {
            return false;
        }
        self.read.insert(path.to_path_buf(), (result, false));
        self.changed();
        true
    }

    /// Takes in a read made to open a folder, shown or not.
    pub fn keep(&mut self, path: &Path, result: Result<Contents, ()>) {
        self.read.insert(path.to_path_buf(), (result, false));
        self.changed();
    }

    /// Read again what shows (back from another app): the old answers stay
    /// up until then.
    pub fn refresh(&mut self) {
        for entry in self.read.values_mut() {
            entry.1 = true;
        }
    }

    /// Read `path` again (its photographs changed).
    pub fn stale(&mut self, path: &Path) {
        if let Some(entry) = self.read.get_mut(path) {
            entry.1 = true;
        }
    }

    /// The counts changed (pairing did): everything is read again, and
    /// answers on their way are dropped.
    pub fn forget(&mut self) {
        self.reading.clear();
        self.refresh();
    }

    /// A key with the panel focused. Moves or folds; Enter gives the folder
    /// to open.
    pub fn key(&mut self, key: Key, cursor: &mut Option<Cursor>) -> Option<PathBuf> {
        let rows = self.rows();
        let folders: Vec<&Folder> = rows.iter().filter_map(Row::folder).collect();
        if folders.is_empty() {
            return None;
        }
        let at = cursor
            .as_ref()
            .and_then(|(s, p)| folders.iter().position(|f| f.section == *s && f.path == *p))
            .or_else(|| folders.iter().position(|f| f.open && f.section != Section::Pinned))
            .or_else(|| folders.iter().position(|f| f.open));
        let Some(at) = at else {
            *cursor = Some((folders[0].section, folders[0].path.clone()));
            return None;
        };
        let here = folders[at];
        let mut to = at;
        match key {
            Key::Enter => return Some(here.path.clone()),
            Key::Up => to = at.saturating_sub(1),
            Key::Down => to = (at + 1).min(folders.len() - 1),
            Key::Right if here.expandable && !here.expanded => {
                self.expand(here.section, &here.path);
            }
            Key::Right if here.expanded && folders.get(at + 1).is_some_and(|f| f.depth > here.depth) => to = at + 1,
            Key::Right => {}
            Key::Left if here.expanded => self.fold(here.section, &here.path),
            Key::Left if here.depth > 0 => to = folders[..at].iter().rposition(|f| f.depth < here.depth).unwrap_or(at),
            Key::Left => {}
        }
        *cursor = Some((folders[to].section, folders[to].path.clone()));
        None
    }
}

/// This computer's places.
pub fn config() -> Config {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
    let places = vec![crate::platform::pictures_dir(), crate::platform::downloads_dir()];
    let mac = cfg!(target_os = "macos");
    let guarded = if mac {
        ["Desktop", "Documents", "Downloads", "Library/Mobile Documents", "Library/CloudStorage"].iter().map(|d| home.join(d)).collect()
    } else {
        Vec::new()
    };
    Config { home, places, guarded, guarded_mounts: mac.then(|| PathBuf::from("/Volumes")) }
}

/// The removable and external volumes plugged in: what Finder would list
/// under `/Volumes`. Asks the kernel for its mount table without waiting on
/// any of them, so a dead network share can't hold it up.
#[cfg(target_os = "macos")]
pub fn volumes() -> Vec<Volume> {
    use std::os::unix::ffi::OsStrExt;
    // SAFETY: a null buffer asks for the count.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    // Room for one mounted in between.
    let room = usize::try_from(count).unwrap_or(0) + 4;
    // SAFETY: `statfs` is plain data, and the size passed is the buffer's.
    let mut table: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; room];
    let size = (room * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    let got = unsafe { libc::getfsstat(table.as_mut_ptr(), size, libc::MNT_NOWAIT) };
    table.truncate(usize::try_from(got).unwrap_or(0));
    let mut found: Vec<Volume> = table
        .iter()
        // The system's own (Recovery, the simulators') are not browsed.
        .filter(|m| m.f_flags & libc::MNT_DONTBROWSE as u32 == 0)
        .map(|m| {
            let point: Vec<u8> = m.f_mntonname.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
            PathBuf::from(std::ffi::OsStr::from_bytes(&point))
        })
        .filter(|path| path.starts_with("/Volumes"))
        .map(|path| Volume { name: folder_name(&path), path })
        .collect();
    found.sort_by(|a, b| negs_library::folder::standard_compare(&a.name, &b.name));
    found
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn volumes() -> Vec<Volume> {
    mounted(&std::fs::read_to_string("/proc/self/mounts").unwrap_or_default())
}

/// The mounts under `/media`, `/run/media` and `/mnt` in a `mounts` table.
#[cfg_attr(any(windows, target_os = "macos"), allow(dead_code))]
fn mounted(table: &str) -> Vec<Volume> {
    let mut found: Vec<Volume> = Vec::new();
    for line in table.lines() {
        let Some(point) = line.split(' ').nth(1) else { continue };
        // Spaces and the like come as octal escapes.
        let mut bytes = Vec::new();
        let raw = point.as_bytes();
        let mut i = 0;
        while i < raw.len() {
            let octal = (raw[i] == b'\\').then(|| raw.get(i + 1..i + 4)).flatten();
            match octal.and_then(|o| u8::from_str_radix(std::str::from_utf8(o).ok()?, 8).ok()) {
                Some(byte) => {
                    bytes.push(byte);
                    i += 4;
                }
                None => {
                    bytes.push(raw[i]);
                    i += 1;
                }
            }
        }
        let point = String::from_utf8_lossy(&bytes).into_owned();
        if !["/media/", "/run/media/", "/mnt/"].iter().any(|p| point.starts_with(p)) {
            continue;
        }
        let path = PathBuf::from(point);
        if !found.iter().any(|v| v.path == path) {
            found.push(Volume { name: folder_name(&path), path });
        }
    }
    found.sort_by(|a, b| negs_library::folder::standard_compare(&a.name, &b.name));
    found
}

#[cfg(windows)]
pub fn volumes() -> Vec<Volume> {
    crate::platform::drives().into_iter().map(|(path, name)| Volume { path, name }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use negs_library::folder::Subfolder;

    fn config() -> Config {
        Config {
            home: "/u".into(),
            places: vec!["/u/Pictures".into(), "/u/Downloads".into()],
            guarded: ["/u/Desktop", "/u/Documents", "/u/Downloads"].map(PathBuf::from).to_vec(),
            guarded_mounts: Some("/Volumes".into()),
        }
    }

    fn contents(path: &str, photos: usize, folders: &[&str]) -> Result<Contents, ()> {
        Ok(Contents {
            photos,
            first: (photos > 0).then(|| Path::new(path).join("a.jpg")),
            folders: folders.iter().map(|n| Subfolder { name: n.to_string(), path: Path::new(path).join(n), link: false }).collect(),
        })
    }

    /// Answers every read the tree asks for from `disk`, until it asks for
    /// no more; what was read.
    fn settle(tree: &mut Tree, disk: &[(&str, usize, &[&str])]) -> Vec<PathBuf> {
        let mut all = Vec::new();
        loop {
            let rows = tree.rows();
            let jobs = tree.take_jobs(&rows, 0..rows.len(), Instant::now(), 100);
            if jobs.is_empty() {
                return all;
            }
            for (path, ticket) in jobs {
                let answer = disk.iter().find(|d| Path::new(d.0) == path).map_or(Err(()), |d| contents(d.0, d.1, d.2));
                tree.apply(&path, ticket, answer);
                all.push(path);
            }
        }
    }

    /// The folder rows as "section depth name count", `*` on the open one.
    fn shown(tree: &Tree) -> Vec<String> {
        tree.rows()
            .iter()
            .filter_map(Row::folder)
            .map(|f| {
                let count = f.photos.map_or(String::new(), |n| format!(" {n}"));
                format!("{}{}{}{count}{}", "  ".repeat(f.depth), if f.expanded { "v " } else if f.expandable { "> " } else { "" }, f.name, if f.open { " *" } else { "" })
            })
            .collect()
    }

    const DISK: &[(&str, usize, &[&str])] = &[
        ("/u/Pictures", 0, &["2025", "2026"]),
        ("/u/Pictures/2025", 4, &[]),
        ("/u/Pictures/2026", 0, &["Roll 13", "Roll 14"]),
        ("/u/Pictures/2026/Roll 13", 12, &[]),
        ("/u/Pictures/2026/Roll 14", 16, &["Selects"]),
        ("/u/Pictures/2026/Roll 14/Selects", 2, &[]),
        ("/u/Downloads", 3, &[]),
        ("/u/Desktop", 1, &["Other", "Shoot"]),
        ("/u/Desktop/Shoot", 5, &[]),
        ("/u/Desktop/Other", 6, &[]),
        ("/Volumes/SD", 0, &["DCIM"]),
        ("/Volumes/SD/DCIM", 8, &[]),
    ];

    #[test]
    fn guarded_folders_are_left_alone_until_expanded() {
        let mut tree = Tree::new(config());
        tree.set_volumes(vec![Volume { path: "/Volumes/SD".into(), name: "SD card".into() }]);
        let read = settle(&mut tree, DISK);
        assert_eq!(read, [PathBuf::from("/u/Pictures")]);
        assert_eq!(shown(&tree), ["> Pictures 0", "> Downloads", "> SD card"]);
        tree.expand(Section::Places, Path::new("/u/Pictures"));
        tree.expand(Section::Places, Path::new("/u/Downloads"));
        let read = settle(&mut tree, DISK);
        assert!(!read.iter().any(|p| p.starts_with("/Volumes")), "{read:?}");
        assert_eq!(shown(&tree), ["v Pictures 0", "  2025 4", "  > 2026 0", "Downloads 3", "> SD card"]);
        tree.expand(Section::Drives, Path::new("/Volumes/SD"));
        settle(&mut tree, DISK);
        assert_eq!(shown(&tree)[4..], ["v SD card 0", "  DCIM 8"]);
    }

    #[test]
    fn the_open_folder_shows_with_its_parents_open() {
        let mut tree = Tree::new(config());
        assert!(tree.set_open(Some(Path::new("/u/Pictures/2026/Roll 14"))));
        // Findable before anything is read.
        assert_eq!(shown(&tree), ["v Pictures", "  v 2026", "    Roll 14 *", "> Downloads"]);
        settle(&mut tree, DISK);
        assert_eq!(shown(&tree), ["v Pictures 0", "  2025 4", "  v 2026 0", "    Roll 13 12", "    > Roll 14 16 *", "> Downloads"]);
        assert!(!tree.set_open(Some(Path::new("/u/Pictures/2026/Roll 14"))));
        tree.fold(Section::Places, Path::new("/u/Pictures"));
        assert_eq!(shown(&tree), ["> Pictures 0", "> Downloads"], "folding the way to it is the person's choice");
    }

    #[test]
    fn a_folder_outside_the_roots_gets_its_own() {
        let mut tree = Tree::new(config());
        tree.set_open(Some(Path::new("/u/Desktop/Shoot")));
        settle(&mut tree, DISK);
        // Opening it opened Desktop, so its neighbour is counted too.
        assert_eq!(shown(&tree)[2..], ["v Desktop 1", "  Other 6", "  Shoot 5 *"]);
        // Elsewhere, then back: the root stays.
        tree.set_open(Some(Path::new("/u/Pictures/2025")));
        assert!(shown(&tree).iter().any(|r| r == "v Desktop 1"));
        let mut tree = Tree::new(config());
        tree.set_open(Some(Path::new("/srv/scans/roll")));
        assert_eq!(shown(&tree)[2..], ["v scans", "  roll *"]);
    }

    #[test]
    fn a_folder_on_a_volume_goes_under_cards_and_drives() {
        let mut tree = Tree::new(config());
        tree.set_open(Some(Path::new("/Volumes/SD/DCIM")));
        let rows = tree.rows();
        assert!(rows.contains(&Row::Heading(Section::Drives)));
        assert_eq!(shown(&tree)[2..], ["v SD", "  DCIM *"]);
        tree.set_volumes(vec![Volume { path: "/Volumes/SD".into(), name: "SD".into() }]);
        settle(&mut tree, DISK);
        assert_eq!(shown(&tree)[2..], ["v SD 0", "  DCIM 8 *"]);
    }

    #[test]
    fn pins_lead_the_list() {
        let mut tree = Tree::new(config());
        assert!(!tree.rows().contains(&Row::Heading(Section::Pinned)), "hidden if empty");
        tree.set_pins(&["/u/Pictures/2026".into(), "/u/Documents/x".into()]);
        let read = settle(&mut tree, DISK);
        assert_eq!(tree.rows()[0], Row::Heading(Section::Pinned));
        assert_eq!(shown(&tree)[..2], ["> 2026 0", "> x"]);
        assert!(!read.contains(&PathBuf::from("/u/Documents/x")), "guarded");
    }

    #[test]
    fn late_answers_are_dropped() {
        let mut tree = Tree::new(config());
        tree.expand(Section::Places, Path::new("/u/Pictures"));
        let rows = tree.rows();
        let jobs = tree.take_jobs(&rows, 0..rows.len(), Instant::now(), 100);
        let (path, ticket) = jobs.iter().find(|j| j.0 == Path::new("/u/Pictures")).unwrap().clone();
        assert!(tree.take_jobs(&rows, 0..rows.len(), Instant::now(), 100).is_empty(), "asked once");
        tree.forget();
        assert!(!tree.apply(&path, ticket, contents("/u/Pictures", 9, &[])), "asked before the counts changed");
        assert_eq!(shown(&tree)[0], "v Pictures", "no count from it");
        // A row folded away before its answer came.
        settle(&mut tree, DISK);
        tree.expand(Section::Places, Path::new("/u/Pictures/2026"));
        settle(&mut tree, DISK);
        tree.stale(Path::new("/u/Pictures/2026"));
        let rows = tree.rows();
        let jobs = tree.take_jobs(&rows, 0..rows.len(), Instant::now(), 100);
        assert_eq!(jobs.len(), 1);
        tree.fold(Section::Places, Path::new("/u/Pictures"));
        assert!(!tree.apply(&jobs[0].0, jobs[0].1, contents("/u/Pictures/2026", 1, &[])));
    }

    #[test]
    fn only_rows_in_view_or_expanded_are_read_and_stuck_reads_dont_block() {
        let mut tree = Tree::new(config());
        tree.expand(Section::Places, Path::new("/u/Pictures"));
        let names: Vec<String> = (0..100).map(|i| format!("r{i:03}")).collect();
        let rows = tree.rows();
        let (path, ticket) = tree.take_jobs(&rows, 0..2, Instant::now(), 1)[0].clone();
        tree.apply(&path, ticket, contents("/u/Pictures", 0, &names.iter().map(String::as_str).collect::<Vec<_>>()));
        let rows = tree.rows();
        let view = visible(&rows, 0.0, 200.0);
        assert!(view.end < 10, "{view:?}");
        let start = Instant::now();
        let first = tree.take_jobs(&rows, view.clone(), start, 3);
        assert_eq!(first.len(), 3);
        assert!(tree.take_jobs(&rows, view.clone(), start, 3).is_empty());
        // Those three hang: after a while others go anyway.
        let later = tree.take_jobs(&rows, view.clone(), start + STUCK * 2, 3);
        assert_eq!(later.len(), 3);
        assert!(later.iter().all(|j| !first.iter().any(|f| f.0 == j.0)));
        let rest = tree.take_jobs(&rows, view.clone(), start + STUCK * 4, 100);
        assert!(rest.len() + 6 <= view.len() + 1, "nothing out of view: {}", rest.len());
    }

    #[test]
    fn keys_move_expand_fold_and_open() {
        let mut tree = Tree::new(config());
        tree.set_open(Some(Path::new("/u/Pictures/2026/Roll 13")));
        settle(&mut tree, DISK);
        let mut cursor = None;
        let at = |c: &Option<Cursor>| c.as_ref().map(|c| folder_name(&c.1)).unwrap_or_default();
        // From the open folder.
        tree.key(Key::Down, &mut cursor);
        assert_eq!(at(&cursor), "Roll 14");
        tree.key(Key::Right, &mut cursor);
        assert!(tree.is_expanded(Section::Places, Path::new("/u/Pictures/2026/Roll 14")));
        settle(&mut tree, DISK);
        tree.key(Key::Right, &mut cursor);
        assert_eq!(at(&cursor), "Selects");
        assert_eq!(tree.key(Key::Enter, &mut cursor), Some("/u/Pictures/2026/Roll 14/Selects".into()));
        tree.key(Key::Left, &mut cursor);
        assert_eq!(at(&cursor), "Roll 14");
        tree.key(Key::Left, &mut cursor);
        assert!(!tree.is_expanded(Section::Places, Path::new("/u/Pictures/2026/Roll 14")));
        tree.key(Key::Up, &mut cursor);
        assert_eq!(at(&cursor), "Roll 13");
    }

    #[test]
    fn a_folder_without_photographs_comes_out_empty() {
        let p = Path::new("/u/Pictures/2026");
        assert_eq!(opening(p, &contents("/u/Pictures/2026", 0, &["a"])), Opening::Empty(1));
        assert_eq!(opening(p, &contents("/u/Pictures/2026", 2, &["a"])), Opening::Open(p.join("a.jpg")));
        assert_eq!(opening(p, &contents("/u/Pictures/2026", 0, &[])), Opening::Empty(0));
        assert_eq!(opening(p, &Err(())), Opening::Say("“2026” can’t be read.".into()));
    }

    /// Issue #24's kind: the rows are built when something in them changes,
    /// never because the grid drew or scrolled.
    #[test]
    fn asking_for_the_rows_again_builds_nothing() {
        let mut tree = Tree::new(Config { home: "/u".into(), places: vec!["/u/Pictures".into()], guarded: vec![], guarded_mounts: None });
        let pictures: &[(&str, usize, &[&str])] = &[("/u/Pictures", 0, &["2026"])];
        tree.expand(Section::Places, Path::new("/u/Pictures"));
        settle(&mut tree, pictures);
        tree.set_open(Some(Path::new("/u/Pictures/2026")));
        tree.rows();
        let built = tree.builds();
        for _ in 0..500 {
            // What a frame does.
            tree.set_pins(&[]);
            tree.set_open(Some(Path::new("/u/Pictures/2026")));
            let rows = tree.rows();
            tree.take_jobs(&rows, 0..rows.len(), Instant::now(), 0);
            tree.enter(Path::new("/u/Pictures/2026"));
        }
        assert_eq!(tree.builds(), built);
        tree.fold(Section::Places, Path::new("/u/Pictures"));
        tree.rows();
        assert_eq!(tree.builds(), built + 1);
    }

    #[test]
    fn a_folder_that_has_gone_keeps_its_row_marked() {
        let mut tree = Tree::new(Config { home: "/u".into(), places: vec!["/u/Pictures".into()], guarded: vec![], guarded_mounts: None });
        settle(&mut tree, &[("/u/Pictures", 0, &[])]);
        let gone = Path::new("/u/Pictures/old");
        tree.set_open(Some(gone));
        let row = |tree: &Tree| tree.rows().iter().filter_map(Row::folder).find(|f| f.path == gone).cloned().unwrap();
        assert!(!row(&tree).gone);
        tree.set_gone(gone, true);
        assert!(row(&tree).gone && row(&tree).open);
        tree.set_gone(gone, false);
        assert!(!row(&tree).gone);
    }

    #[test]
    fn deep_rows_keep_room_for_their_names() {
        assert_eq!(indent(2, 230.0, 2), 28.0);
        for (depth, width, digits) in [(11, 230.0, 0), (12, 230.0, 4), (40, 420.0, 3), (12, 180.0, 4)] {
            let count = if digits == 0 { 0.0 } else { 8.0 + 7.0 * digits as f64 };
            assert!(width - ROW_PAD - count - indent(depth, width, digits) >= NAME_LEAST.min(width - ROW_PAD - count), "{depth} {width}");
        }
    }

    #[test]
    fn linux_volumes_are_the_mounts_people_plug_in() {
        let table = "/dev/sda1 / ext4 rw 0 0\n/dev/sdb1 /run/media/n/SD\\040CARD vfat rw 0 0\nsrv:/x /mnt/nas nfs rw 0 0\nproc /proc proc rw 0 0\n";
        let names: Vec<String> = mounted(table).into_iter().map(|v| v.name).collect();
        assert_eq!(names, ["nas", "SD CARD"]);
    }

    #[test]
    fn a_pinned_folder_unfolds_in_place_and_opening_one_leaves_the_tree_below_alone() {
        let mut tree = Tree::new(config());
        let year = Path::new("/u/Pictures/2026");
        tree.set_pins(&[year.to_path_buf()]);
        tree.keep(year, contents("/u/Pictures/2026", 0, &["Roll 14"]));
        let pinned = |tree: &Tree| {
            tree.rows().iter().filter_map(Row::folder).filter(|f| f.section == Section::Pinned).map(|f| (f.name.clone(), f.depth, f.expanded)).collect::<Vec<_>>()
        };
        let places = |tree: &Tree| tree.rows().iter().filter_map(Row::folder).filter(|f| f.section == Section::Places).count();
        assert_eq!(pinned(&tree), [("2026".to_string(), 0, false)]);
        let before = places(&tree);

        // A click on a pin without photographs of its own.
        assert!(tree.expand(Section::Pinned, year));
        assert_eq!(pinned(&tree), [("2026".to_string(), 0, true), ("Roll 14".to_string(), 1, false)]);
        assert_eq!(places(&tree), before);
        // Again: nothing to unfold, which the app says.
        assert!(!tree.expand(Section::Pinned, year));

        // Opening a folder from under the pin unfolds its place in the tree,
        // not another pin.
        tree.set_open(Some(Path::new("/u/Pictures/2026/Roll 14")));
        assert!(tree.is_expanded(Section::Places, year));
        tree.fold(Section::Places, year);
        assert!(tree.is_expanded(Section::Pinned, year));
        tree.show_open();
        assert!(tree.is_expanded(Section::Places, year));
    }
}
