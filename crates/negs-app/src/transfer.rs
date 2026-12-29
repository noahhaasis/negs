//! Import works in groups. A camera JPEG and a RAW take one sequence
//! number, one date and the same collision suffix. Only complete groups
//! enter the catalogue, including when the next group is cancelled.
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use anyhow::{Context, Result, bail, ensure};
use negs_library::{Taken, folder, sidecar::sidecar_path};
use serde::{Deserialize, Serialize};

use crate::imports::{Imports, Signature};
use crate::lightroom::civil_from_days;
use crate::photo_date;
use crate::photo_facts::PhotoFacts;
use crate::platform;
use crate::session::same_file;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    pub copy: bool,
    pub recursive: bool,
    pub destination: Option<PathBuf>,
    pub by_date: bool,
    pub skip_duplicates: bool,
    pub template: String,
    pub templates: Vec<String>,
    pub custom: String,
    pub start: usize,
    pub digits: usize,
    pub extension: Extension,
}

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize)]
pub enum Extension {
    #[default]
    Original,
    Lower,
    Upper,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            copy: false,
            recursive: true,
            destination: None,
            by_date: false,
            skip_duplicates: true,
            template: "{name}".into(),
            templates: vec!["{name}".into(), "{date}-{seq}".into(), "{text}-{seq}".into()],
            custom: "Photo".into(),
            start: 1,
            digits: 4,
            extension: Extension::Original,
        }
    }
}

#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    pub completed: AtomicUsize,
}

/// The day a photograph was taken and its camera, spelled as in the editor's
/// caption.
pub fn info(path: &Path) -> (String, String) {
    let metadata = spektrafilm_io::read_metadata(path);
    let camera = metadata.as_ref().and_then(|m| PhotoFacts::camera(m.make.as_deref(), m.model.as_deref())).unwrap_or_default();
    (taken(path).map(day).unwrap_or_default(), camera)
}

/// When a photograph was taken by its camera's clock, else its file's date.
pub fn taken(path: &Path) -> Option<Taken> {
    photo_date::taken(path).or_else(|| Some(photo_date::local_ms(path.metadata().ok()?.modified().ok()?)))
}

fn day(taken: Taken) -> String {
    let (y, m, d) = civil_from_days(taken.div_euclid(DAY_MS));
    format!("{y:04}-{m:02}-{d:02}")
}

const DAY_MS: i64 = 86_400_000;

/// What a template can say about when the photograph was taken.
const DATE_TOKENS: [&str; 7] = ["{date}", "{YYYY}", "{MM}", "{DD}", "{hh}", "{mm}", "{ss}"];

/// `DATE_TOKENS`' values, or an ellipsis each while the date isn't known.
fn date_values(taken: Option<Taken>) -> [String; 7] {
    let Some(taken) = taken else { return DATE_TOKENS.map(|_| "…".into()) };
    let date = day(taken);
    let seconds = taken.rem_euclid(DAY_MS) / 1000;
    let two = |n: i64| format!("{n:02}");
    let parts = [&date[..date.len() - 6], &date[date.len() - 5..date.len() - 3], &date[date.len() - 2..]].map(str::to_owned);
    let [year, month, day] = parts;
    [date, year, month, day, two(seconds / 3600), two(seconds / 60 % 60), two(seconds % 60)]
}

/// Do not guess when a timestamp or size cannot be read. A photograph that
/// Negs renamed is compared as it was on its card.
pub fn probable_duplicates(saved: &Imports, paths: &BTreeSet<PathBuf>) -> BTreeSet<PathBuf> {
    let names: HashSet<_> = paths.iter().filter_map(|p| p.file_name()).collect();
    let mut seen: HashSet<_> =
        saved.photos.iter().filter(|p| p.file_name().is_some_and(|n| names.contains(n))).filter_map(|p| Signature::of(p)).collect();
    seen.extend(saved.origins.iter().filter(|(p, _)| saved.photos.contains(*p)).map(|(_, origin)| origin.clone()));
    paths.iter().filter(|p| !saved.photos.contains(*p) && Signature::of(p).is_some_and(|s| !seen.insert(s))).cloned().collect()
}

pub type Moves = BTreeMap<PathBuf, PathBuf>;

