//! The desktop Library remembers references only. Keep membership separate
//! from the session (last open photo) and from the originals' .negs files.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fs, io};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::session;

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Imports {
    pub roots: BTreeSet<PathBuf>,
    pub photos: BTreeSet<PathBuf>,
    #[serde(default)]
    pub last: BTreeSet<PathBuf>,
    /// What a photograph was before Negs renamed it, by its path now. The
    /// card it came from is then recognised when it's put back in.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub origins: BTreeMap<PathBuf, Signature>,
}

/// Enough to tell a photograph again on its card. The name counts: frames of
/// a burst can share their size and their time.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Signature {
    name: String,
    size: u64,
    modified_ms: u64,
}

impl Signature {
    pub fn of(path: &Path) -> Option<Self> {
        let meta = path.metadata().ok()?;
        let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(Self { name: path.file_name()?.to_string_lossy().into_owned(), size: meta.len(), modified_ms: modified.as_millis() as u64 })
    }
}

#[derive(Default)]
pub enum Change {
    #[default]
    Read,
    Add(Imports),
    Remove(BTreeSet<PathBuf>),
    Relink(BTreeMap<PathBuf, PathBuf>),
    /// A drive or folder that came back under another path.
    Relocate { old: PathBuf, new: PathBuf },
}

impl Imports {
    /// Gives what the user should be told about the change, if anything.
    pub fn change(&mut self, change: Change) -> Result<Option<String>> {
        let mut note = None;
        match change {
            Change::Read => return Ok(None),
            Change::Add(mut batch) => {
                batch.respell(self);
                self.origins.extend(batch.origins);
                self.last = batch.photos.difference(&self.photos).cloned().collect();
                self.photos.extend(batch.photos);
                self.roots.extend(batch.roots);
            }
            Change::Remove(paths) => {
                self.photos.retain(|p| !paths.contains(p));
                self.last.retain(|p| !paths.contains(p));
            }
            Change::Relink(paths) => {
                for (old, new) in paths {
                    if !self.photos.contains(&old) || self.photos.contains(&new) || !new.is_file() || !negs_library::folder::is_photo(&new) {
                        bail!("“{}” is missing, or already in the Library.", new.display());
                    }
                    self.photos.remove(&old);
                    self.photos.insert(new.clone());
                    let origin = self.origins.remove(&old).or_else(|| {
                        let name = old.file_name()?.to_string_lossy().into_owned();
                        Some(Signature { name, ..Signature::of(&new)? })
                    });
                    if let Some(origin) = origin.filter(|o| new.file_name().is_some_and(|n| n.to_string_lossy() != o.name)) {
                        self.origins.insert(new.clone(), origin);
                    }
                    self.roots.insert(new.parent().unwrap().to_owned());
                    if self.last.remove(&old) {
                        self.last.insert(new);
                    }
                }
            }
            Change::Relocate { old, new } => note = Some(self.relocate(&old, &new)?),
        }
        self.origins.retain(|p, _| self.photos.contains(p));
        self.roots.retain(|root| self.photos.range(root.clone()..).next().is_some_and(|p| p.starts_with(root)));
        Ok(note)
    }

    /// Match the missing photographs under `old` by their relative path in
    /// `new`. Ratings and edits are in the sidecars that moved with them.
    /// Those not found keep their old path, to locate somewhere else.
    fn relocate(&mut self, old: &Path, new: &Path) -> Result<String> {
        let moved = |path: &Path| match path.strip_prefix(old) {
            Ok(rest) if !rest.as_os_str().is_empty() => new.join(rest),
            _ => new.to_owned(),
        };
        let lost: Vec<_> = self.photos.range(old.to_owned()..).take_while(|p| p.starts_with(old)).filter(|p| !p.is_file()).cloned().collect();
        let mut found = 0;
        for was in &lost {
            let now = moved(was);
            if !now.is_file() {
                continue;
            }
            found += 1;
            self.photos.remove(was);
            if self.last.remove(was) {
                self.last.insert(now.clone());
            }
            if let Some(origin) = self.origins.remove(was) {
                self.origins.insert(now.clone(), origin);
            }
            // It may have been imported again from its new place meanwhile.
            self.photos.insert(now);
        }
        if found == 0 {
            let name = |p: &Path| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned();
            bail!("None of the missing photographs are in “{}”. Choose the folder that takes the place of “{}”.", name(new), name(old));
        }
        // Keep the tree as it was. The caller drops the roots left empty.
        let roots: Vec<_> = self.roots.iter().filter(|r| r.starts_with(old)).map(|r| moved(r)).collect();
        self.roots.extend(roots);
        self.roots.insert(new.to_owned());
        let located = if found == 1 { "1 photograph located.".to_owned() } else { format!("{found} photographs located.") };
        Ok(match lost.len() - found {
            0 => located,
            1 => format!("{located} 1 is still missing."),
            left => format!("{located} {left} are still missing."),
        })
    }

