//! Moving and copying photographs into another folder. These are people's
//! originals, so: nothing is ever overwritten (every file gets its name with
//! an operation that fails if it is taken), a photograph whose files can't
//! all arrive stays whole where it was, and a move never crosses disks (that
//! is a copy, which leaves the originals).
//!
//! A photograph's files are itself, its `.negs` sidecar (which holds its
//! duplicates too, so they always travel with it), its camera picture with
//! that one's sidecar, and the `.xmp` other apps keep their edits in. All of this blocks: call it off the UI thread.

use crate::folder::{CAMERA_PICTURE_EXTENSIONS, is_camera_picture, is_raw};
use crate::sidecar;
use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Move,
    Copy,
}

/// A photograph to transfer: its file, and the camera picture paired with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Photo {
    pub photo: PathBuf,
    pub companion: Option<PathBuf>,
}

/// A photograph that arrived: every file's old and new path, the
/// photograph's own last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrived {
    pub files: Vec<(PathBuf, PathBuf)>,
}

impl Arrived {
    /// The photograph's own old and new path.
    pub fn photo(&self) -> (&Path, &Path) {
        let (from, to) = self.files.last().expect("a photograph has a file");
        (from, to)
    }
}

/// Why a photograph stayed behind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    /// A file of it is taken at the destination.
    AlreadyThere,
    /// It's no longer where it was.
    Missing,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub arrived: Vec<Arrived>,
    pub skipped: Vec<(PathBuf, Skip)>,
    /// Stopped before the end; what hadn't arrived whole was taken back.
    pub cancelled: bool,
    /// Files a failed rollback left at the destination, or moved there
    /// without the rest of their photograph.
    pub stranded: Vec<PathBuf>,
}

/// How far along it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// Photographs finished, of `photos`.
    pub done: usize,
    pub photos: usize,
}

/// Whether both folders are on one volume, so a move is a rename. `None` if
/// it can't be told. Touches the disk.
pub fn same_volume(a: &Path, b: &Path) -> Option<bool> {
    Some(volume(a)? == volume(b)?)
}

#[cfg(unix)]
fn volume(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|m| m.dev())
}

#[cfg(windows)]
fn volume(path: &Path) -> Option<String> {
    let path = wide(&fs::canonicalize(path).ok()?);
    let mut out = [0u16; 261];
    // SAFETY: `path` ends in a nul and `out` is as long as is said.
    if unsafe { GetVolumePathNameW(path.as_ptr(), out.as_mut_ptr(), out.len() as u32) } == 0 {
        return None;
    }
    let end = out.iter().position(|&c| c == 0).unwrap_or(out.len());
    Some(String::from_utf16_lossy(&out[..end]).to_lowercase())
}

#[cfg(not(any(unix, windows)))]
fn volume(_: &Path) -> Option<u64> {
    None
}

/// The files that go with `photo`, those that exist, the photograph last.
/// `leaving` are the other photographs going with it.
fn files_of(photo: &Photo, leaving: &HashSet<&Path>) -> Vec<PathBuf> {
    let mut pictures: Vec<PathBuf> = photo.companion.iter().cloned().collect();
    // Lightroom's `IMG_1.xmp`, which is about the RAW.
    let mut xmps: Vec<PathBuf> = Vec::new();
    // A RAW's HEIF that isn't listed (a second camera picture, or pairing is
    // off) goes too, unless another RAW of that name stays behind.
    if is_raw(&photo.photo)
        && let (Some(folder), Some(stem)) = (photo.photo.parent(), photo.photo.file_stem())
    {
        let stem = stem.to_string_lossy().to_lowercase();
        let mut heifs = Vec::new();
        let mut shared = false;
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.file_stem().is_none_or(|s| s.to_string_lossy().to_lowercase() != stem) || path == photo.photo {
                continue;
            }
            if is_raw(&path) {
                shared |= !leaving.contains(path.as_path());
            } else if is_camera_picture(&path) && !is_listed(&path) && CAMERA_PICTURE_EXTENSIONS.contains(&extension(&path).as_str()) {
                heifs.push(path);
            } else if extension(&path) == XMP {
                xmps.push(path);
            }
        }
        if shared {
            xmps.clear();
        } else {
            heifs.sort();
            pictures.extend(heifs.into_iter().filter(|h| Some(h) != photo.companion.as_ref()));
        }
    }
    let mut out = xmps;
    for file in pictures.iter().chain([&photo.photo]) {
        let sidecar = sidecar::sidecar_path(file);
        for path in [sidecar, xmp_beside(file), file.clone()] {
            if fs::symlink_metadata(&path).is_ok() {
                out.push(path);
            }
        }
    }
    out
}

const XMP: &str = "xmp";

/// darktable's `IMG_1.CR3.xmp`.
fn xmp_beside(file: &Path) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(".xmp");
    file.with_file_name(name)
}

