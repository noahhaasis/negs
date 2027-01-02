//! One lossless startup frame. A serial worker orders saves and invalidations;
//! a single atomic file contains its identity, geometry and exact RGBA pixels.
//!
//! Only the next launch reads it, so a saved frame waits in memory and is
//! written once, by [`RenderedPreviewCache::flush`] as Negs quits. Writing
//! every settled develop wore the SSD: 98 MB each at 24 MP.
//! After a crash the next launch develops the photograph instead.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::engine::EnginePaths;
use crate::state::EditState;

const MAX_PIXELS: usize = 8192 * 8192 * 4;

#[derive(Serialize, Deserialize)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub photo_width: f64,
    pub photo_height: f64,
    /// For Image Size readouts: the decoded source and the uncapped working
    /// frame. Required, so records from before them never restore.
    pub source_width: f64,
    pub source_height: f64,
    pub working_width: f64,
    pub working_height: f64,
    pub raw: bool,
    /// The helper's `display_color_space`; records from before it are sRGB.
    #[serde(default)]
    pub display_space: String,
    /// Shows the Lens corrections switch before the first render.
    pub lens_correction_supported: bool,
    /// The lens they are for, when they come from the lens database.
    #[serde(default)]
    pub lens_correction_lens: Option<String>,
    /// Which of them come in the amounts set.
    #[serde(default)]
    pub lens_correction_parts: (bool, bool),
    /// Shared with the model's `KeptDevelop`, so waiting costs no memory.
    #[serde(skip)]
    pub pixels: Arc<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    key: String,
    frame: Frame,
    checksum: u64,
}

/// The file, and what it doesn't hold yet.
struct Disk {
    file: PathBuf,
    /// The last frame saved, until it's written.
    waiting: Option<(String, Frame)>,
    /// The key of the frame in the file, if this launch read or wrote it.
    holds: Option<String>,
}

impl Disk {
    fn write_waiting(&mut self) {
        let Some((key, frame)) = self.waiting.take() else { return };
        // Opened and not edited: the file has this frame already.
        if self.holds.as_ref() == Some(&key) && self.file.exists() {
            return;
        }
        self.holds = write(&self.file, &key, frame).is_ok().then_some(key);
    }
}

type Work = Box<dyn FnOnce(&mut Disk) + Send>;

pub struct RenderedPreviewCache {
    sender: Sender<Work>,
}

impl Default for RenderedPreviewCache {
    fn default() -> Self {
        Self::new(crate::session::cache_dir().join("rendered-preview.cache"))
    }
}

impl RenderedPreviewCache {
    pub fn new(file: PathBuf) -> Self {
        let (sender, receiver) = mpsc::channel::<Work>();
        std::thread::spawn(move || {
            let mut disk = Disk { file, waiting: None, holds: None };
            for work in receiver {
                work(&mut disk);
            }
        });
        Self { sender }
    }

    pub fn invalidate(&self) {
        let _ = self.sender.send(Box::new(|disk| {
            disk.waiting = None;
            disk.holds = None;
            let _ = std::fs::remove_file(&disk.file);
        }));
    }

    /// Writes the waiting frame without waiting for it, which frees its
    /// memory: memory is low.
    pub fn write_soon(&self) {
        let _ = self.sender.send(Box::new(Disk::write_waiting));
    }

    /// Writes the waiting frame, and returns once it's on disk.
    pub fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self
            .sender
            .send(Box::new(move |disk| {
                disk.write_waiting();
                let _ = tx.send(());
            }))
            .is_ok()
        {
            let _ = rx.recv();
        }
    }

    pub fn load(&self, source: PathBuf, state: EditState, paths: EnginePaths, done: impl FnOnce(Option<Frame>) + Send + 'static) {
        let _ = self.sender.send(Box::new(move |disk| {
            let found = key(&source, &state, &paths).and_then(|key| Some((read(&disk.file, &key).ok()?, key)));
            let (frame, key) = found.unzip();
            disk.holds = key;
            done(frame);
        }));
    }

    /// Keeps `frame` as the one to write, in place of the last.
    pub fn save(&self, key: String, frame: Frame) {
        let _ = self.sender.send(Box::new(move |disk| disk.waiting = Some((key, frame))));
    }
}