pub fn groups(paths: &BTreeSet<PathBuf>) -> Vec<Vec<PathBuf>> {
    let mut by_stem = BTreeMap::new();
    for path in paths {
        let key = (path.parent(), path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase());
        by_stem.entry(key).or_insert_with(Vec::new).push(path.clone());
    }
    let mut groups = Vec::new();
    for mut files in by_stem.into_values() {
        if let Some(raw) = files.iter().position(|p| folder::is_raw(p))
            && let Some(jpeg) = files.iter().position(|p| folder::is_camera_picture(p))
        {
            groups.push(vec![files[raw].clone(), files[jpeg].clone()]);
            files.remove(raw.max(jpeg));
            files.remove(raw.min(jpeg));
        }
        groups.extend(files.into_iter().map(|p| vec![p]));
    }
    groups.sort_by(|a, b| {
        a[0].parent().cmp(&b[0].parent()).then_with(|| folder::standard_compare(&crate::model::file_name(&a[0]), &crate::model::file_name(&b[0])))
    });
    groups
}

impl Options {
    /// Keep recently used templates, most recent first.
    pub fn remember_template(&mut self) {
        self.templates.retain(|s| *s != self.template);
        self.templates.insert(0, self.template.clone());
        self.templates.truncate(10);
    }

    /// The extension is always terminal, including in a custom template.
    /// Without `taken`, an ellipsis stands for the date.
    pub fn filename(&self, photo: &Path, taken: Option<Taken>, index: usize, suffix: usize, extension: &Path) -> Result<String> {
        let seq = format!("{:0width$}", self.start.saturating_add(index), width = self.digits.clamp(1, 9));
        let stem = photo.file_stem().and_then(|s| s.to_str()).context("The original name is not valid UTF-8.")?;
        let dates = date_values(taken);
        let fill = |name: &str| {
            let template = self.template.trim_end_matches(".{ext}").replace("{seq}", &seq);
            let template = DATE_TOKENS.iter().zip(&dates).fold(template, |t, (token, value)| t.replace(token, value));
            // The name last: it may have braces of its own.
            template.replace("{text}", self.custom.trim()).replace("{name}", name)
        };
        // The original name is taken as it is. What the user types has to
        // work on every system: the files may go to a PC or a NAS later.
        let (mut base, typed) = (fill(stem), fill(""));
        ensure!(
            !base.trim().is_empty() && !base.starts_with('.') && !typed.contains(['{', '}']),
            "Use a file name with {{name}}, {{seq}}, {{text}}, {{date}}, {{YYYY}}, {{MM}}, {{DD}}, {{hh}}, {{mm}} or {{ss}}."
        );
        ensure!(
            !typed.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']) && !typed.contains(char::is_control),
            "A file name can't contain < > : \" / \\ | ? or *."
        );
        ensure!(base == stem || !reserved(&base), "Windows keeps the name “{base}” for itself. Choose another one.");
        if suffix != 0 {
            base.push_str(&format!("-{suffix}"));
        }
        let ext = extension.extension().and_then(|s| s.to_str()).context("No file extension.")?;
        let ext = match self.extension {
            Extension::Original => ext.to_owned(),
            Extension::Lower => ext.to_lowercase(),
            Extension::Upper => ext.to_uppercase(),
        };
        Ok(format!("{base}.{ext}"))
    }

    fn plan(&self, files: &[PathBuf], index: usize, rename: bool) -> Result<Moves> {
        let photo = &files[0];
        let dated = self.by_date || DATE_TOKENS.iter().any(|t| self.template.contains(t));
        let taken = if dated { Some(taken(photo).with_context(|| format!("No date available for {}", photo.display()))?) } else { None };
        let mut dir = if rename { photo.parent().unwrap().to_owned() } else { self.destination.clone().context("Choose a destination.")? };
        if let Some(taken) = taken.filter(|_| !rename && self.by_date) {
            let date = day(taken);
            dir = dir.join(&date[..4]).join(&date);
        }
        if !rename {
            fs::create_dir_all(&dir)?;
        }
        for suffix in 0..100_000 {
            let mut plan = Moves::new();
            for p in files {
                let to = dir.join(self.filename(photo, taken, index, suffix, p)?);
                if rename && p == &to {
                    continue;
                }
                // Only the case changes: the name is taken by the file itself.
                if rename && same_file(p, &to) {
                    plan.insert(p.clone(), to);
                    continue;
                }
                if occupied(&to)? || occupied(&sidecar_path(&to))? {
                    plan.clear();
                    break;
                }
                plan.insert(p.clone(), to);
            }
            if !plan.is_empty() || (rename && suffix == 0 && files.iter().all(|p| self.filename(photo, taken, index, 0, p).is_ok_and(|n| dir.join(n) == *p))) {
                return Ok(plan);
            }
        }
        bail!("No unused name found for {}", photo.display())
    }
}

/// Windows devices, whatever follows the first dot.
fn reserved(base: &str) -> bool {
    let name = base.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let port = |prefix| name.strip_prefix(prefix).is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']));
    matches!(name.as_str(), "CON" | "PRN" | "AUX" | "NUL") || port("COM") || port("LPT")
}