/// A photograph of its own in the listing, camera picture or not.
fn is_listed(path: &Path) -> bool {
    crate::folder::is_photo(path)
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn lower_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// The destination as it was before anything arrived.
struct There {
    /// Names, lower-cased: ones differing only in case collide too.
    names: HashSet<String>,
    raws: HashSet<String>,
    pictures: HashSet<String>,
}

impl There {
    fn read(folder: &Path) -> io::Result<There> {
        let mut there = There { names: HashSet::new(), raws: HashSet::new(), pictures: HashSet::new() };
        for entry in fs::read_dir(folder)? {
            let path = entry?.path();
            there.names.insert(lower_name(&path));
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            if is_raw(&path) {
                there.raws.insert(stem);
            } else if is_camera_picture(&path) {
                there.pictures.insert(stem);
            }
        }
        Ok(there)
    }

    /// Whether any of `files` would collide: a name or its sidecar's taken,
    /// or a RAW or camera picture that would pair with a stranger's.
    fn takes(&self, files: &[PathBuf]) -> bool {
        files.iter().any(|file| {
            let name = lower_name(file);
            let stem = file.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
            self.names.contains(&name)
                || (extension(file) != sidecar::EXTENSION && self.names.contains(&format!("{name}.{}", sidecar::EXTENSION)))
                // A stranger's edits would become this one's.
                || (extension(file) != XMP && self.names.contains(&format!("{name}.{XMP}")))
                || (is_raw(file) && self.names.contains(&format!("{stem}.{XMP}")))
                || (is_raw(file) && self.pictures.contains(&stem))
                || (is_camera_picture(file) && self.raws.contains(&stem))
        })
    }
}

/// Moves or copies `photos` into `destination`, one photograph at a time.
pub fn transfer(photos: &[Photo], destination: &Path, kind: Kind, cancel: &AtomicBool, mut progress: impl FnMut(Progress)) -> Report {
    let mut report = Report::default();
    let there = There::read(destination);
    let leaving: HashSet<&Path> = photos.iter().map(|p| p.photo.as_path()).collect();
    // Two RAWs of one name share their HEIF and `.xmp`: copied once.
    let mut taken: HashSet<PathBuf> = HashSet::new();
    for (done, photo) in photos.iter().enumerate() {
        progress(Progress { done, photos: photos.len() });
        if cancel.load(Ordering::SeqCst) {
            report.cancelled = true;
            break;
        }
        let path = photo.photo.clone();
        let there = match &there {
            Ok(there) => there,
            Err(e) => {
                report.skipped.push((path, Skip::Failed(e.to_string())));
                continue;
            }
        };
        if fs::symlink_metadata(&photo.photo).is_err() {
            report.skipped.push((path, Skip::Missing));
            continue;
        }
        let mut files = files_of(photo, &leaving);
        files.retain(|f| !taken.contains(f));
        if there.takes(&files) {
            report.skipped.push((path, Skip::AlreadyThere));
            continue;
        }
        let pairs: Vec<(PathBuf, PathBuf)> = files.into_iter().filter_map(|from| from.file_name().map(|n| destination.join(n)).map(|to| (from, to))).collect();
        match group(&pairs, kind, cancel, &mut report.stranded) {
            Ok(()) => {
                taken.extend(pairs.iter().map(|p| p.0.clone()));
                report.arrived.push(Arrived { files: pairs });
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted && cancel.load(Ordering::SeqCst) => {
                report.cancelled = true;
                break;
            }
            Err(e) => report.skipped.push((path, skip(e))),
        }
    }
    progress(Progress { done: report.arrived.len() + report.skipped.len(), photos: photos.len() });
    report
}

/// Undoes a move: each photograph goes back whole, or stays where it is.
/// Also how a move is done again (`arrived` of the undo, reversed).
pub fn move_back(arrived: &[Arrived], cancel: &AtomicBool, mut progress: impl FnMut(Progress)) -> Report {
    let mut report = Report::default();
    for (done, photo) in arrived.iter().enumerate() {
        progress(Progress { done, photos: arrived.len() });
        if cancel.load(Ordering::SeqCst) {
            report.cancelled = true;
            break;
        }
        let pairs: Vec<(PathBuf, PathBuf)> = photo.files.iter().map(|(from, to)| (to.clone(), from.clone())).collect();
        let (current, _) = photo_of(&pairs);
        if pairs.iter().any(|(from, _)| fs::symlink_metadata(from).is_err()) {
            report.skipped.push((current, Skip::Missing));
            continue;
        }
        // A sidecar made since (nothing was there when it left) stays with
        // what's there now, so the photograph does too.
        let targets: Vec<PathBuf> = pairs.iter().map(|p| p.1.clone()).collect();
        let taken = targets.iter().any(|to| fs::symlink_metadata(to).is_ok() || (extension(to) != sidecar::EXTENSION && fs::symlink_metadata(sidecar::sidecar_path(to)).is_ok()));
        if taken {
            report.skipped.push((current, Skip::AlreadyThere));
            continue;
        }
        // A rating given at the new place made a sidecar: it comes back too.
        let mut pairs = pairs;
        let made: Vec<(PathBuf, PathBuf)> = pairs
            .iter()
            .filter(|(from, _)| extension(from) != sidecar::EXTENSION)
            .map(|(from, to)| (sidecar::sidecar_path(from), sidecar::sidecar_path(to)))
            .filter(|(from, _)| !pairs.iter().any(|p| p.0 == *from) && fs::symlink_metadata(from).is_ok())
            .collect();
        pairs.splice(0..0, made);
        match group(&pairs, Kind::Move, cancel, &mut report.stranded) {
            Ok(()) => report.arrived.push(Arrived { files: pairs }),
            Err(e) => report.skipped.push((current, skip(e))),
        }
    }
    report
}

fn photo_of(pairs: &[(PathBuf, PathBuf)]) -> (PathBuf, PathBuf) {
    pairs.last().cloned().expect("a photograph has a file")
}

fn skip(error: io::Error) -> Skip {
    // ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
    if cfg!(windows) && matches!(error.raw_os_error(), Some(32 | 33)) {
        return Skip::Failed("another program has it open".into());
    }
    match error.kind() {
        io::ErrorKind::AlreadyExists => Skip::AlreadyThere,
        io::ErrorKind::CrossesDevices => Skip::Failed("it is on another disk".into()),
        io::ErrorKind::PermissionDenied => Skip::Failed("permission denied".into()),
        io::ErrorKind::ReadOnlyFilesystem => Skip::Failed("the disk is read-only".into()),
        io::ErrorKind::StorageFull => Skip::Failed("the disk is full".into()),
        _ => Skip::Failed(error.to_string()),
    }
}

/// One photograph's files: all of them arrive, or none.
fn group(pairs: &[(PathBuf, PathBuf)], kind: Kind, cancel: &AtomicBool, stranded: &mut Vec<PathBuf>) -> io::Result<()> {
    match kind {
        Kind::Move => {
            for (index, (from, to)) in pairs.iter().enumerate() {
                if let Err(error) = fail_point(to).and_then(|()| rename_new(from, to)) {
                    for (from, to) in pairs[..index].iter().rev() {
                        if rename_new(to, from).is_err() {
                            stranded.push(to.clone());
                        }
                    }
                    return Err(error);
                }
            }
            Ok(())
        }
        Kind::Copy => {
            let mut temporaries: Vec<PathBuf> = Vec::new();
            let mut made: Vec<&Path> = Vec::new();
            let result = (|| {
                for (from, to) in pairs {
                    let temporary = temporary(to);
                    temporaries.push(temporary.clone());
                    fail_point(to)?;
                    copy_new(from, &temporary, cancel)?;
                }
                for ((_, to), temporary) in pairs.iter().zip(&temporaries) {
                    rename_new(temporary, to)?;
                    made.push(to);
                }
                Ok(())
            })();
            if result.is_err() {
                for path in made.iter().copied().chain(temporaries.iter().map(PathBuf::as_path)) {
                    if fs::remove_file(path).is_err() && fs::symlink_metadata(path).is_ok() {
                        stranded.push(path.to_path_buf());
                    }
                }
            }
            result
        }
    }
}

/// A hidden name beside `to` that no listing takes for a photograph.
fn temporary(to: &Path) -> PathBuf {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let number = COUNT.fetch_add(1, Ordering::Relaxed);
    to.with_file_name(format!(".negs-copy-{}-{number}.tmp", std::process::id()))
}

/// Copies into a file that mustn't exist, with its date (thumbnails are
/// filed by it), and waits until it's on the disk.
fn copy_new(from: &Path, to: &Path, cancel: &AtomicBool) -> io::Result<()> {
    let mut source = fs::File::open(from)?;
    let metadata = source.metadata()?;
    let mut target = fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let mut buffer = vec![0; 1 << 20];
    let mut copied = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let read = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        target.write_all(&buffer[..read])?;
        copied += read as u64;
    }
    if copied != metadata.len() {
        return Err(io::Error::other("it changed while it was copied"));
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        // Finder's tags and comments; a disk without them copies without.
        // SAFETY: both files are open.
        unsafe { fcopyfile(source.as_raw_fd(), target.as_raw_fd(), std::ptr::null_mut(), 1 << 2) };
    }
    if let Ok(modified) = metadata.modified() {
        let _ = target.set_modified(modified);
    }
    target.sync_all()
}

/// Renames `from` to `to`, failing with `AlreadyExists` if `to` is taken,
/// rather than replacing it.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    rename_exclusive(from, to)
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn renamex_np(from: *const std::ffi::c_char, to: *const std::ffi::c_char, flags: std::ffi::c_uint) -> std::ffi::c_int;
    fn fcopyfile(from: std::ffi::c_int, to: std::ffi::c_int, state: *mut std::ffi::c_void, flags: u32) -> std::ffi::c_int;
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
unsafe extern "C" {
    fn renameat2(from_dir: std::ffi::c_int, from: *const std::ffi::c_char, to_dir: std::ffi::c_int, to: *const std::ffi::c_char, flags: std::ffi::c_uint) -> std::ffi::c_int;
}

#[cfg(unix)]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "macos", all(target_os = "linux", target_env = "gnu")))]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput));
        let (a, b) = (c(from)?, c(to)?);
        // SAFETY: both paths end in a nul.
        #[cfg(target_os = "macos")]
        let done = unsafe { renamex_np(a.as_ptr(), b.as_ptr(), 4 /* RENAME_EXCL */) };
        #[cfg(not(target_os = "macos"))]
        let done = unsafe { renameat2(-100 /* AT_FDCWD */, a.as_ptr(), -100, b.as_ptr(), 1 /* RENAME_NOREPLACE */) };
        if done == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // Some disks (exFAT, network shares) don't know the flag.
        // ENOTSUP and EOPNOTSUPP on the Mac; EINVAL, ENOSYS and EOPNOTSUPP on Linux.
        let unknown: &[i32] = if cfg!(target_os = "macos") { &[45, 102, 22] } else { &[22, 38, 95] };
        if !error.raw_os_error().is_some_and(|code| unknown.contains(&code)) {
            return Err(error);
        }
    }
    claim_then_rename(from, to)
}

