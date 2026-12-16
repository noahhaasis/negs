//! OS trash / Recycle Bin as the library's `Bin`:
//! - Windows: `IFileOperation` recycles each file as Explorer's Delete does,
//!   undoable from the Recycle Bin too, and says where it went so Undo can put it back.
//! - macOS / Linux: moves files to the user's Trash folder (or a scratch trash
//!   folder during unit tests) with unique names, and moves them back on Undo.

use std::io;
use std::path::{Path, PathBuf};

pub struct RecycleBin;

fn other(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    use windows::Win32::Foundation::HWND;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumePathNameW};
    use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::*;
    use windows::core::{HRESULT, PCWSTR, implement};

    use crate::platform::{pcwstr, wide};

    const DRIVE_FIXED: u32 = 3;

    fn shell_item(path: &Path) -> io::Result<IShellItem> {
        let wide_path = wide(path);
        unsafe { SHCreateItemFromParsingName(pcwstr(&wide_path), None).map_err(other) }
    }

    fn item_path(item: &IShellItem) -> Option<PathBuf> {
        unsafe {
            let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = name.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(name.0 as *const _));
            path
        }
    }

    #[implement(IFileOperationProgressSink)]
    struct Sink {
        heard: Rc<Heard>,
    }

    #[derive(Default)]
    struct Heard {
        landed: RefCell<Option<PathBuf>>,
        result: RefCell<Option<HRESULT>>,
    }

    fn volume(folder: &Path) -> Option<Vec<u16>> {
        let path = wide(folder);
        let mut volume = [0u16; 261];
        unsafe { GetVolumePathNameW(pcwstr(&path), &mut volume).ok()? };
        let end = volume.iter().position(|&c| c == 0).unwrap_or(volume.len());
        let mut out = volume[..end].to_vec();
        out.push(0);
        Some(out)
    }

    impl negs_library::Bin for RecycleBin {
        fn name(&self) -> &str {
            "Recycle Bin"
        }

        fn available(&self, folder: &Path) -> bool {
            let Some(volume) = volume(folder) else { return false };
            unsafe { GetDriveTypeW(PCWSTR(volume.as_ptr())) == DRIVE_FIXED }
        }

        fn trash(&mut self, file: &Path) -> io::Result<PathBuf> {
            unsafe {
                let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(other)?;
                operation
                    .SetOperationFlags(FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | FOFX_EARLYFAILURE)
                    .map_err(other)?;
                let _ = operation.SetOwnerWindow(HWND(crate::host::owner_window_handle() as *mut _));
                let heard = Rc::new(Heard::default());
                let sink: IFileOperationProgressSink = Sink { heard: heard.clone() }.into();
                operation.DeleteItem(&shell_item(file)?, &sink).map_err(other)?;
                operation.PerformOperations().map_err(other)?;
                if operation.GetAnyOperationsAborted().map_err(other)?.as_bool() {
                    return Err(other("Moving it to the Recycle Bin was stopped."));
                }
                if let Some(result) = *heard.result.borrow() {
                    result.ok().map_err(other)?;
                }
                if file.exists() {
                    return Err(other("It is still in its folder."));
                }
                heard.landed.borrow().clone().ok_or_else(|| other("Windows deleted it instead of moving it to the Recycle Bin."))
            }
        }

        fn put_back(&mut self, trashed: &Path, original: &Path) -> io::Result<()> {
            if original.exists() {
                return Err(other(format!("“{}” is already there.", original.file_name().unwrap_or_default().to_string_lossy())));
            }
            std::fs::rename(trashed, original)?;
            if let Some(name) = trashed.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("$R")) {
                let _ = std::fs::remove_file(trashed.with_file_name(format!("$I{name}")));
            }
            Ok(())
        }
    }

    impl IFileOperationProgressSink_Impl for Sink_Impl {
        fn StartOperations(&self) -> windows::core::Result<()> { Ok(()) }
        fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> { Ok(()) }
        fn PreRenameItem(&self, _: u32, _: Option<&IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostRenameItem(&self, _: u32, _: Option<&IShellItem>, _: &PCWSTR, _: HRESULT, _: Option<&IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreMoveItem(&self, _: u32, _: Option<&IShellItem>, _: Option<&IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostMoveItem(&self, _: u32, _: Option<&IShellItem>, _: Option<&IShellItem>, _: &PCWSTR, _: HRESULT, _: Option<&IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreCopyItem(&self, _: u32, _: Option<&IShellItem>, _: Option<&IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostCopyItem(&self, _: u32, _: Option<&IShellItem>, _: Option<&IShellItem>, _: &PCWSTR, _: HRESULT, _: Option<&IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PreDeleteItem(&self, _: u32, _: Option<&IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn PostDeleteItem(&self, _: u32, _: Option<&IShellItem>, result: HRESULT, created: Option<&IShellItem>) -> windows::core::Result<()> {
            *self.heard.result.borrow_mut() = Some(result);
            *self.heard.landed.borrow_mut() = created.and_then(item_path);
            Ok(())
        }
        fn PreNewItem(&self, _: u32, _: Option<&IShellItem>, _: &PCWSTR) -> windows::core::Result<()> { Ok(()) }
        fn PostNewItem(&self, _: u32, _: Option<&IShellItem>, _: &PCWSTR, _: &PCWSTR, _: u32, _: HRESULT, _: Option<&IShellItem>) -> windows::core::Result<()> { Ok(()) }
        fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> { Ok(()) }
        fn ResetTimer(&self) -> windows::core::Result<()> { Ok(()) }
        fn PauseTimer(&self) -> windows::core::Result<()> { Ok(()) }
        fn ResumeTimer(&self) -> windows::core::Result<()> { Ok(()) }
    }
}

#[cfg(not(windows))]
mod unix {
    use super::*;

    /// The Trash: `~/.Trash` on the Mac; on Linux the freedesktop.org home
    /// trash, `$XDG_DATA_HOME/Trash` with its `files` and `info` folders,
    /// so the file manager lists the photograph and can restore it.
    fn trash_root() -> PathBuf {
        if let Some(dir) = std::env::var_os("NEGS_TRASH_DIR") {
            return PathBuf::from(dir);
        }
        if cfg!(test) {
            return std::env::temp_dir().join(format!("negs-test-trash-{}", std::process::id()));
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        #[cfg(target_os = "macos")]
        {
            home.join(".Trash")
        }
        #[cfg(not(target_os = "macos"))]
        {
            let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
            let flatpak = std::env::var_os("FLATPAK_ID").is_some();
            data_home(flatpak, var("HOST_XDG_DATA_HOME"), var("XDG_DATA_HOME"), &home).join("Trash")
        }
    }

    /// The data folder that holds the user's Trash. In a Flatpak,
    /// XDG_DATA_HOME is the app's own folder (`~/.var/app/…/data`), whose
    /// Trash no file manager shows and nothing empties: the host's is
    /// HOST_XDG_DATA_HOME, which Flatpak sets only when the host sets
    /// XDG_DATA_HOME, so usually `~/.local/share` (`--filesystem=home`
    /// reaches it).
    #[cfg_attr(target_os = "macos", allow(dead_code))] // the Mac's Trash is ~/.Trash
    pub(super) fn data_home(flatpak: bool, host: Option<PathBuf>, own: Option<PathBuf>, home: &Path) -> PathBuf {
        if flatpak { host } else { own }.unwrap_or_else(|| home.join(".local/share"))
    }

    /// The names a trashed `file` may take: its own, then `Name 2.ext`…
    fn names(file: &Path) -> impl Iterator<Item = String> {
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let stem = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let ext = file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        std::iter::once(name).chain((2..10_000).map(move |n| format!("{stem} {n}{ext}"))).chain(std::iter::once(format!("{}-{}", std::process::id(), file.file_name().unwrap_or_default().to_string_lossy())))
    }

    fn move_file(from: &Path, to: &Path) -> io::Result<()> {
        match std::fs::rename(from, to) {
            Ok(()) => Ok(()),
            Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
                std::fs::copy(from, to)?;
                std::fs::remove_file(from)?;
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// `Path=` of a `.trashinfo`: the absolute path, percent-encoded.
    #[cfg(not(target_os = "macos"))]
    fn info_path(file: &Path) -> String {
        let absolute = std::path::absolute(file).unwrap_or_else(|_| file.to_path_buf());
        crate::platform::file_uri(&absolute).trim_start_matches("file://").to_string()
    }

    /// Local time as `.trashinfo` writes it, `2026-12-16T09:30:00`.
    #[cfg(not(target_os = "macos"))]
    fn local_now() -> String {
        let now = unsafe { libc::time(std::ptr::null_mut()) };
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { libc::localtime_r(&now, &mut tm) }.is_null() {
            return crate::platform::iso_utc(std::time::SystemTime::now()).chars().take(19).collect();
        }
        format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
    }

    impl negs_library::Bin for RecycleBin {
        fn name(&self) -> &str {
            "Trash"
        }

        fn available(&self, folder: &Path) -> bool {
            folder.exists()
        }

        #[cfg(target_os = "macos")]
        fn trash(&mut self, file: &Path) -> io::Result<PathBuf> {
            let trash = trash_root();
            std::fs::create_dir_all(&trash)?;
            let dest = names(file).map(|n| trash.join(n)).find(|p| !p.exists()).ok_or_else(|| other("The Trash has no free name for it."))?;
            move_file(file, &dest)?;
            Ok(dest)
        }

        /// The `.trashinfo` comes first, made exclusively, which claims the
        /// name (as the specification asks); then the file moves.
        #[cfg(not(target_os = "macos"))]
        fn trash(&mut self, file: &Path) -> io::Result<PathBuf> {
            use std::io::Write;
            let root = trash_root();
            let (files, info) = (root.join("files"), root.join("info"));
            std::fs::create_dir_all(&files)?;
            std::fs::create_dir_all(&info)?;
            let body = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", info_path(file), local_now());
            for name in names(file) {
                let dest = files.join(&name);
                if dest.exists() {
                    continue;
                }
                let info_file = info.join(format!("{name}.trashinfo"));
                let mut made = match std::fs::OpenOptions::new().write(true).create_new(true).open(&info_file) {
                    Ok(f) => f,
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                };
                let moved = made.write_all(body.as_bytes()).and_then(|_| made.sync_all()).and_then(|_| move_file(file, &dest));
                if let Err(e) = moved {
                    let _ = std::fs::remove_file(&info_file);
                    return Err(e);
                }
                return Ok(dest);
            }
            Err(other("The Trash has no free name for it."))
        }

        fn put_back(&mut self, trashed: &Path, original: &Path) -> io::Result<()> {
            if original.exists() {
                return Err(other(format!("“{}” is already there.", original.file_name().unwrap_or_default().to_string_lossy())));
            }
            move_file(trashed, original)?;
            #[cfg(not(target_os = "macos"))]
            if let (Some(name), Some(files)) = (trashed.file_name(), trashed.parent()) {
                if let Some(root) = files.parent().filter(|_| files.file_name().is_some_and(|n| n == "files")) {
                    let mut info = name.to_os_string();
                    info.push(".trashinfo");
                    let _ = std::fs::remove_file(root.join("info").join(info));
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use negs_library::Bin;

    /// A scratch file goes to the Recycle Bin / Trash and comes back byte for byte.
    #[test]
    fn a_file_goes_to_the_recycle_bin_and_back() {
        crate::thumbnail::com_thread();
        let folder = std::env::temp_dir().join(format!("negs-bin-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("Scratch.negs");
        std::fs::write(&file, b"{\"scratch\":true}").unwrap();
        let mut bin = RecycleBin;
        #[cfg(windows)]
        assert_eq!(bin.name(), "Recycle Bin");
        #[cfg(not(windows))]
        assert_eq!(bin.name(), "Trash");
        if !bin.available(&folder) {
            eprintln!("{} has no {}: skipped", folder.display(), bin.name());
            return;
        }
        let trashed = bin.trash(&file).unwrap();
        assert!(!file.exists());
        assert!(trashed.exists(), "{}", trashed.display());
        #[cfg(target_os = "linux")]
        let info = trashed.parent().unwrap().parent().unwrap().join("info/Scratch.negs.trashinfo");
        #[cfg(target_os = "linux")]
        {
            let text = std::fs::read_to_string(&info).unwrap();
            assert!(text.starts_with("[Trash Info]\nPath=/"), "{text}");
            assert!(text.contains("/Scratch.negs\nDeletionDate=20"), "{text}");
        }
        bin.put_back(&trashed, &file).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"{\"scratch\":true}");
        assert!(!trashed.exists());
        #[cfg(target_os = "linux")]
        assert!(!info.exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// The Flatpak puts photographs in the user's Trash, not its own.
    #[cfg(not(windows))]
    #[test]
    fn the_flatpak_uses_the_users_trash() {
        use std::path::{Path, PathBuf};
        let home = Path::new("/home/ana");
        let own = || Some(PathBuf::from("/home/ana/.var/app/io.github.noahhaasis.negs/data"));
        let data_home = super::unix::data_home;
        assert_eq!(data_home(true, None, own(), home), Path::new("/home/ana/.local/share"));
        assert_eq!(data_home(true, Some("/data/ana".into()), own(), home), Path::new("/data/ana"));
        assert_eq!(data_home(false, None, Some("/data/ana".into()), home), Path::new("/data/ana"));
        assert_eq!(data_home(false, None, None, home), Path::new("/home/ana/.local/share"));
    }
}