fn with_sidecars(moves: &Moves) -> Result<Moves> {
    let mut all = moves.clone();
    for (source, target) in moves {
        let sidecar = sidecar_path(source);
        let free = !occupied(&sidecar_path(target))? || same_file(&sidecar, &sidecar_path(target));
        ensure!(free, "A sidecar already exists at {}", target.display());
        if sidecar.try_exists()? {
            all.insert(sidecar, sidecar_path(target));
        }
    }
    Ok(all)
}

fn copy_contents(from: &Path, mut output: File) -> Result<()> {
    let mut input = File::open(from)?;
    let metadata = input.metadata()?;
    let bytes = std::io::copy(&mut input, &mut output)?;
    if let Ok(time) = metadata.modified() {
        let _ = output.set_modified(time);
    }
    output.sync_all()?;
    ensure!(bytes == metadata.len() && bytes == output.metadata()?.len() && bytes == input.metadata()?.len(), "Incomplete copy of {}", from.display());
    Ok(())
}

fn copy_group(moves: &Moves) -> Result<()> {
    let mut created = Vec::new();
    let result = (|| {
        for (from, to) in with_sidecars(moves)? {
            let output = File::create_new(&to)?;
            created.push(to);
            copy_contents(&from, output)?;
        }
        Ok(())
    })();
    if result.is_err() {
        for path in created {
            let _ = fs::remove_file(path);
        }
    }
    result
}

pub fn copy(batch: &Imports, options: &Options, progress: &Progress) -> Result<(Imports, Option<String>)> {
    let mut copied = Imports::default();
    copied.roots.insert(options.destination.clone().context("Choose a destination.")?);
    let mut warning = None;
    for (index, group) in groups(&batch.photos).into_iter().enumerate() {
        if progress.cancel.load(Ordering::Relaxed) {
            warning = Some(format!("Copy stopped. {} files imported.", copied.photos.len()));
            break;
        }
        let result = options.plan(&group, index, false).and_then(|moves| {
            copy_group(&moves)?;
            for (from, to) in &moves {
                if from.file_name() != to.file_name()
                    && let Some(origin) = Signature::of(from)
                {
                    copied.origins.insert(to.clone(), origin);
                }
            }
            copied.photos.extend(moves.into_values());
            Ok(())
        });
        if let Err(error) = result {
            warning = Some(format!("Copy stopped at {}. {error:#}", group[0].display()));
            break;
        }
        progress.completed.store(copied.photos.len(), Ordering::Relaxed);
    }
    if copied.photos.is_empty() {
        bail!("{}", warning.unwrap_or_else(|| "No files copied.".into()));
    }
    Ok((copied, warning))
}

/// A hard link keeps the old path readable until the catalogue is saved.
/// A volume may support only an exclusive move (reverse it on rollback)
/// or only exclusive creation (verify a copy before retiring the original).
/// Windows moves directly so a sharing violation precedes the catalogue write.
#[derive(Default)]
pub struct Rename {
    retained: Moves,
    moved: Vec<(PathBuf, PathBuf)>,
    pub photos: Moves,
}

impl Rename {
    pub fn plan(files: &BTreeSet<PathBuf>, options: &Options) -> Result<Self> {
        let plans = groups(files).into_iter().enumerate().map(|(index, group)| options.plan(&group, index, true));
        Self::prepare(plans, |from, to| fs::hard_link(from, to))
    }

    pub fn undo(moves: Moves) -> Result<Self> {
        Self::prepare([Ok(moves)], |from, to| fs::hard_link(from, to))
    }

    /// Moves `files` into `folder`, under their own names. A name taken there
    /// gets a number, as when copying. Cancelled, everything goes back.
    pub fn into_folder(files: &BTreeSet<PathBuf>, folder: &Path, progress: &Progress) -> Result<Self> {
        let there = |photo: &PathBuf| photo.parent().is_some_and(|dir| same_file(dir, folder));
        let away: BTreeSet<PathBuf> = files.iter().filter(|p| !there(p)).cloned().collect();
        ensure!(!away.is_empty(), "Already in that folder.");
        let options = Options { destination: Some(folder.to_owned()), ..Options::default() };
        let mut done = 0;
        let plans = groups(&away).into_iter().map(|group| {
            ensure!(!progress.cancel.load(Ordering::Relaxed), "Move cancelled. Nothing was moved.");
            progress.completed.store(done, Ordering::Relaxed);
            done += group.len();
            options.plan(&group, 0, false)
        });
        Self::prepare(plans, |from, to| fs::hard_link(from, to))
    }