/// Compare the entire canonical identity, so settings cannot hash-collide.
/// Crop, rotation and border are applied separately by the restored canvas;
/// with an Image Size target the crop's extent is part of `state.rendered()`.
pub fn key(source: &Path, state: &EditState, paths: &EnginePaths) -> Option<String> {
    fn stamp(path: &Path) -> Result<String> {
        let m = std::fs::metadata(path)?;
        let modified = m.modified()?.duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        let created = m.created()?.duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        Ok(format!("{}|{}|{modified}|{created}", path.display(), m.len()))
    }
    fn data_stamps(dir: &Path, files: &mut Vec<String>) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                data_stamps(&entry.path(), files)?;
            } else if kind.is_file() {
                files.push(stamp(&entry.path())?);
            }
        }
        Ok(())
    }
    let mut files = vec![stamp(source).ok()?, stamp(&paths.helper).ok()?, stamp(&paths.data).ok()?];
    data_stamps(&paths.data, &mut files).ok()?;
    files.sort();
    serde_json::to_string(&serde_json::json!({"schema": 3, "state": state.rendered(), "files": files})).ok()
}

fn checksum(bytes: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    bytes.hash(&mut hash);
    hash.finish()
}

fn read(file: &Path, key: &str) -> Result<Frame> {
    ensure!(std::fs::metadata(file)?.len() <= (MAX_PIXELS + 1_048_576) as u64, "Invalid cached preview size");
    let bytes = std::fs::read(file)?;
    let end = bytes.iter().take(1_048_576).position(|&b| b == b'\n').ok_or_else(|| anyhow::anyhow!("Invalid cached preview header"))?;
    let Header { key: saved, mut frame, checksum: expected } = serde_json::from_slice(&bytes[..end])?;
    ensure!(saved == key && (1..=8192).contains(&frame.width) && (1..=8192).contains(&frame.height), "Cached preview does not match");
    ensure!(
        [frame.photo_width, frame.photo_height, frame.source_width, frame.source_height, frame.working_width, frame.working_height]
            .iter()
            .all(|v| v.is_finite() && *v >= 1.0),
        "Invalid cached photograph size"
    );
    let pixels = &bytes[end + 1..];
    ensure!(pixels.len() == frame.width as usize * frame.height as usize * 4 && checksum(pixels) == expected, "Invalid cached preview pixels");
    frame.pixels = Arc::new(pixels.to_vec());
    Ok(frame)
}