/// Where the system has no exclusive rename: takes the name with an empty
/// file of our own, which fails if it's taken, and renames over that.
#[cfg(not(windows))]
fn claim_then_rename(from: &Path, to: &Path) -> io::Result<()> {
    fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    fs::rename(from, to).inspect_err(|_| release(from, to))
}

/// Takes back a claimed name after a rename that said it failed. A network
/// disk can say so having done it: then `to` is the photograph itself, and
/// only our own empty file, with the source still there, is removed.
#[cfg(not(windows))]
fn release(from: &Path, to: &Path) {
    if fs::symlink_metadata(from).is_ok() && fs::symlink_metadata(to).is_ok_and(|m| m.is_file() && m.len() == 0) {
        let _ = fs::remove_file(to);
    }
}

#[cfg(not(any(unix, windows)))]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    claim_then_rename(from, to)
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    fn GetVolumePathNameW(path: *const u16, volume: *mut u16, length: u32) -> i32;
}

/// A path for the wide API, past 260 characters too.
#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut out: Vec<u16> = path.as_os_str().encode_wide().collect();
    let text = path.to_string_lossy();
    if out.len() >= 248 && path.is_absolute() && !text.starts_with(r"\\?\") {
        let back: Vec<u16> = out.iter().map(|&c| if c == '/' as u16 { '\\' as u16 } else { c }).collect();
        out = if let Some(share) = back.strip_prefix(&['\\' as u16, '\\' as u16][..]) {
            r"\\?\UNC\".encode_utf16().chain(share.iter().copied()).collect()
        } else {
            r"\\?\".encode_utf16().chain(back).collect()
        };
    }
    out.push(0);
    out
}