    fn prepare(plans: impl IntoIterator<Item = Result<Moves>>, link: fn(&Path, &Path) -> std::io::Result<()>) -> Result<Self> {
        let mut rename = Self::default();
        for plan in plans {
            if let Err(error) = plan.and_then(|moves| rename.reserve(moves, link)) {
                return Err(rename.abort(error));
            }
        }
        ensure!(!rename.photos.is_empty(), "The names are already the same.");
        Ok(rename)
    }

    fn reserve(&mut self, moves: Moves, link: fn(&Path, &Path) -> std::io::Result<()>) -> Result<()> {
        let files = with_sidecars(&moves)?;
        // Check the whole pair before moving its first member. A dangling
        // symlink also occupies a name. Never reuse an earlier undo target.
        for (from, to) in &files {
            ensure!(from.symlink_metadata()?.is_file(), "Only regular files can be renamed.");
            ensure!(!self.photos.contains_key(to) && (!occupied(to)? || same_file(from, to)), "The name {} is already taken.", to.display());
        }
        for (from, to) in files {
            if same_file(&from, &to) {
                platform::move_no_replace(&from, &to).with_context(|| format!("Could not rename {} to {}", from.display(), to.display()))?;
                self.moved.push((from, to));
            } else if !cfg!(windows) && link(&from, &to).is_ok() {
                self.retained.insert(from, to);
            } else {
                match platform::rename_exclusive(&from, &to) {
                    Ok(()) => self.moved.push((from, to)),
                    Err(e) if needs_copy(&e) => self.reserve_copy(&from, &to)?,
                    Err(e) => return Err(e).with_context(|| format!("Could not rename {} to {}", from.display(), to.display())),
                }
            }
        }
        self.photos.extend(moves);
        Ok(())
    }

    fn reserve_copy(&mut self, from: &Path, to: &Path) -> Result<()> {
        use std::io::Read;

        // Register only files we created. A short write or full card then
        // rolls back the entire batch without touching an existing name.
        let mut create = File::options();
        create.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
            create.mode(from.metadata()?.mode() & 0o777);
        }
        let output = create.open(to).with_context(|| format!("Could not create {}", to.display()))?;
        self.retained.insert(from.to_owned(), to.to_owned());
        copy_contents(from, output)?;
        let (mut source, mut copy) = (File::open(from)?, File::open(to)?);
        const CHUNK: usize = 64 * 1024;
        let (mut a, mut b) = (vec![0; CHUNK], vec![0; CHUNK]);
        loop {
            let n = source.read(&mut a)?;
            if n == 0 {
                ensure!(copy.read(&mut b)? == 0, "Unexpected data in {}", to.display());
                return Ok(());
            }
            copy.read_exact(&mut b[..n])?;
            ensure!(a[..n] == b[..n], "Could not verify {}", to.display());
        }
    }

    pub fn commit(mut self) -> (Moves, Option<String>) {
        self.moved.clear();
        let mut warnings = Vec::new();
        for (old, _) in std::mem::take(&mut self.retained) {
            if let Err(e) = fs::remove_file(&old) {
                warnings.push(format!("The original name {} was also kept. {e}", old.display()));
            }
        }
        let undo = std::mem::take(&mut self.photos).into_iter().map(|(a, b)| (b, a)).collect();
        (undo, (!warnings.is_empty()).then(|| warnings.join("\n")))
    }

    pub fn abort(&mut self, error: anyhow::Error) -> anyhow::Error {
        let warnings = self.rollback();
        if warnings.is_empty() { error } else { anyhow::anyhow!("{error:#}\n{}", warnings.join("\n")) }
    }

    fn rollback(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        for (_, new) in std::mem::take(&mut self.retained) {
            if let Err(e) = fs::remove_file(&new) {
                warnings.push(format!("The extra name {} was also kept. {e}", new.display()));
            }
        }
        for (old, new) in self.moved.drain(..).rev() {
            let back = if same_file(&new, &old) {
                platform::move_no_replace(&new, &old).map_err(anyhow::Error::from)
            } else {
                platform::rename_exclusive(&new, &old).map_err(anyhow::Error::from)
            };
            if let Err(e) = back {
                warnings.push(format!("Could not restore {}. The file remains at {}. {e}", old.display(), new.display()));
            }
        }
        warnings
    }
}

/// To another volume, or on one like macOS's exFAT, which rejects both hard
/// links and RENAME_EXCL.
#[cfg(unix)]
fn needs_copy(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::Unsupported || matches!(e.raw_os_error(), Some(libc::EXDEV | libc::ENOTSUP | libc::EINVAL | libc::ENOSYS))
}

