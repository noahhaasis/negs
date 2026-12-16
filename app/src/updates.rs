//! Updates through Sparkle's appcast format and EdDSA signatures: WinSparkle
//! on Windows (as `windows/src/updates.rs`), Sparkle on the Mac. Nothing is
//! guessed for local builds. On Windows packaging sets both
//! `NEGS_APPCAST_URL` and `NEGS_ED_PUBLIC_KEY` at build time and ships
//! `WinSparkle.dll` next to Negs (`windows/package.ps1 -WinSparkleDll …
//! -AppcastUrl … -EdPublicKey …`). On the Mac `scripts/package_macos_app.sh`
//! writes `SUFeedURL` and `SUPublicEDKey` into Info.plist and puts
//! `Sparkle.framework` in `Contents/Frameworks`, where Negs loads it.
//! The updater starts 3 s after launch, once the first picture is up, and a
//! downloaded update waits for a running export or save. On Linux updates
//! are "not configured".

#[allow(dead_code)]
const FEED: Option<&str> = option_env!("NEGS_APPCAST_URL");
#[allow(dead_code)]
const KEY: Option<&str> = option_env!("NEGS_ED_PUBLIC_KEY");

/// A feed over HTTPS and a 32-byte EdDSA public key, both or nothing.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn valid_configuration(feed: Option<&str>, key: Option<&str>) -> bool {
    let (Some(feed), Some(key)) = (feed, key) else { return false };
    let host = feed.strip_prefix("https://").and_then(|rest| rest.split('/').next()).unwrap_or("");
    !host.is_empty() && base64_len(key) == Some(32)
}

/// When the last check was, as Settings shows it.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn ago(seconds: i64) -> String {
    match seconds {
        a if a < 120 => "just now".into(),
        a if a < 7200 => format!("{} minutes ago", a / 60),
        a if a < 172_800 => format!("{} hours ago", a / 3600),
        a => format!("{} days ago", a / 86_400),
    }
}

