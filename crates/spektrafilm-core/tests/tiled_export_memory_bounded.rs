//! Under a memory policy (Android's and iOS's `MemoryPolicy` set
//! `SPEKTRAFILM_MAX_PREVIEW_SOURCE_PIXELS`), tiled exports read RAWs through
//! the compact rawler sensor even where Apple RAW is preferred. Its own test
//! binary: it sets a process-wide environment variable.

use spektrafilm_core::tiled_export::ExportSource;
use spektrafilm_io::{InputInterpretation, LensCorrection, RawWhiteBalance};
use std::path::Path;

#[test]
fn memory_policy_keeps_raw_exports_compact() {
    let dng = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/sample/DSC_2498.dng");
    let open = || {
        ExportSource::open_path(&dng, RawWhiteBalance::default(), LensCorrection::default(), &InputInterpretation::default(), 0)
            .unwrap()
            .0
            .kind()
    };
    let desktop = open();
    if spektrafilm_io::raw::prefers_apple_raw() {
        assert_eq!(desktop, "full-f32", "desktop keeps matching whole-frame renders");
    }
    // SAFETY: this test binary runs no other thread that reads the environment.
    unsafe { std::env::set_var("SPEKTRAFILM_MAX_PREVIEW_SOURCE_PIXELS", "4400000") };
    let bounded = open();
    assert_ne!(bounded, "full-f32", "a memory policy reads the compact sensor");
    unsafe { std::env::remove_var("SPEKTRAFILM_MAX_PREVIEW_SOURCE_PIXELS") };
}