#[cfg(windows)]
fn needs_copy(e: &platform::MoveError) -> bool {
    matches!(e, platform::MoveError::OtherVolume)
}

impl Drop for Rename {
    fn drop(&mut self) {
        for warning in self.rollback() {
            eprintln!("{warning}");
        }
    }
}

fn occupied(path: &Path) -> std::io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Optional writes affect only new originals. The engine parses a preset
/// once. Merge its look without replacing the crop or the output settings.
#[derive(Default, Clone)]
pub struct Apply {
    pub rating: Option<i64>,
    pub flag: Option<negs_library::Flag>,
    pub preset: Option<PathBuf>,
}

impl Apply {
    pub fn prepare(&self, engine: Option<&crate::engine::EngineClient>, params: serde_json::Value) -> Result<Option<negs_library::EditState>> {
        let Some(path) = self.preset.as_ref() else { return Ok(None) };
        let engine = engine.context("The image engine is unavailable.")?;
        let text = crate::presets::text(&crate::presets::read_file(path)?)?;
        let timeout = crate::engine::timeout_for("preset_import");
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        engine.request(serde_json::json!({"command":"preset_import", "text":text,"params":params}), timeout, move |v| {
            let _ = tx.send(v);
        });
        let (_, result) = rx.recv_timeout(timeout)??;
        let mut edit = negs_library::EditState::empty();
        edit.film = result["film"].as_str().context("Invalid film.")?.to_owned();
        edit.paper = result["paper"].as_str().context("Invalid paper.")?.to_owned();
        edit.params = crate::model::library_map::to_json(&result["params"]);
        Ok(Some(edit))
    }