fn write(file: &Path, key: &str, mut frame: Frame) -> Result<()> {
    use std::io::Write;
    let pixels = std::mem::take(&mut frame.pixels);
    let mut bytes = serde_json::to_vec(&Header { key: key.to_string(), frame, checksum: checksum(&pixels) })?;
    bytes.push(b'\n');
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staging = file.with_extension("tmp");
    let result = (|| {
        let mut output = std::fs::File::create(&staging)?;
        output.write_all(&bytes)?;
        output.write_all(&pixels)?;
        drop(output);
        crate::platform::replace_file(&staging, file)
    })();
    let _ = std::fs::remove_file(staging);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_atomic_frame_rejects_other_settings_and_corruption() {
        let dir = std::env::temp_dir().join(format!("negs-rendered-preview-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("frame.cache");
        let pixels = vec![1, 2, 3, 255, 30, 40, 50, 255];
        let frame = Frame {
            width: 2, height: 1, photo_width: 4000.0, photo_height: 2000.0, source_width: 2000.0, source_height: 1000.0,
            working_width: 8000.0, working_height: 4000.0, raw: true,
            display_space: crate::picture::WIDE_DISPLAY_SPACE.into(), lens_correction_supported: true, lens_correction_lens: Some("Nikkor Z 28mm f/2.8".into()), lens_correction_parts: (true, false), pixels: Arc::new(pixels.clone()),
        };
        let cache = RenderedPreviewCache::new(file.clone());
        cache.save("settings".into(), frame);
        cache.flush();
        let loaded = read(&file, "settings").unwrap();
        assert_eq!(*loaded.pixels, pixels);
        assert_eq!(loaded.photo_width, 4000.0);
        assert_eq!((loaded.source_width, loaded.working_width), (2000.0, 8000.0));
        assert!(loaded.raw && loaded.lens_correction_supported);
        assert_eq!(loaded.lens_correction_lens.as_deref(), Some("Nikkor Z 28mm f/2.8"));
        assert_eq!(loaded.lens_correction_parts, (true, false));
        assert_eq!(loaded.display_space, crate::picture::WIDE_DISPLAY_SPACE);
        assert!(read(&file, "other settings").is_err());
        let mut bytes = std::fs::read(&file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&file, &bytes).unwrap();
        assert!(read(&file, "settings").is_err());
        cache.save("settings".into(), loaded);
        cache.invalidate();
        cache.flush();
        assert!(!file.exists(), "An earlier save cannot resurrect an invalidated frame");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn frame(value: u8) -> Frame {
        Frame {
            width: 1, height: 1, photo_width: 1.0, photo_height: 1.0, source_width: 1.0, source_height: 1.0, working_width: 1.0, working_height: 1.0,
            raw: false, display_space: String::new(), lens_correction_supported: false, lens_correction_lens: None, lens_correction_parts: (false, false),
            pixels: Arc::new(vec![value, value, value, 255]),
        }
    }

    /// Every settled develop used to write the file, which only the next
    /// launch reads.
    #[test]
    fn frames_wait_in_memory_and_only_the_last_is_written() {
        let dir = std::env::temp_dir().join(format!("negs-preview-waits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("frame.cache");
        let cache = RenderedPreviewCache::new(file.clone());
        let settle = || {
            let (tx, rx) = mpsc::channel();
            cache.sender.send(Box::new(move |_| tx.send(()).unwrap())).unwrap();
            rx.recv().unwrap();
        };
        for value in 0..20 {
            cache.save(format!("edit {value}"), frame(value));
        }
        settle();
        assert!(!file.exists() && !file.with_extension("tmp").exists(), "nothing is written while editing");
        cache.flush();
        assert_eq!(read(&file, "edit 19").unwrap().pixels[0], 19);
        // The same develop again: the file stays as it is.
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        cache.save("edit 19".into(), frame(19));
        cache.flush();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), written);
        // Unless it's gone.
        std::fs::remove_file(&file).unwrap();
        cache.save("edit 19".into(), frame(19));
        cache.write_soon();
        settle();
        assert!(file.exists());
        cache.save("edit 20".into(), frame(20));
        cache.invalidate();
        cache.flush();
        assert!(!file.exists(), "an edit drops the frame that waits");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn identity_tracks_render_settings_source_engine_and_profiles() {
        let dir = std::env::temp_dir().join(format!("negs-preview-key-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let source = dir.join("photo.raw");
        let helper = dir.join("helper");
        let profile = dir.join("data/film.json");
        for file in [&source, &helper, &profile] {
            std::fs::write(file, b"original").unwrap();
        }
        let paths = EnginePaths { helper: helper.clone(), exporter: helper.clone(), data: dir.join("data"), fast_exporter: None };
        let mut state = EditState::default();
        state.params = serde_json::json!({"io": {"rotate_cw": 0}, "exposure": 1.0});
        let original = key(&source, &state, &paths).unwrap();
        let mut canvas = state.clone();
        canvas.border.enabled = true;
        canvas.crop.angle = 2.0;
        canvas.params["io"]["rotate_cw"] = 1.into();
        assert_eq!(key(&source, &canvas, &paths).unwrap(), original);
        // With a Longest side target the crop's extent is part of the frame.
        let mut sized = canvas.clone();
        sized.params["io"]["photo_long_side_px"] = 3000.into();
        sized.crop.rect = crate::crop::Rect::new(0.1, 0.1, 0.5, 0.5);
        let sized_key = key(&source, &sized, &paths).unwrap();
        assert_ne!(sized_key, original);
        sized.crop.rect.x = 0.4;
        assert_eq!(key(&source, &sized, &paths).unwrap(), sized_key);
        sized.crop.rect.width = 0.4;
        assert_ne!(key(&source, &sized, &paths).unwrap(), sized_key);
        for changed in [
            EditState { film: "other".into(), ..state.clone() },
            EditState { paper: "other".into(), ..state.clone() },
            EditState { limit_preview: true, ..state.clone() },
            EditState { params: serde_json::json!({"io": {"rotate_cw": 0}, "exposure": 2.0}), ..state.clone() },
        ] {
            assert_ne!(key(&source, &changed, &paths).unwrap(), original);
        }
        for file in [&source, &helper, &profile] {
            let before = key(&source, &state, &paths).unwrap();
            std::fs::write(file, b"changed file").unwrap();
            assert_ne!(key(&source, &state, &paths).unwrap(), before);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