    /// Spell paths as `saved` does. "c:\photos" is "C:\Photos" on Windows
    /// and on most Mac volumes, and must not be imported twice or get a second
    /// row in the tree. The file system decides, so on Linux they stay apart.
    pub fn respell(&mut self, saved: &Imports) {
        let fold = |p: &Path| p.to_string_lossy().to_lowercase();
        let mut known = BTreeMap::<String, &Path>::new();
        for path in saved.roots.iter().map(PathBuf::as_path).chain(saved.photos.iter().filter_map(|p| p.parent())) {
            for dir in path.ancestors() {
                if known.insert(fold(dir), dir).is_some() {
                    break;
                }
            }
        }
        let respell_dir = |dir: &Path| {
            for up in dir.ancestors() {
                if let Some(&spelled) = known.get(&fold(up))
                    && session::same_file(up, spelled)
                {
                    let rest = dir.strip_prefix(up).unwrap();
                    return if rest.as_os_str().is_empty() { spelled.to_owned() } else { spelled.join(rest) };
                }
            }
            dir.to_owned()
        };
        let photos: BTreeMap<_, _> = saved.photos.iter().map(|p| (fold(p), p)).collect();
        let mut dirs = BTreeMap::<PathBuf, PathBuf>::new();
        let mut respell = |path: PathBuf| {
            let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return path };
            let path = dirs.entry(dir.to_owned()).or_insert_with(|| respell_dir(dir)).join(name);
            match photos.get(&fold(&path)) {
                Some(&spelled) if session::same_file(&path, spelled) => spelled.clone(),
                _ => path,
            }
        };
        self.photos = std::mem::take(&mut self.photos).into_iter().map(&mut respell).collect();
        self.origins = std::mem::take(&mut self.origins).into_iter().map(|(p, o)| (respell(p), o)).collect();
        self.roots = self.roots.iter().map(|r| respell_dir(r)).collect();
    }

    /// Called after a move to the bin or its inverse. Keep the root for Undo.
    pub fn trashed(removed: &[PathBuf], restored: &[PathBuf], last_removed: &mut BTreeSet<PathBuf>) -> Result<()> {
        let file = Self::path();
        let mut library = Self::load(&file)?;
        for path in removed {
            library.photos.remove(path);
            if library.last.remove(path) {
                last_removed.insert(path.clone());
            }
        }
        for path in restored {
            library.photos.insert(path.clone());
            if last_removed.remove(path) {
                library.last.insert(path.clone());
            }
        }
        library.save(&file)
    }

    /// Called after files moved, each given as its old and new path: those in
    /// the Library stay in it. Nothing is written when none are.
    pub fn moved<'a>(files: impl IntoIterator<Item = &'a (PathBuf, PathBuf)>) -> Result<()> {
        let file = Self::path();
        let mut library = Self::load(&file)?;
        let paths: BTreeMap<_, _> = files.into_iter().filter(|(old, new)| library.photos.contains(old) && !library.photos.contains(new)).cloned().collect();
        if paths.is_empty() {
            return Ok(());
        }
        library.change(Change::Relink(paths))?;
        library.save(&file)
    }

    pub fn missing(lib: &negs_library::Library) -> Vec<PathBuf> {
        let Some(paths) = lib.imports() else { return vec![] };
        let companions: BTreeSet<_> = lib.files().iter().filter_map(|f| lib.companion(&f.path)).collect();
        paths.iter().filter(|p| lib.file(&negs_library::Item::photo(*p)).is_none() && !companions.contains(p.as_path())).cloned().collect()
    }
}

/// One row of the folder tree, including parents with no photos of their own.
#[derive(Debug)]
pub struct Folder {
    pub path: PathBuf,
    pub depth: usize,
    /// Available originals, here and below.
    pub count: usize,
    pub missing: usize,
}

impl Folder {
    /// Nothing in it can be read: its drive is disconnected, or it moved.
    pub fn offline(&self) -> bool {
        self.count == 0 && self.missing > 0
    }
}

impl Imports {
    pub fn path() -> PathBuf {
        session::settings_dir().join("imports.json")
    }

    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(data) => serde_json::from_slice(&data).context("Could not read the photo library"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        session::write_atomic(path, &serde_json::to_vec(self)?)
    }