#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
fn base64_len(text: &str) -> Option<usize> {
    let text = text.trim();
    if text.is_empty() || text.len() % 4 != 0 {
        return None;
    }
    let padding = text.bytes().rev().take_while(|&b| b == b'=').count();
    if padding > 2 || !text[..text.len() - padding].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
        return None;
    }
    Some(text.len() / 4 * 3 - padding)
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, PCWSTR};

    use super::{FEED, KEY, valid_configuration};

    static STARTED: AtomicBool = AtomicBool::new(false);
    static BUSY: AtomicBool = AtomicBool::new(false);
    /// WinSparkle asks the app to quit (to install) from its own thread.
    pub static QUIT: OnceLock<async_channel::Sender<()>> = OnceLock::new();

    fn library() -> Option<isize> {
        static LIBRARY: OnceLock<Option<isize>> = OnceLock::new();
        *LIBRARY.get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            let path = exe.parent()?.join("WinSparkle.dll");
            if !path.exists() {
                return None;
            }
            let wide: Vec<u16> = path.as_os_str().encode_wide_null();
            unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())).ok().map(|m| m.0 as isize) }
        })
    }

    trait WideNull {
        fn encode_wide_null(&self) -> Vec<u16>;
    }
    impl WideNull for std::ffi::OsStr {
        fn encode_wide_null(&self) -> Vec<u16> {
            use std::os::windows::ffi::OsStrExt;
            self.encode_wide().chain(Some(0)).collect()
        }
    }

    fn function(name: &str) -> Option<*const c_void> {
        let module = windows::Win32::Foundation::HMODULE(library()? as *mut c_void);
        let name = std::ffi::CString::new(name).ok()?;
        unsafe { GetProcAddress(module, PCSTR(name.as_ptr() as *const u8)).map(|f| f as *const c_void) }
    }

    macro_rules! call {
        ($name:literal, fn($($arg:ty),*) $(-> $ret:ty)?, $($value:expr),*) => {
            function($name).map(|f| unsafe {
                let f: extern "C" fn($($arg),*) $(-> $ret)? = std::mem::transmute(f);
                f($($value),*)
            })
        };
    }

    extern "C" fn can_shutdown() -> i32 {
        if BUSY.load(Ordering::Relaxed) { 0 } else { 1 }
    }

    extern "C" fn shutdown_request() {
        if let Some(tx) = QUIT.get() {
            let _ = tx.try_send(());
        }
    }

    pub fn configured() -> bool {
        valid_configuration(FEED, KEY) && library().is_some()
    }

    fn ensure_started(automatic: Option<bool>) -> bool {
        if STARTED.load(Ordering::Relaxed) {
            return true;
        }
        let (Some(feed), Some(key)) = (FEED, KEY) else { return false };
        if !configured() {
            return false;
        }
        let feed = std::ffi::CString::new(feed).unwrap();
        let key = std::ffi::CString::new(key).unwrap();
        let company = std::ffi::OsStr::new("Negs").encode_wide_null();
        let name = std::ffi::OsStr::new("Negs").encode_wide_null();
        let version = std::ffi::OsStr::new(env!("CARGO_PKG_VERSION")).encode_wide_null();
        call!("win_sparkle_set_app_details", fn(*const u16, *const u16, *const u16), company.as_ptr(), name.as_ptr(), version.as_ptr());
        call!("win_sparkle_set_appcast_url", fn(*const std::ffi::c_char), feed.as_ptr());
        // WinSparkle returns 0 for an invalid key: never start unsigned updates.
        if call!("win_sparkle_set_eddsa_public_key", fn(*const std::ffi::c_char) -> i32, key.as_ptr()) != Some(1) {
            return false;
        }
        // Match macOS Sparkle's 6-hour automatic check interval.
        call!("win_sparkle_set_update_check_interval", fn(i32), 21_600);
        call!("win_sparkle_set_can_shutdown_callback", fn(extern "C" fn() -> i32), can_shutdown);
        call!("win_sparkle_set_shutdown_request_callback", fn(extern "C" fn()), shutdown_request);
        if let Some(on) = automatic {
            call!("win_sparkle_set_automatic_check_for_updates", fn(i32), on as i32);
        }
        let started = call!("win_sparkle_init", fn(),).is_some();
        STARTED.store(started, Ordering::Relaxed);
        started
    }

    pub fn start(automatic: bool) -> bool {
        ensure_started(Some(automatic))
    }

    pub fn check(with_ui: bool) {
        if ensure_started(None) && with_ui {
            call!("win_sparkle_check_update_with_ui", fn(),);
        }
    }

    pub fn set_automatic(on: bool) {
        call!("win_sparkle_set_automatic_check_for_updates", fn(i32), on as i32);
    }

    pub fn last_check() -> Option<String> {
        let time = call!("win_sparkle_get_last_check_time", fn() -> i64,)?;
        (time > 0).then(|| {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
            super::ago(now - time)
        })
    }

    pub fn set_busy(busy: bool) {
        BUSY.store(busy, Ordering::Relaxed);
    }

    pub fn stop() {
        if STARTED.swap(false, Ordering::Relaxed) {
            call!("win_sparkle_cleanup", fn(),);
        }
    }
}

/// Sparkle 2, loaded from `Contents/Frameworks` when Negs runs from its
/// bundle and driven through the Objective-C runtime, as the SwiftUI app's
/// `UpdateController` drove it. Everything here runs on the main thread:
/// GPUI's foreground tasks and Sparkle's delegate calls both do.
#[cfg(target_os = "macos")]
mod imp {
    use std::cell::Cell;
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    use objc::declare::ClassDecl;
    use objc::runtime::{BOOL, Class, NO, Object, Sel, YES};
    use objc::{class, msg_send, sel, sel_impl};

    use super::valid_configuration;

    unsafe extern "C" {
        fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
        fn _Block_copy(block: *const c_void) -> *mut c_void;
        fn _Block_release(block: *const c_void);
    }
    const RTLD_NOW: c_int = 2;

    static STOPPED: AtomicBool = AtomicBool::new(false);
    static BUSY: AtomicBool = AtomicBool::new(false);

    thread_local! {
        /// The `SPUStandardUpdaterController`, once started; never released.
        static CONTROLLER: Cell<*mut Object> = const { Cell::new(std::ptr::null_mut()) };
        /// Sparkle's "relaunch now" block, held while an export or save runs.
        static PENDING_RELAUNCH: Cell<*mut c_void> = const { Cell::new(std::ptr::null_mut()) };
    }

