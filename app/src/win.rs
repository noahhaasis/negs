//! What Windows users expect beyond the window (`docs/windows-ui-features.md`
//! §11, §13, §14), as `windows/` does it:
//! - taskbar progress while exporting (`ITaskbarList3`), indeterminate for
//!   one photograph and counted for a batch, and the button flashing when an
//!   export finishes while Negs is in the background;
//! - the edits and the session saved when Windows logs off, shuts down or
//!   restarts for an update (`WM_ENDSESSION`), where no dialog may ask;
//! - one Negs: a photograph opened from Explorer while Negs runs goes to the
//!   running window (`Local\Negs.SingleInstance`, `WM_COPYDATA`), and
//!   `Local\Negs.AppLifetime` is held until exit for the installer;
//! - the taskbar button grouped with the Start menu's shortcut
//!   (AppUserModelID `dev.negs.app`, as `installer.iss` gives it).
//!
//! On Linux only one Negs runs per profile too: a second launch hands its
//! photograph to the first over a Unix socket in `$XDG_RUNTIME_DIR` and
//! goes. On the Mac these do nothing (Launch Services keeps one Negs).


/// What the taskbar button shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    None,
    Busy,
    /// Done and total photographs.
    Count(u64, u64),
}

/// An error's words: its first sentence as the instruction, the rest as
/// content, and an exporter's log (after the first line) as details.
pub fn split_error(message: &str) -> (String, String, Option<String>) {
    let (first, log) = message.split_once('\n').unwrap_or((message, ""));
    let first = first.trim();
    let (instruction, content) = match first.find(". ") {
        Some(end) if !first[end + 2..].trim().is_empty() => (first[..=end].trim_end_matches('.').to_string(), first[end + 2..].trim().to_string()),
        _ => (first.to_string(), String::new()),
    };
    let log = log.trim();
    (instruction, content, (!log.is_empty()).then(|| log.to_string()))
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{BOOL, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::Win32::UI::Shell::{
        DefSubclassProc, ITaskbarList3, SetCurrentProcessExplicitAppUserModelID, SetWindowSubclass, TBPF_INDETERMINATE, TBPF_NOPROGRESS, TBPF_NORMAL,
        TaskbarList,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GetForegroundWindow, GetPropW,
        GetWindowThreadProcessId, IsIconic, SW_RESTORE, SendMessageW, SetForegroundWindow, SetPropW, ShowWindow, WM_COPYDATA, WM_ENDSESSION,
        WM_QUERYENDSESSION,
    };
    use windows::core::{PCWSTR, w};

    use super::Progress;

    pub fn hwnd(window: &Window) -> Option<HWND> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(w) => Some(HWND(w.hwnd.get() as *mut _)),
            _ => None,
        }
    }

    thread_local! {
        static TASKBAR: RefCell<Option<ITaskbarList3>> = const { RefCell::new(None) };
        static SHOWN: RefCell<Progress> = const { RefCell::new(Progress::None) };
        static END_SESSION: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
        static OPEN: RefCell<Option<async_channel::Sender<PathBuf>>> = const { RefCell::new(None) };
    }

    /// The windows/ app's tag for "open this photograph", kept so either app
    /// would read the other's.
    const COPYDATA_OPEN: usize = 0x4e45_4753; // "NEGS"
    /// The property marking the main window, which the second Negs looks for.
    const MAIN: PCWSTR = w!("Negs.MainWindow");

    pub fn set_progress(window: &Window, progress: Progress) {
        if SHOWN.with(|s| *s.borrow() == progress) {
            return;
        }
        let Some(hwnd) = hwnd(window) else { return };
        TASKBAR.with(|t| {
            let mut t = t.borrow_mut();
            if t.is_none() && progress != Progress::None {
                *t = unsafe { CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok() }.filter(|list| unsafe { list.HrInit().is_ok() });
            }
            if let Some(list) = t.as_ref() {
                unsafe {
                    let _ = match progress {
                        Progress::None => list.SetProgressState(hwnd, TBPF_NOPROGRESS),
                        Progress::Busy => list.SetProgressState(hwnd, TBPF_INDETERMINATE),
                        Progress::Count(done, total) => list.SetProgressState(hwnd, TBPF_NORMAL).and_then(|_| list.SetProgressValue(hwnd, done, total.max(1))),
                    };
                }
            }
        });
        SHOWN.with(|s| *s.borrow_mut() = progress);
    }

    pub fn flash_if_background(window: &Window) {
        let Some(hwnd) = hwnd(window) else { return };
        unsafe {
            if GetForegroundWindow() != hwnd {
                let info = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32, hwnd, dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG, uCount: 3, dwTimeout: 0 };
                let _ = FlashWindowEx(&info);
            }
        }
    }

    unsafe extern "system" fn subclass(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
        match msg {
            // Never block logging off.
            WM_QUERYENDSESSION => LRESULT(1),
            WM_COPYDATA => {
                let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
                if data.dwData != COPYDATA_OPEN {
                    return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                }
                let text = if data.lpData.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(data.lpData as *const u16, data.cbData as usize / 2) } };
                let path = PathBuf::from(std::ffi::OsString::from_wide(text));
                unsafe {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                }
                // Opened on the app's own executor, never inside this procedure.
                if !text.is_empty() {
                    OPEN.with(|o| o.borrow().as_ref().map(|tx| tx.try_send(path)));
                }
                LRESULT(1)
            }
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    // Log off, shutdown or an update restart: save, ask nothing.
                    END_SESSION.with(|cb| {
                        if let Some(cb) = cb.borrow_mut().as_mut() {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(cb));
                        }
                    });
                }
                LRESULT(0)
            }
            _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
        }
    }

    /// `save` runs when the session ends, before Windows ends the process;
    /// photographs another Negs hands over arrive on the returned channel.
    pub fn watch_main_window(window: &Window, save: Box<dyn FnMut()>) -> Option<async_channel::Receiver<PathBuf>> {
        let hwnd = hwnd(window)?;
        END_SESSION.with(|cb| *cb.borrow_mut() = Some(save));
        let (tx, rx) = async_channel::unbounded();
        OPEN.with(|o| *o.borrow_mut() = Some(tx));
        unsafe {
            let _: BOOL = SetWindowSubclass(hwnd, Some(subclass), 1, 0);
            let _ = SetPropW(hwnd, MAIN, HANDLE(1 as _));
        }
        Some(rx)
    }

    /// Held until the process ends: the installer waits for it.
    pub fn hold_lifetime_mutex() {
        unsafe {
            let _ = CreateMutexW(None, false, w!("Local\\Negs.AppLifetime"));
        }
    }

    /// Taskbar grouping and pins as the Start menu's shortcut.
    pub fn set_app_id() {
        unsafe {
            let _ = SetCurrentProcessExplicitAppUserModelID(w!("dev.negs.app"));
        }
    }

    unsafe extern "system" fn find_main(hwnd: HWND, found: LPARAM) -> BOOL {
        if !unsafe { GetPropW(hwnd, MAIN) }.is_invalid() {
            unsafe { *(found.0 as *mut HWND) = hwnd };
            return BOOL(0);
        }
        BOOL(1)
    }

    /// Another Negs is running: hand it `path` and bring it forward. False
    /// when this is the first, or the first has no window yet.
    pub fn forward_to_running(path: Option<&Path>) -> bool {
        unsafe {
            // Never closed: held until exit, as the first Negs's.
            let _mutex = CreateMutexW(None, true, w!("Local\\Negs.SingleInstance"));
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return false;
            }
            let mut main = HWND::default();
            let _ = EnumWindows(Some(find_main), LPARAM(&mut main as *mut HWND as isize));
            if main.is_invalid() {
                return false;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(main, Some(&mut pid));
            let _ = AllowSetForegroundWindow(pid);
            let text: Vec<u16> = path.map(|p| p.as_os_str().encode_wide().collect()).unwrap_or_default();
            let data = COPYDATASTRUCT { dwData: COPYDATA_OPEN, cbData: (text.len() * 2) as u32, lpData: text.as_ptr() as *mut _ };
            SendMessageW(main, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize));
            true
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::Progress;
    use gpui::Window;
    use std::io::{Read, Write};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    pub fn set_progress(_window: &Window, _progress: Progress) {}
    pub fn flash_if_background(_window: &Window) {}
    pub fn hold_lifetime_mutex() {}
    pub fn set_app_id() {}

    /// One socket per profile, so a test instance (`NEGS_PROFILE_DIR`)
    /// never hands its photograph to the real Negs.
    fn socket() -> Option<PathBuf> {
        use std::hash::{Hash, Hasher};
        let mut runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?);
        // Each Flatpak sandbox has its own runtime folder; only
        // `app/<id>` in it is shared between the app's instances.
        if let Some(id) = std::env::var_os("FLATPAK_ID").filter(|v| !v.is_empty()) {
            runtime = runtime.join("app").join(id);
        }
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        negs_app::platform::settings_dir().hash(&mut hash);
        Some(runtime.join(format!("negs-{:016x}.sock", hash.finish())))
    }

    /// The running Negs takes `path` (none: it only comes forward).
    pub fn forward_to_running(path: Option<&std::path::Path>) -> bool {
        let Some(socket) = socket() else { return false };
        let Ok(mut stream) = UnixStream::connect(&socket) else { return false };
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
        let bytes = path.map(|p| p.as_os_str().as_bytes().to_vec()).unwrap_or_default();
        stream.write_all(&bytes).is_ok() && stream.shutdown(std::net::Shutdown::Write).is_ok()
    }

    /// Listens for later launches' photographs. The socket of a Negs that
    /// crashed is still there but refuses connections: it is replaced.
    pub fn watch_main_window(_window: &Window, _save: Box<dyn FnMut()>) -> Option<async_channel::Receiver<PathBuf>> {
        if std::env::var_os("NEGS_ALLOW_MULTIPLE").is_some() {
            return None;
        }
        let socket = socket()?;
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).ok()?;
        let (sender, receiver) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("negs-single-instance".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut bytes = Vec::new();
                    if stream.take(64 * 1024).read_to_end(&mut bytes).is_ok() && sender.send_blocking(PathBuf::from(std::ffi::OsString::from_vec(bytes))).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(receiver)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::Progress;
    use gpui::Window;

    pub fn set_progress(_window: &Window, _progress: Progress) {}
    pub fn flash_if_background(_window: &Window) {}
    pub fn watch_main_window(_window: &Window, _save: Box<dyn FnMut()>) -> Option<async_channel::Receiver<std::path::PathBuf>> {
        None
    }
    pub fn hold_lifetime_mutex() {}
    pub fn set_app_id() {}
    pub fn forward_to_running(_path: Option<&std::path::Path>) -> bool {
        false
    }
}

pub use imp::*;

#[cfg(test)]
mod tests {
    use super::split_error;

    #[test]
    fn an_error_reads_as_instruction_content_and_log() {
        let (i, c, d) = split_error("Export failed. Try Reference instead.\nwgpu: device lost\nBackend: wgpu");
        assert_eq!(i, "Export failed");
        assert_eq!(c, "Try Reference instead.");
        assert_eq!(d.as_deref(), Some("wgpu: device lost\nBackend: wgpu"));
        let (i, c, d) = split_error("The image engine stopped unexpectedly");
        assert_eq!((i.as_str(), c.as_str(), d), ("The image engine stopped unexpectedly", "", None));
    }
}