#[cfg(windows)]
fn rename_exclusive(from: &Path, to: &Path) -> io::Result<()> {
    let (a, b) = (wide(from), wide(to));
    // No MOVEFILE_REPLACE_EXISTING (std's rename has it) and no
    // MOVEFILE_COPY_ALLOWED: taken names and other disks fail.
    // SAFETY: both paths end in a nul.
    if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
thread_local! {
    /// A file name whose arrival fails, to test a failure partway.
    static FAIL: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

fn fail_point(_to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if FAIL.with(|f| f.borrow().as_deref().is_some_and(|name| _to.file_name().is_some_and(|n| n == name))) {
        return Err(io::Error::other("made to fail"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        /// `a` with the files named, each holding its own name, and an empty `b`.
        fn new(name: &str, files: &[&str]) -> Scratch {
            let root = std::env::temp_dir().join(format!("negs-transfer-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("a")).unwrap();
            fs::create_dir_all(root.join("b")).unwrap();
            for file in files {
                fs::write(root.join("a").join(file), file).unwrap();
            }
            Scratch(root)
        }

        /// `path` with "/" between its parts, whatever the system's is.
        fn path(&self, path: &str) -> PathBuf {
            path.split('/').fold(self.0.clone(), |folder, part| folder.join(part))
        }

        fn names(&self, folder: &str) -> Vec<String> {
            // Without the "._" files macOS keeps on a disk that can't hold a
            // file's attributes itself.
            let mut names: Vec<String> = fs::read_dir(self.path(folder)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with("._")).collect();
            names.sort();
            names
        }

        fn run(&self, photos: &[(&str, Option<&str>)], kind: Kind) -> Report {
            let photos: Vec<Photo> = photos.iter().map(|(p, c)| Photo { photo: self.path("a").join(p), companion: c.map(|c| self.path("a").join(c)) }).collect();
            transfer(&photos, &self.path("b"), kind, &AtomicBool::new(false), |_| {})
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            FAIL.with(|f| *f.borrow_mut() = None);
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const PAIR: [&str; 4] = ["IMG_1.CR3", "IMG_1.CR3.negs", "IMG_1.jpg", "IMG_1.jpg.negs"];

    #[test]
    fn a_photograph_takes_its_sidecar_and_pair_and_leaves_the_others() {
        let s = Scratch::new("pair", &[PAIR[0], PAIR[1], PAIR[2], PAIR[3], "IMG_1.HEIC", "IMG_2.CR3", "IMG_2.CR3.negs"]);
        let report = s.run(&[("IMG_1.CR3", Some("IMG_1.jpg"))], Kind::Move);
        assert_eq!(report.skipped, []);
        // The second camera picture, listed nowhere, goes too.
        assert_eq!(s.names("b"), ["IMG_1.CR3", "IMG_1.CR3.negs", "IMG_1.HEIC", "IMG_1.jpg", "IMG_1.jpg.negs"]);
        assert_eq!(s.names("a"), ["IMG_2.CR3", "IMG_2.CR3.negs"]);
        assert_eq!(report.arrived[0].photo().1, s.path("b/IMG_1.CR3"));
        assert_eq!(fs::read(s.path("b/IMG_1.CR3.negs")).unwrap(), b"IMG_1.CR3.negs");

        let undone = move_back(&report.arrived, &AtomicBool::new(false), |_| {});
        assert_eq!(undone.skipped, []);
        assert_eq!(s.names("b"), Vec::<String>::new());
        assert_eq!(s.names("a").len(), 7);
    }

    #[test]
    fn other_apps_edits_go_along_and_collide() {
        let files = ["IMG_1.CR3", "IMG_1.CR3.xmp", "IMG_1.xmp", "IMG_2.CR3", "IMG_2.xmp"];
        let s = Scratch::new("xmp", &files);
        let report = s.run(&[("IMG_1.CR3", None)], Kind::Move);
        assert_eq!(report.skipped, []);
        assert_eq!(s.names("b"), files[..3]);
        assert_eq!(s.names("a"), files[3..]);
        assert_eq!(move_back(&report.arrived, &AtomicBool::new(false), |_| {}).skipped, []);
        assert_eq!(s.names("a"), files);

        // A stranger's would be read as this photograph's.
        for theirs in ["IMG_1.xmp", "img_1.cr3.xmp"] {
            let s = Scratch::new("xmp-taken", &["IMG_1.CR3"]);
            fs::write(s.path("b").join(theirs), "theirs").unwrap();
            assert_eq!(s.run(&[("IMG_1.CR3", None)], Kind::Move).skipped.len(), 1, "{theirs}");
        }

        // Shared by two RAWs of one name: it stays with the one left behind,
        // and is copied once for both.
        let s = Scratch::new("xmp-shared", &["IMG_1.CR3", "IMG_1.DNG", "IMG_1.xmp"]);
        assert_eq!(s.run(&[("IMG_1.CR3", None), ("IMG_1.DNG", None)], Kind::Copy).skipped, []);
        assert_eq!(s.names("b"), ["IMG_1.CR3", "IMG_1.DNG", "IMG_1.xmp"]);
        let s = Scratch::new("xmp-stays", &["IMG_1.CR3", "IMG_1.DNG", "IMG_1.xmp"]);
        assert_eq!(s.run(&[("IMG_1.CR3", None)], Kind::Move).skipped, []);
        assert_eq!(s.names("a"), ["IMG_1.DNG", "IMG_1.xmp"]);
    }

    #[test]
    fn unpaired_a_raw_and_its_jpeg_are_two_photographs() {
        let s = Scratch::new("unpaired", &["IMG_1.CR3", "IMG_1.jpg", "IMG_1.jpg.negs"]);
        s.run(&[("IMG_1.jpg", None)], Kind::Move);
        assert_eq!(s.names("a"), ["IMG_1.CR3"]);
        assert_eq!(s.names("b"), ["IMG_1.jpg", "IMG_1.jpg.negs"]);
        // Both in one go don't collide with each other.
        let s = Scratch::new("unpaired-both", &["IMG_1.CR3", "IMG_1.jpg"]);
        let report = s.run(&[("IMG_1.CR3", None), ("IMG_1.jpg", None)], Kind::Move);
        assert_eq!((report.arrived.len(), report.skipped.len()), (2, 0));
    }

    #[test]
    fn a_taken_name_leaves_the_whole_photograph_behind_and_overwrites_nothing() {
        // Each: what's at the destination already.
        for (i, taken) in ["IMG_1.jpg", "img_1.cr3", "IMG_1.CR3.NEGS", "IMG_1.jpg.negs", "IMG_1.heic"].into_iter().enumerate() {
            for kind in [Kind::Move, Kind::Copy] {
                let s = Scratch::new(&format!("taken-{i}"), &[PAIR[0], PAIR[1], PAIR[2], "IMG_2.CR3"]);
                fs::write(s.path("b").join(taken), "theirs").unwrap();
                let report = s.run(&[("IMG_1.CR3", Some("IMG_1.jpg")), ("IMG_2.CR3", None)], kind);
                assert_eq!(report.skipped, [(s.path("a/IMG_1.CR3"), Skip::AlreadyThere)], "{taken}");
                assert_eq!(report.arrived.len(), 1);
                assert_eq!(fs::read(s.path("b").join(taken)).unwrap(), b"theirs");
                assert_eq!(s.names("b").len(), 2, "{taken}");
                assert!(s.path("a/IMG_1.CR3").exists() && s.path("a/IMG_1.CR3.negs").exists() && s.path("a/IMG_1.jpg").exists());
            }
        }
    }

    #[test]
    fn a_folder_that_has_gone_takes_nothing_and_isnt_made() {
        let s = Scratch::new("gone", &["IMG_1.jpg", "IMG_1.jpg.negs"]);
        fs::remove_dir(s.path("b")).unwrap();
        for kind in [Kind::Move, Kind::Copy] {
            let report = s.run(&[("IMG_1.jpg", None)], kind);
            assert!(report.arrived.is_empty() && matches!(report.skipped[..], [(_, Skip::Failed(_))]), "{report:?}");
            assert_eq!(s.names("a"), ["IMG_1.jpg", "IMG_1.jpg.negs"]);
            assert!(!s.path("b").exists());
        }
    }

    #[test]
    fn renaming_onto_a_file_fails() {
        let s = Scratch::new("exclusive", &["one", "two"]);
        assert_eq!(rename_new(&s.path("a/one"), &s.path("a/two")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(s.path("a/two")).unwrap(), b"two");
        assert!(s.path("a/one").exists());
        #[cfg(not(windows))]
        assert_eq!(claim_then_rename(&s.path("a/one"), &s.path("a/two")).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        rename_new(&s.path("a/one"), &s.path("a/three")).unwrap();
        assert_eq!(fs::read(s.path("a/three")).unwrap(), b"one");
    }

    #[test]
    fn a_failure_partway_leaves_the_photograph_where_it_was() {
        for kind in [Kind::Move, Kind::Copy] {
            for failing in PAIR {
                let s = Scratch::new("partway", &[PAIR[0], PAIR[1], PAIR[2], PAIR[3], "IMG_2.jpg"]);
                FAIL.with(|f| *f.borrow_mut() = Some(failing.into()));
                let report = s.run(&[("IMG_1.CR3", Some("IMG_1.jpg")), ("IMG_2.jpg", None)], kind);
                assert!(matches!(report.skipped[..], [(_, Skip::Failed(_))]), "{failing} {report:?}");
                assert_eq!(report.stranded, Vec::<PathBuf>::new());
                assert_eq!(s.names("b"), ["IMG_2.jpg"], "{kind:?} {failing}");
                for file in PAIR {
                    assert_eq!(fs::read(s.path("a").join(file)).unwrap(), file.as_bytes());
                }
            }
        }
    }

    #[test]
    fn copying_leaves_the_originals_and_keeps_dates() {
        let s = Scratch::new("copy", &["IMG_1.CR3", "IMG_1.CR3.negs"]);
        let date = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        fs::OpenOptions::new().write(true).open(s.path("a/IMG_1.CR3")).unwrap().set_modified(date).unwrap();
        let mut seen = Vec::new();
        let report = transfer(&[Photo { photo: s.path("a/IMG_1.CR3"), companion: None }], &s.path("b"), Kind::Copy, &AtomicBool::new(false), |p| seen.push(p.done));
        assert_eq!(report.skipped, []);
        assert_eq!(seen, [0, 1]);
        // No temporary file is left.
        assert_eq!(s.names("a"), s.names("b"));
        assert_eq!(fs::read(s.path("b/IMG_1.CR3")).unwrap(), b"IMG_1.CR3");
        assert_eq!(fs::metadata(s.path("b/IMG_1.CR3")).unwrap().modified().unwrap(), date);
    }

    #[test]
    fn cancelling_takes_nothing_half() {
        let s = Scratch::new("cancel", &["IMG_1.jpg", "IMG_2.jpg"]);
        let cancel = AtomicBool::new(false);
        let photos = [Photo { photo: s.path("a/IMG_1.jpg"), companion: None }, Photo { photo: s.path("a/IMG_2.jpg"), companion: None }];
        let report = transfer(&photos, &s.path("b"), Kind::Copy, &cancel, |p| cancel.store(p.done == 1, Ordering::SeqCst));
        assert!(report.cancelled);
        assert_eq!(s.names("b"), ["IMG_1.jpg"]);
        assert_eq!(s.names("a").len(), 2);
    }

    #[test]
    fn undo_overwrites_nothing_and_brings_back_a_sidecar_made_meanwhile() {
        let s = Scratch::new("undo", &["IMG_1.jpg", "IMG_2.jpg", "IMG_2.jpg.negs", "IMG_3.jpg", "IMG_4.jpg"]);
        let report = s.run(&[("IMG_1.jpg", None), ("IMG_2.jpg", None), ("IMG_3.jpg", None), ("IMG_4.jpg", None)], Kind::Move);
        fs::write(s.path("a/IMG_1.jpg"), "new").unwrap();
        fs::write(s.path("a/IMG_2.jpg.negs"), "new").unwrap();
        fs::write(s.path("b/IMG_3.jpg.negs"), "rated there").unwrap();
        fs::remove_file(s.path("b/IMG_4.jpg")).unwrap();
        let undone = move_back(&report.arrived, &AtomicBool::new(false), |_| {});
        let skipped: Vec<Skip> = undone.skipped.iter().map(|s| s.1.clone()).collect();
        assert_eq!(skipped, [Skip::AlreadyThere, Skip::AlreadyThere, Skip::Missing]);
        assert_eq!(fs::read(s.path("a/IMG_1.jpg")).unwrap(), b"new");
        assert_eq!(fs::read(s.path("a/IMG_2.jpg.negs")).unwrap(), b"new");
        assert_eq!(fs::read(s.path("a/IMG_3.jpg.negs")).unwrap(), b"rated there");
        assert_eq!(s.names("b"), ["IMG_1.jpg", "IMG_2.jpg", "IMG_2.jpg.negs"]);
    }

    /// Forbids (or allows again) putting files into `folder`, or taking them
    /// out. False where the system lets this user do it all the same (root).
    #[cfg(unix)]
    fn read_only(folder: &Path, on: bool) -> bool {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(folder, fs::Permissions::from_mode(if on { 0o555 } else { 0o755 })).unwrap();
        let probe = folder.join(".probe");
        let refused = fs::File::create(&probe).is_err();
        let _ = fs::remove_file(probe);
        refused == on
    }

    /// Windows ignores a folder's read-only attribute, so an access rule says
    /// it: Everyone (S-1-1-0, whatever the language) may not add files.
    #[cfg(windows)]
    fn read_only(folder: &Path, on: bool) -> bool {
        let mut icacls = std::process::Command::new("icacls");
        icacls.arg(folder);
        if on { icacls.args(["/deny", "*S-1-1-0:(WD,AD)"]) } else { icacls.args(["/remove:d", "*S-1-1-0"]) };
        assert!(icacls.output().unwrap().status.success());
        let probe = folder.join(".probe");
        let refused = fs::File::create(&probe).is_err();
        let _ = fs::remove_file(probe);
        refused == on
    }

    /// Whether `folder` also refuses a file moved into it. Windows can let an
    /// administrator (CI's runners) do that where creating one is refused.
    fn refuses_moves(folder: &Path) -> bool {
        let (outside, probe) = (folder.with_file_name(".outside"), folder.join(".probe"));
        fs::write(&outside, "").unwrap();
        let refused = rename_new(&outside, &probe).is_err();
        let _ = fs::remove_file(if refused { outside } else { probe });
        refused
    }

    #[test]
    fn a_read_only_destination_takes_nothing() {
        let s = Scratch::new("readonly", &["IMG_1.jpg", "IMG_1.jpg.negs"]);
        // A file system without permissions (exFAT) can't be locked.
        for kind in [Kind::Move, Kind::Copy] {
            if !read_only(&s.path("b"), true) {
                read_only(&s.path("b"), false);
                return;
            }
            if kind == Kind::Move && !refuses_moves(&s.path("b")) {
                read_only(&s.path("b"), false);
                continue;
            }
            let report = s.run(&[("IMG_1.jpg", None)], kind);
            read_only(&s.path("b"), false);
            assert!(report.arrived.is_empty() && matches!(report.skipped[..], [(_, Skip::Failed(_))]), "{report:?}");
            assert_eq!(s.names("a").len(), 2);
            assert_eq!(s.names("b").len(), 0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_source_keeps_its_photograph() {
        let s = Scratch::new("readonly-source", &["IMG_1.jpg", "IMG_1.jpg.negs"]);
        if read_only(&s.path("a"), true) {
            let report = s.run(&[("IMG_1.jpg", None)], Kind::Move);
            read_only(&s.path("a"), false);
            assert!(matches!(report.skipped[..], [(_, Skip::Failed(_))]), "{report:?}");
            assert_eq!(s.names("a").len(), 2);
            assert_eq!(s.names("b").len(), 0);
        } else {
            read_only(&s.path("a"), false);
        }
    }

    /// Another program has the photograph open without sharing it, as an
    /// editor or a scanner's software may: its files that had moved come back.
    #[cfg(windows)]
    #[test]
    fn a_file_held_open_leaves_the_photograph_where_it_was() {
        use std::os::windows::fs::OpenOptionsExt;
        let held = |path: PathBuf, share: u32| fs::OpenOptions::new().read(true).share_mode(share).open(path).unwrap();
        // FILE_SHARE_READ: read by others, not renamed. 0: not even read.
        for (kind, share) in [(Kind::Move, 1), (Kind::Copy, 0)] {
            for open in PAIR {
                let s = Scratch::new("held", &PAIR);
                let file = held(s.path("a").join(open), share);
                let report = s.run(&[("IMG_1.CR3", Some("IMG_1.jpg"))], kind);
                drop(file);
                assert_eq!(report.skipped.len(), 1, "{kind:?} {open} {report:?}");
                assert_eq!(report.skipped[0].1, Skip::Failed("another program has it open".into()), "{kind:?} {open}");
                assert_eq!(report.stranded, Vec::<PathBuf>::new());
                assert_eq!(s.names("b"), Vec::<String>::new(), "{kind:?} {open}");
                for file in PAIR {
                    assert_eq!(fs::read(s.path("a").join(file)).unwrap(), file.as_bytes());
                }
            }
        }
        // Undoing a move likewise.
        let s = Scratch::new("held-undo", &PAIR);
        let report = s.run(&[("IMG_1.CR3", Some("IMG_1.jpg"))], Kind::Move);
        let file = held(s.path("b/IMG_1.CR3"), 1);
        let undone = move_back(&report.arrived, &AtomicBool::new(false), |_| {});
        drop(file);
        assert_eq!((undone.arrived.len(), undone.skipped.len()), (0, 1));
        assert_eq!(s.names("b").len(), 4);
        assert_eq!(s.names("a"), Vec::<String>::new());
    }

    /// Linux can hold names that differ only in case; the Mac and Windows,
    /// as they're set up, can't. Either way neither file replaces the other.
    #[test]
    fn names_differing_only_in_case() {
        let s = Scratch::new("case", &["IMG_1.jpg"]);
        let other = s.path("a/img_1.jpg");
        if other.exists() {
            // One name here: taken, however it's written.
            fs::write(s.path("b/img_1.JPG"), "theirs").unwrap();
            let report = s.run(&[("IMG_1.jpg", None)], Kind::Move);
            assert_eq!(report.skipped.len(), 1);
            assert_eq!(fs::read(s.path("b/img_1.JPG")).unwrap(), b"theirs");
        } else {
            fs::write(&other, "other").unwrap();
            let report = s.run(&[("IMG_1.jpg", None), ("img_1.jpg", None)], Kind::Move);
            assert_eq!(report.skipped, []);
            assert_eq!(fs::read(s.path("b/IMG_1.jpg")).unwrap(), b"IMG_1.jpg");
            assert_eq!(fs::read(&s.path("b/img_1.jpg")).unwrap(), b"other");
            // And with one of them there, the other stays put.
            fs::write(s.path("a/Img_1.jpg"), "third").unwrap();
            let report = s.run(&[("Img_1.jpg", None)], Kind::Copy);
            assert_eq!(report.skipped, [(s.path("a/Img_1.jpg"), Skip::AlreadyThere)]);
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn a_rename_that_only_said_it_failed_keeps_the_photograph() {
        let s = Scratch::new("release", &["one"]);
        // Done all the same: the source is gone and `to` is the photograph.
        fs::rename(s.path("a/one"), s.path("b/one")).unwrap();
        release(&s.path("a/one"), &s.path("b/one"));
        assert_eq!(fs::read(s.path("b/one")).unwrap(), b"one");
        // Not done: our empty claim goes.
        fs::write(s.path("a/two"), "two").unwrap();
        fs::write(s.path("b/two"), "").unwrap();
        release(&s.path("a/two"), &s.path("b/two"));
        assert!(!s.path("b/two").exists() && s.path("a/two").exists());
    }

    #[test]
    fn volumes_are_told_apart_or_not_at_all() {
        let s = Scratch::new("volumes", &[]);
        assert_eq!(same_volume(&s.path("a"), &s.path("b")), Some(true));
        assert_eq!(same_volume(&s.path("a"), &s.path("nowhere")), None);
    }
}