    /// Scan on a worker. Never follow directory links, including loops back
    /// into a parent. An unreadable subtree needn't hide the accessible ones.
    /// Counts what couldn't be read, and files picked by hand that aren't
    /// photographs. Videos or notes in a folder are nothing to report.
    pub fn add(&mut self, paths: Vec<PathBuf>, recursive: bool) -> Result<usize> {
        let mut skipped = 0;
        let mut found = false;
        for path in paths {
            // Hidden files are left out, picked or found in a folder.
            if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
                continue;
            }
            if path.is_dir() {
                let mut pending = vec![path.clone()];
                let mut any = false;
                while let Some(dir) = pending.pop() {
                    let Ok(entries) = fs::read_dir(dir) else {
                        skipped += 1;
                        continue;
                    };
                    for entry in entries {
                        let Ok(entry) = entry else {
                            skipped += 1;
                            continue;
                        };
                        if negs_library::folder::is_system(&entry) {
                            continue;
                        }
                        let Ok(kind) = entry.file_type() else {
                            skipped += 1;
                            continue;
                        };
                        if recursive && kind.is_dir() {
                            pending.push(entry.path());
                        } else if kind.is_file() && negs_library::folder::is_photo(&entry.path()) {
                            self.photos.insert(entry.path());
                            any = true;
                        }
                    }
                }
                if any {
                    self.roots.insert(path);
                    found = true;
                }
            } else if negs_library::folder::is_photo(&path) && path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                if let Some(parent) = path.parent() {
                    self.roots.insert(parent.to_owned());
                    self.photos.insert(path);
                    found = true;
                }
            } else if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("negs")) {
                skipped += 1;
            }
        }
        if !found {
            bail!("No photographs to import. Choose accessible RAW, JPEG, TIFF or PNG files, or include subfolders.");
        }
        Ok(skipped)
    }
}

