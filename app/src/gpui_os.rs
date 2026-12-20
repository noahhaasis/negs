//! GPUI's platform for this OS. `gpui_platform::application()` would do the
//! same, but that crate turns on gpui's `windows-manifest`, which clashes with
//! the `negs.manifest` that `build.rs` embeds.

use std::rc::Rc;

/// The app on this OS's platform, without AccessKit (not wired up yet).
pub fn application() -> gpui::Application {
    gpui::Application::new_inaccessible(current())
}

fn current() -> Rc<dyn gpui::Platform> {
    #[cfg(target_os = "macos")]
    return Rc::new(gpui_platform_macos::MacPlatform::new(false));
    #[cfg(target_os = "windows")]
    return Rc::new(
        gpui_platform_windows::WindowsPlatform::new(false).expect("failed to initialise the Windows platform"),
    );
    #[cfg(target_os = "linux")]
    return gpui_platform_linux::current_platform(false);
}