    fn framework() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let path = exe.parent()?.parent()?.join("Frameworks/Sparkle.framework/Sparkle");
        path.exists().then_some(path)
    }

    fn info_string(key: &str) -> Option<String> {
        let key = CString::new(key).ok()?;
        unsafe {
            let key: *mut Object = msg_send![class!(NSString), stringWithUTF8String: key.as_ptr()];
            let bundle: *mut Object = msg_send![class!(NSBundle), mainBundle];
            let value: *mut Object = msg_send![bundle, objectForInfoDictionaryKey: key];
            if value.is_null() {
                return None;
            }
            let is_string: BOOL = msg_send![value, isKindOfClass: class!(NSString)];
            if is_string == NO {
                return None;
            }
            let text: *const c_char = msg_send![value, UTF8String];
            (!text.is_null()).then(|| CStr::from_ptr(text).to_string_lossy().into_owned())
        }
    }

    /// A signed feed in Info.plist and Sparkle beside Negs, as packaged.
    pub fn configured() -> bool {
        static CONFIGURED: OnceLock<bool> = OnceLock::new();
        *CONFIGURED.get_or_init(|| {
            valid_configuration(info_string("SUFeedURL").as_deref(), info_string("SUPublicEDKey").as_deref()) && framework().is_some()
        })
    }

    /// Calls a block that takes no arguments (Clang's block ABI).
    unsafe fn invoke(block: *mut c_void) {
        #[repr(C)]
        struct Literal {
            isa: *const c_void,
            flags: c_int,
            reserved: c_int,
            invoke: unsafe extern "C" fn(*mut c_void),
        }
        unsafe { ((*(block as *mut Literal)).invoke)(block) };
    }

    /// `updater:shouldPostponeRelaunchForUpdate:untilInvokingBlock:`: a
    /// downloaded update waits for the export or save to finish.
    extern "C" fn postpone_relaunch(_: &Object, _: Sel, _updater: *mut Object, _item: *mut Object, relaunch: *mut c_void) -> BOOL {
        if !BUSY.load(Ordering::Relaxed) || relaunch.is_null() {
            return NO;
        }
        let copied = unsafe { _Block_copy(relaunch) };
        let old = PENDING_RELAUNCH.with(|p| p.replace(copied));
        if !old.is_null() {
            unsafe { _Block_release(old) };
        }
        YES
    }

    /// `updater:didAbortWithError:`: nothing waits to relaunch any more.
    extern "C" fn aborted(_: &Object, _: Sel, _updater: *mut Object, _error: *mut Object) {
        let old = PENDING_RELAUNCH.with(|p| p.replace(std::ptr::null_mut()));
        if !old.is_null() {
            unsafe { _Block_release(old) };
        }
    }

    fn delegate_class() -> &'static Class {
        static CLASS: OnceLock<usize> = OnceLock::new();
        let class = *CLASS.get_or_init(|| {
            let mut decl = ClassDecl::new("NegsUpdaterDelegate", class!(NSObject)).expect("NegsUpdaterDelegate declared once");
            unsafe {
                decl.add_method(
                    sel!(updater:shouldPostponeRelaunchForUpdate:untilInvokingBlock:),
                    postpone_relaunch as extern "C" fn(&Object, Sel, *mut Object, *mut Object, *mut c_void) -> BOOL,
                );
                decl.add_method(sel!(updater:didAbortWithError:), aborted as extern "C" fn(&Object, Sel, *mut Object, *mut Object));
            }
            decl.register() as *const Class as usize
        });
        unsafe { &*(class as *const Class) }
    }

    fn updater() -> Option<*mut Object> {
        let controller = CONTROLLER.with(Cell::get);
        if controller.is_null() {
            return None;
        }
        let updater: *mut Object = unsafe { msg_send![controller, updater] };
        (!updater.is_null()).then_some(updater)
    }

    /// Starts Sparkle once. `automatic`, when given, is the Settings choice;
    /// otherwise Sparkle keeps the one it stored.
    fn ensure_started(automatic: Option<bool>) -> bool {
        if !CONTROLLER.with(Cell::get).is_null() {
            return true;
        }
        if STOPPED.load(Ordering::Relaxed) || !configured() {
            return false;
        }
        let Some(path) = framework().and_then(|p| CString::new(p.into_os_string().into_encoded_bytes()).ok()) else { return false };
        if unsafe { dlopen(path.as_ptr(), RTLD_NOW) }.is_null() {
            return false;
        }
        let Some(controller_class) = Class::get("SPUStandardUpdaterController") else { return false };
        unsafe {
            // Sparkle holds its delegate weakly: this one lives as long as Negs.
            let delegate: *mut Object = msg_send![delegate_class(), new];
            let controller: *mut Object = msg_send![controller_class, alloc];
            let nil: *mut Object = std::ptr::null_mut();
            let controller: *mut Object = msg_send![controller, initWithStartingUpdater: NO updaterDelegate: delegate userDriverDelegate: nil];
            if controller.is_null() {
                return false;
            }
            CONTROLLER.with(|c| c.set(controller));
            let Some(updater) = updater() else { return false };
            if let Some(on) = automatic {
                let _: () = msg_send![updater, setAutomaticallyChecksForUpdates: if on { YES } else { NO }];
            }
            let mut error: *mut Object = std::ptr::null_mut();
            let started: BOOL = msg_send![updater, startUpdater: &mut error];
            if started == NO {
                eprintln!("Sparkle could not start");
                return false;
            }
        }
        true
    }

    pub fn start(automatic: bool) -> bool {
        ensure_started(Some(automatic))
    }

    pub fn check(with_ui: bool) {
        if !ensure_started(None) || !with_ui {
            return;
        }
        let controller = CONTROLLER.with(Cell::get);
        unsafe {
            let nil: *mut Object = std::ptr::null_mut();
            let _: () = msg_send![controller, checkForUpdates: nil];
        }
    }

    pub fn set_automatic(on: bool) {
        if let Some(updater) = updater() {
            let _: () = unsafe { msg_send![updater, setAutomaticallyChecksForUpdates: if on { YES } else { NO }] };
        }
    }

    pub fn last_check() -> Option<String> {
        let updater = updater()?;
        let date: *mut Object = unsafe { msg_send![updater, lastUpdateCheckDate] };
        if date.is_null() {
            return None;
        }
        let time: f64 = unsafe { msg_send![date, timeIntervalSince1970] };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        Some(super::ago((now - time) as i64))
    }

    /// An export, save or batch running. When it ends, an update that waited
    /// for it relaunches Negs.
    pub fn set_busy(busy: bool) {
        BUSY.store(busy, Ordering::Relaxed);
        if busy {
            return;
        }
        let relaunch = PENDING_RELAUNCH.with(|p| p.replace(std::ptr::null_mut()));
        if !relaunch.is_null() {
            unsafe {
                invoke(relaunch);
                _Block_release(relaunch);
            }
        }
    }

    /// Quitting, or removing the app data: no new update session starts.
    pub fn stop() {
        STOPPED.store(true, Ordering::Relaxed);
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn configured() -> bool {
        false
    }
    pub fn start(_automatic: bool) -> bool {
        false
    }
    pub fn check(_with_ui: bool) {}
    pub fn set_automatic(_on: bool) {}
    pub fn last_check() -> Option<String> {
        None
    }
    pub fn set_busy(_busy: bool) {}
    pub fn stop() {}
}

pub use imp::*;

/// A channel the app listens on for WinSparkle's "quit to install". Sparkle
/// on the Mac quits through `terminate:`, which GPUI's quit handlers see.
pub fn quit_requests() -> Option<async_channel::Receiver<()>> {
    #[cfg(windows)]
    {
        let (tx, rx) = async_channel::bounded(1);
        imp::QUIT.set(tx).ok()?;
        Some(rx)
    }
    #[cfg(not(windows))]
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_feed_and_key_or_nothing() {
        let key = "VGhpcyBpcyAzMiBieXRlcyBsb25nIGtleSBmb3IgZWQ="; // 32 bytes
        assert_eq!(base64_len(key), Some(32));
        assert!(valid_configuration(Some("https://negs.app/appcast.xml"), Some(key)));
        assert!(!valid_configuration(Some("http://negs.app/appcast.xml"), Some(key)));
        assert!(!valid_configuration(Some("https://negs.app/appcast.xml"), None));
        assert!(!valid_configuration(None, Some(key)));
        assert!(!valid_configuration(Some("https://negs.app/a"), Some("short")));
        assert_eq!(base64_len("===="), None);
        assert_eq!(base64_len("a=bc"), None);
        assert!(!configured(), "a local build has no feed");
    }
}