/// Count available originals after RAW + JPEG pairing, and the missing ones
/// apart, so a disconnected folder keeps its row. Overlapping imports share
/// the highest selected root; unrelated roots stay separate.
pub fn folders(roots: &BTreeSet<PathBuf>, files: &[negs_library::PhotoFile], missing: &[PathBuf]) -> Vec<Folder> {
    let mut counts = BTreeMap::<&Path, (usize, usize)>::new();
    for dir in files.iter().filter_map(|f| f.path.parent()) {
        counts.entry(dir).or_default().0 += 1;
    }
    for dir in missing.iter().filter_map(|p| p.parent()) {
        counts.entry(dir).or_default().1 += 1;
    }
    let mut rows = BTreeMap::new();
    for (dir, (count, missing)) in counts {
        let root = dir.ancestors().filter(|p| roots.contains(*p)).last().unwrap_or(dir);
        for path in dir.ancestors() {
            let row = rows.entry(path).or_insert_with(|| Folder {
                path: path.to_owned(),
                depth: path.components().count() - root.components().count(),
                count: 0,
                missing: 0,
            });
            row.count += count;
            row.missing += missing;
            if path == root {
                break;
            }
        }
    }
    rows.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use negs_library::PhotoFile;

    #[test]
    fn removal_keeps_files_and_limits_last_import() {
        let dir = std::env::temp_dir().join(format!("negs-remove-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("one.jpg");
        fs::write(&path, b"original").unwrap();
        let mut batch = Imports::default();
        batch.add(vec![path.clone()], false).unwrap();
        let mut library = Imports::default();
        library.change(Change::Add(batch)).unwrap();
        assert!(library.last.contains(&path));
        let replacement = dir.join("found.jpg");
        fs::rename(&path, &replacement).unwrap();
        library.change(Change::Relink([(path, replacement.clone())].into())).unwrap();
        assert!(library.last.contains(&replacement));
        library.change(Change::Remove([replacement.clone()].into())).unwrap();
        assert!(library.last.is_empty() && library.roots.is_empty() && library.photos.is_empty());
        assert_eq!(fs::read(replacement).unwrap(), b"original");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_a_file_picked_by_hand_is_reported_as_unsupported() {
        let dir = std::env::temp_dir().join(format!("negs-skip-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let paths = ["one.jpg", "one.jpg.negs", ".hidden.jpg", ".hidden.txt", "notes.txt"].map(|name| dir.join(name));
        for path in &paths {
            fs::write(path, b"x").unwrap();
        }
        let mut direct = Imports::default();
        let mut folder = Imports::default();
        assert_eq!(direct.add(paths.to_vec(), false).unwrap(), 1);
        assert_eq!(folder.add(vec![dir.clone()], false).unwrap(), 0);
        assert_eq!(direct.photos, folder.photos);
        assert_eq!(direct.photos.len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn another_spelling_of_a_folder_is_the_same_folder() {
        let tmp = std::env::temp_dir().join(format!("negs-spelling-{}", std::process::id()));
        let (real, other) = (tmp.join("Photos"), tmp.join("photos"));
        fs::create_dir_all(real.join("Day")).unwrap();
        fs::write(real.join("Day/a.jpg"), b"x").unwrap();
        let one_folder = other.exists();
        if !one_folder {
            // A case-sensitive volume: two folders, two photographs.
            fs::create_dir_all(other.join("Day")).unwrap();
        }
        let mut library = Imports::default();
        let mut batch = Imports::default();
        batch.add(vec![real.clone()], true).unwrap();
        library.change(Change::Add(batch)).unwrap();
        for name in ["a.jpg", "b.jpg"] {
            fs::write(other.join("Day").join(name), b"x").unwrap();
        }
        let mut batch = Imports::default();
        batch.add(vec![other.clone()], true).unwrap();
        library.change(Change::Add(batch)).unwrap();
        if one_folder {
            assert_eq!(library.roots, [real.clone()].into());
            assert_eq!(library.photos, ["a.jpg", "b.jpg"].map(|n| real.join("Day").join(n)).into());
            assert_eq!(library.last, [real.join("Day/b.jpg")].into());
        } else {
            assert_eq!((library.roots.len(), library.photos.len()), (2, 3));
        }
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn a_moved_folder_is_located_with_its_subfolders() {
        let tmp = std::env::temp_dir().join(format!("negs-relocate-{}", std::process::id()));
        let (old, new) = (tmp.join("E/Roll"), tmp.join("F/Roll"));
        fs::create_dir_all(old.join("day")).unwrap();
        for name in ["a.jpg", "day/a.jpg", "day/gone.jpg"] {
            fs::write(old.join(name), b"x").unwrap();
        }
        let beside = tmp.join("Roll 2.jpg");
        fs::write(&beside, b"x").unwrap();
        let mut batch = Imports::default();
        batch.add(vec![old.clone(), beside.clone()], true).unwrap();
        let mut library = Imports::default();
        library.change(Change::Add(batch)).unwrap();

        // The drive has another letter, and one photograph was deleted.
        fs::create_dir_all(tmp.join("F")).unwrap();
        fs::rename(&old, &new).unwrap();
        fs::remove_file(new.join("day/gone.jpg")).unwrap();
        let lost: Vec<_> = library.photos.iter().filter(|p| !p.exists()).cloned().collect();
        let files = [PhotoFile::new(beside.clone(), None)];
        let rows = folders(&library.roots, &files, &lost);
        let row = rows.iter().find(|r| r.path == old).unwrap();
        assert!(row.offline());
        assert_eq!(row.missing, 3);

        // The wrong folder changes nothing.
        let before = library.clone();
        assert!(library.change(Change::Relocate { old: old.clone(), new: tmp.join("E") }).is_err());
        assert!(library == before);

        let note = library.change(Change::Relocate { old: old.clone(), new: new.clone() }).unwrap().unwrap();
        assert_eq!(note, "2 photographs located. 1 is still missing.");
        let gone = old.join("day/gone.jpg");
        let expected: BTreeSet<_> = [new.join("a.jpg"), new.join("day/a.jpg"), gone.clone(), beside].into();
        assert!(library.photos == expected && library.last == expected);
        assert!(library.roots.contains(&new) && library.roots.contains(&old));

        // Once nothing is left at the old path, its row goes too.
        library.change(Change::Remove([gone].into())).unwrap();
        assert!(!library.roots.contains(&old));
        assert!(library.change(Change::Relocate { old, new }).is_err());
        fs::remove_dir_all(tmp).unwrap();
    }

    #[test]
    fn importing_is_additive_selective_and_survives_a_restart() {
        let tmp = std::env::temp_dir().join(format!("negs-import-{}", std::process::id()));
        let root = tmp.join("Weekend");
        let child = root.join("Day 1/Evening");
        fs::create_dir_all(&child).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::create_dir_all(root.join("System Volume Information")).unwrap();
        for name in ["a.jpg", "b.png", "notes.txt", ".hidden/a.jpg", "System Volume Information/a.jpg", "Day 1/Evening/a.jpg"] {
            fs::write(root.join(name), b"x").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, child.join("loop")).unwrap();
        let mut imports = Imports::default();
        imports.add(vec![root.join("a.jpg"), child.join("a.jpg")], false).unwrap();
        assert!(!imports.photos.contains(&root.join("b.png")));
        let mut shallow = Imports::default();
        shallow.add(vec![root.clone()], false).unwrap();
        assert_eq!(shallow.photos.len(), 2);
        imports.add(vec![root.clone()], true).unwrap();
        let path = tmp.join("imports.json");
        imports.save(&path).unwrap();
        let restored = Imports::load(&path).unwrap();
        assert_eq!(restored.photos.len(), 3);
        let files: Vec<_> = restored.photos.iter().map(|p| PhotoFile::new(p.clone(), None)).collect();
        let rows = folders(&restored.roots, &files, &[]);
        assert_eq!(rows.iter().map(|r| (r.depth, r.count)).collect::<Vec<_>>(), [(0, 3), (1, 1), (2, 1)]);
        assert_eq!(rows[2].path, child);
        fs::remove_dir_all(tmp).unwrap();
    }
}