    pub fn write(&self, library: &mut negs_library::Library, paths: &BTreeSet<PathBuf>, preset: Option<negs_library::EditState>) -> Result<()> {
        use negs_library::{EditGroup, Item};
        if self.rating.is_none() && self.flag.is_none() && preset.is_none() {
            return Ok(());
        }
        let items: Vec<_> = paths.iter().map(Item::photo).filter(|i| library.file(i).is_some()).collect();
        if let Some(rating) = self.rating
            && let Some(error) = library.set_rating(&items, rating).error
        {
            bail!("{error}");
        }
        if let Some(flag) = self.flag
            && let Some(error) = library.set_flag(&items, Some(flag)).error
        {
            bail!("{error}");
        }
        if let Some(edit) = preset {
            let groups = [EditGroup::FilmAndPaper, EditGroup::Prep, EditGroup::Lab].into();
            let out = library.change_each_edit(&items, "Apply Preset", "Preset Applied", |_, target| EditGroup::merge(&groups, &edit, target));
            if let Some(error) = out.error {
                bail!("{error}");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    #[test]
    fn saved_templates_reuse_a_name_once() {
        let mut opts = Options { template: "{date}-{text}-{seq}".into(), ..Default::default() };
        opts.remember_template();
        opts.remember_template();
        let saved: Options = serde_json::from_slice(&serde_json::to_vec(&opts).unwrap()).unwrap();
        assert_eq!(saved.templates[0], saved.template);
        assert_eq!(saved.templates.len(), 4);
    }

    #[test]
    fn tokens_duplicates_and_interrupted_copy() {
        let dir = std::env::temp_dir().join(format!("transfer-date-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("A.jpg");
        let gone = dir.join("B.jpg");
        fs::write(&first, b"original").unwrap();
        let options = Options {
            destination: Some(dir.join("new")),
            template: "{date}-{name}-{seq}.{ext}".into(),
            extension: Extension::Upper,
            by_date: true,
            ..Default::default()
        };
        assert_eq!(options.filename(&first, at("2024:09:17 14:03:22"), 2, 0, &first).unwrap(), "2024-09-17-A-0003.JPG");
        let invalid = Options { template: "../{name}".into(), ..Default::default() };
        assert!(invalid.filename(&first, None, 0, 0, &first).is_err());
        let files = Imports { photos: [first.clone(), gone].into(), ..Default::default() };
        let progress = Progress::default();
        let (complete, warning) = copy(&files, &options, &progress).unwrap();
        assert!(warning.is_some());
        let date = info(&first).0;
        let target = dir.join("new").join(&date[..4]).join(&date).join(format!("{date}-A-0001.JPG"));
        assert_eq!(complete.photos, [target.clone()].into());
        assert_eq!(progress.completed.load(Ordering::Relaxed), 1);
        assert_eq!(fs::read(&target).unwrap(), b"original");
        let duplicate = target.with_file_name("A.jpg");
        copy_contents(&first, File::create_new(&duplicate).unwrap()).unwrap();
        assert!(probable_duplicates(&files, &[duplicate.clone()].into()).contains(&duplicate));
        fs::remove_dir_all(dir).unwrap();
    }

    fn at(exif: &str) -> Option<Taken> {
        Some(photo_date::parse(exif).unwrap())
    }

    #[test]
    fn a_name_can_have_any_part_of_the_date() {
        let photo = Path::new("R0001.DNG");
        let name = |template: &str, taken| Options { template: template.into(), ..Default::default() }.filename(photo, taken, 0, 0, photo);
        // MM is the month and mm the minutes.
        assert_eq!(name("{YYYY}{MM}{DD}_{hh}{mm}{ss}-{name}", at("2024:09:07 04:03:02")).unwrap(), "20240907_040302-R0001.DNG");
        assert_eq!(name("{date}--{hh}-{mm}-{ss}", at("2023:12:31 23:59:58")).unwrap(), "2023-12-31--23-59-58.DNG");
        assert_eq!(name("{DD}.{MM}.{YYYY}", at("1969:12:31 23:00:00")).unwrap(), "31.12.1969.DNG");
        // The import window's example, before the file was read.
        assert_eq!(name("{YYYY}-{seq}", None).unwrap(), "…-0001.DNG");
        assert!(name("{yyyy}", at("2024:09:07 04:03:02")).is_err());
    }

    #[test]
    fn a_name_has_to_work_on_every_system() {
        let photo = Path::new("Is it?.jpg");
        let name = |template: &str, custom: &str| {
            Options { template: template.into(), custom: custom.into(), ..Default::default() }.filename(photo, at("2024:09:17 14:03:22"), 0, 0, photo)
        };
        // An original keeps the name it has.
        assert_eq!(name("{name}", "").unwrap(), "Is it?.jpg");
        assert_eq!(name("{text}-{seq}", "Été 2024").unwrap(), "Été 2024-0001.jpg");
        let braces = Options { template: "{name}-{text}".into(), custom: "a".into(), ..Default::default() };
        assert_eq!(braces.filename(Path::new("{text}.jpg"), None, 0, 0, photo).unwrap(), "{text}-a.jpg");
        for custom in ["Paris: day", "a/b", "a\\b", "why?", "<b>", "a|b", "\"a\"", "a*", "a\tb", "nul", "COM1", "Con.day", "lpt9 "] {
            assert!(name("{text}", custom).is_err(), "{custom:?}");
        }
        for custom in ["COM10", "COM0", "Console", "nulle"] {
            assert!(name("{text}", custom).is_ok(), "{custom:?}");
        }
    }

    #[test]
    fn a_card_is_recognised_after_its_copies_were_renamed() {
        use crate::imports::Change;
        let dir = std::env::temp_dir().join(format!("negs-again-{}", std::process::id()));
        let card = dir.join("card");
        fs::create_dir_all(&card).unwrap();
        // A burst: one size and one time, as uncompressed RAWs have.
        let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        for name in ["1.jpg", "2.jpg", "3.jpg"] {
            fs::write(card.join(name), b"same size").unwrap();
            File::options().write(true).open(card.join(name)).unwrap().set_modified(time).unwrap();
        }
        let options = Options { destination: Some(dir.join("new")), template: "{text}-{seq}".into(), ..Default::default() };
        let two = Imports { photos: [card.join("1.jpg"), card.join("2.jpg")].into(), ..Default::default() };
        let (copied, _) = copy(&two, &options, &Progress::default()).unwrap();
        let mut library = Imports::default();
        library.change(Change::Add(copied)).unwrap();
        let all: BTreeSet<_> = ["1.jpg", "2.jpg", "3.jpg"].map(|n| card.join(n)).into();
        assert_eq!(probable_duplicates(&library, &all), two.photos);

        // Renamed again in the Library, and after a restart.
        let first = library.photos.first().unwrap().clone();
        let again = first.with_file_name("Best.jpg");
        fs::rename(&first, &again).unwrap();
        library.change(Change::Relink([(first, again.clone())].into())).unwrap();
        let mut library: Imports = serde_json::from_slice(&serde_json::to_vec(&library).unwrap()).unwrap();
        assert_eq!(probable_duplicates(&library, &all), two.photos);

        // Removed from the Library, it can be imported again.
        library.change(Change::Remove([again].into())).unwrap();
        assert_eq!(probable_duplicates(&library, &all), [card.join("2.jpg")].into());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changing_only_the_case_keeps_the_name() {
        let dir = std::env::temp_dir().join(format!("negs-case-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("a.jpg");
        fs::write(&photo, b"image").unwrap();
        fs::write(sidecar_path(&photo), b"edits").unwrap();
        let names = || {
            let mut names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            // macOS keeps its own files beside these on a card.
            names.retain(|n: &String| !n.starts_with("._"));
            names.sort();
            names
        };
        let options = Options { extension: Extension::Upper, ..Default::default() };
        let plan = || Rename::plan(&[photo.clone()].into(), &options).unwrap();
        drop(plan());
        assert_eq!(names(), ["a.jpg", "a.jpg.negs"]);
        let (undo, warning) = plan().commit();
        assert!(warning.is_none());
        assert_eq!(names(), ["a.JPG", "a.JPG.negs"]);
        Rename::undo(undo).unwrap().commit();
        assert_eq!(names(), ["a.jpg", "a.jpg.negs"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn exclusive_copy_rollback_removes_only_its_own_new_files() {
        let dir = std::env::temp_dir().join(format!("negs-card-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let original = dir.join("A.jpg");
        let target = dir.join("B.jpg");
        let occupied = dir.join("C.jpg");
        fs::write(&original, vec![17; 100_003]).unwrap();
        fs::write(&occupied, b"other").unwrap();
        let mut rename = Rename::default();
        rename.reserve_copy(&original, &target).unwrap();
        assert_eq!(fs::read(&original).unwrap(), fs::read(&target).unwrap());
        assert!(rename.reserve_copy(&original, &occupied).is_err());
        drop(rename);
        assert!(!target.exists() && original.exists());
        assert_eq!(fs::read(&occupied).unwrap(), b"other");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rename_without_links_preserves_pairs_and_rolls_back_without_replacing_files() {
        fn no_links(_: &Path, _: &Path) -> std::io::Result<()> {
            Err(std::io::ErrorKind::Unsupported.into())
        }

        let dir = std::env::temp_dir().join(format!("negs-no-links-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let raw = dir.join("A.dng");
        let jpg = dir.join("A.jpg");
        let new = dir.join("B.dng");
        let preview = dir.join("B.jpg");
        let moves = Moves::from([(raw.clone(), new.clone()), (jpg.clone(), preview.clone())]);
        for (path, bytes) in [(&raw, b"raw"), (&jpg, b"jpg")] {
            fs::write(path, bytes).unwrap();
            fs::write(sidecar_path(path), b"edits").unwrap();
        }
        let stage = || Rename::prepare([Ok(moves.clone())], no_links).unwrap();
        let mut staged = stage();
        assert!(new.exists() && preview.exists());
        assert_eq!(fs::read(sidecar_path(&preview)).unwrap(), b"edits");
        let error = staged.abort(anyhow::anyhow!("Catalogue write failed"));
        assert_eq!(error.to_string(), "Catalogue write failed");
        assert!(raw.exists() && jpg.exists() && !new.exists() && !preview.exists());

        let (undo, warning) = stage().commit();
        assert!(warning.is_none());
        assert!(!raw.exists() && !jpg.exists());
        fs::write(&raw, b"other").unwrap();
        assert!(Rename::prepare([Ok(undo.clone())], no_links).is_err());
        assert_eq!(fs::read(&raw).unwrap(), b"other");
        assert_eq!(fs::read(&new).unwrap(), b"raw");
        fs::remove_file(&raw).unwrap();
        Rename::prepare([Ok(undo)], no_links).unwrap().commit();
        assert_eq!(fs::read(&jpg).unwrap(), b"jpg");
        assert_eq!(fs::read(sidecar_path(&raw)).unwrap(), b"edits");

        // Simulate another process taking the destination after preflight.
        fs::write(&new, b"taken").unwrap();
        assert!(platform::rename_exclusive(&raw, &new).is_err());
        assert_eq!(fs::read(&new).unwrap(), b"taken");
        assert_eq!(fs::read(&raw).unwrap(), b"raw");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn only_a_volume_that_cannot_move_a_file_copies_it() {
        let needs = |code| needs_copy(&std::io::Error::from_raw_os_error(code));
        assert!(needs(libc::EXDEV) && needs(libc::ENOTSUP));
        assert!(!needs(libc::EEXIST) && !needs(libc::EACCES) && !needs(libc::ENOSPC));
    }

    /// `NEGS_TEST_VOLUME=<a folder on another volume>` tries that one too.
    #[test]
    fn photographs_move_between_folders_with_what_belongs_to_them() {
        let dir = std::env::temp_dir().join(format!("negs-move-{}", std::process::id()));
        let elsewhere = std::env::var_os("NEGS_TEST_VOLUME").map(|v| PathBuf::from(v).join(format!("negs-move-{}", std::process::id())));
        for target in [Some(dir.join("to")), elsewhere].into_iter().flatten() {
            let from = dir.join("from");
            fs::create_dir_all(&from).unwrap();
            fs::create_dir_all(&target).unwrap();
            let names = ["A.dng", "A.jpg", "B.jpg"];
            for name in names {
                fs::write(from.join(name), name).unwrap();
            }
            fs::write(sidecar_path(&from.join("A.dng")), b"edits").unwrap();
            fs::write(target.join("A.jpg"), b"another").unwrap();
            fs::write(target.join("C.jpg"), b"C").unwrap();
            let files: BTreeSet<PathBuf> = names.iter().map(|n| from.join(n)).chain([target.join("C.jpg")]).collect();
            let modified = from.join("A.dng").metadata().unwrap().modified().unwrap();

            let progress = Progress::default();
            progress.cancel.store(true, Ordering::Relaxed);
            assert!(Rename::into_folder(&files, &target, &progress).is_err());
            drop(Rename::into_folder(&files, &target, &Progress::default()).unwrap());
            assert!(names.iter().all(|n| from.join(n).exists()) && !target.join("B.jpg").exists(), "all or nothing");

            let (undo, warning) = Rename::into_folder(&files, &target, &Progress::default()).unwrap().commit();
            assert!(warning.is_none(), "{warning:?}");
            // The pair keeps one name, and the one already there stays.
            assert_eq!(undo.keys().cloned().collect::<Vec<_>>(), ["A-1.dng", "A-1.jpg", "B.jpg"].map(|n| target.join(n)));
            assert_eq!(fs::read(sidecar_path(&target.join("A-1.dng"))).unwrap(), b"edits");
            assert_eq!(fs::read(target.join("A.jpg")).unwrap(), b"another");
            let kept = target.join("A-1.dng").metadata().unwrap().modified().unwrap();
            assert!(kept.duration_since(modified).unwrap_or_else(|e| e.duration()).as_secs() < 3, "FAT counts in twos");
            assert_eq!(fs::read_dir(&from).unwrap().count(), 0);
            assert!(Rename::into_folder(&undo.keys().cloned().collect(), &target, &Progress::default()).is_err(), "there already");

            Rename::undo(undo).unwrap().commit();
            assert!(names.iter().all(|n| fs::read(from.join(n)).unwrap() == n.as_bytes()));
            assert_eq!(fs::read(sidecar_path(&from.join("A.dng"))).unwrap(), b"edits");
            fs::remove_dir_all(&target).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn copy_and_rename_keep_pairs_sidecars_and_existing_files() {
        let dir = std::env::temp_dir().join(format!("transfer-{}", std::process::id()));
        let dst = dir.join("copy");
        fs::create_dir_all(&dst).unwrap();
        let raw = dir.join("ABC.DNG");
        let jpeg = dir.join("abc.JPG");
        for p in [&raw, &jpeg] {
            fs::write(p, b"image").unwrap();
        }
        let side = sidecar_path(&raw);
        fs::write(&side, b"edits").unwrap();
        let conflict = dst.join("Day-007.dng");
        fs::write(&conflict, b"existing").unwrap();
        let batch = Imports { photos: [raw.clone(), jpeg.clone()].into(), ..Default::default() };
        let options = Options {
            destination: Some(dst.clone()),
            template: "{text}-{seq}".into(),
            custom: "Day".into(),
            start: 7,
            digits: 3,
            extension: Extension::Lower,
            ..Default::default()
        };
        let (copied, msg) = copy(&batch, &options, &Progress::default()).unwrap();
        assert!(msg.is_none());
        assert!(copied.photos.contains(&dst.join("Day-007-1.jpg")));
        assert_eq!(fs::read(sidecar_path(&dst.join("Day-007-1.dng"))).unwrap(), b"edits");
        assert_eq!(fs::read(conflict).unwrap(), b"existing");
        let rename = Rename::plan(&batch.photos, &options).unwrap();
        let (undo, warning) = rename.commit();
        assert!(warning.is_none() && !raw.exists() && !side.exists());
        Rename::undo(undo).unwrap().commit();
        assert_eq!(fs::read(&side).unwrap(), b"edits");
        assert!(jpeg.exists());
        drop(Rename::plan(&batch.photos, &options).unwrap());
        assert!(raw.exists() && !dir.join("Day-007.dng").exists());
        let stopped = Progress::default();
        stopped.cancel.store(true, Ordering::Relaxed);
        assert!(copy(&batch, &options, &stopped).is_err());
        assert!(options.filename(&raw, at("2024:01:01 00:00:00"), 0, 0, &raw).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }
}
