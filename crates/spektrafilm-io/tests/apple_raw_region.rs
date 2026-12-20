//! `AppleRawRegion` reads the frame `AppleRawDecoder` develops, a region at a
//! time: tiled exports from it must match whole-frame Apple renders. Needs
//! Core Image rendering, so it runs on macOS outside a sandbox.
#![cfg(all(target_os = "macos", feature = "apple-raw"))]

use spektrafilm_io::raw::{AppleRawRegion, RawDecodeOptions, RawDecoderPreference, decode_raw};
use spektrafilm_io::{LensCorrection, RawWhiteBalance, RawWhiteBalanceMode};
use std::path::Path;

fn sample() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/sample/DSC_2498.dng")
}

fn compare(wb: RawWhiteBalance) {
    let whole = decode_raw(
        &sample(),
        RawDecodeOptions { white_balance: wb, ..RawDecodeOptions::default() },
        RawDecoderPreference::Apple,
    )
    .unwrap()
    .image;
    let region = AppleRawRegion::open(&sample(), wb, LensCorrection::default()).unwrap();
    assert_eq!(region.full_size(), (whole.width, whole.height));
    let (w, h) = (whole.width, whole.height);
    // Interior, top-left corner, bottom-right corner, an odd size.
    for (x, y, tw, th) in [(311, 517, 640, 480), (0, 0, 257, 129), (w - 300, h - 200, 300, 200), (1, 2, 3, 5)] {
        let tile = region.extract_rect(x, y, tw, th).unwrap();
        let mut worst = 0.0f64;
        for ty in 0..th {
            for tx in 0..tw {
                for c in 0..3 {
                    let a = tile.data[((ty * tw + tx) * 3 + c) as usize] as f64;
                    let b = whole.data[(((y + ty) * w + x + tx) * 3 + c) as usize] as f64;
                    worst = worst.max((a - b).abs());
                }
            }
        }
        assert!(worst <= 1e-5, "tile {x},{y} {tw}×{th} differs from the whole frame by {worst}");
    }
    // Past the edge, the edge pixel repeats.
    let tile = region.extract_rect(w - 2, h - 2, 4, 4).unwrap();
    let edge = &whole.data[(((h - 1) * w + w - 1) * 3) as usize..][..3];
    assert_eq!(&tile.data[((3 * 4 + 3) * 3) as usize..][..3], edge);
}

#[test]
fn regions_match_the_whole_frame_as_shot() {
    compare(RawWhiteBalance::default());
}

#[test]
fn regions_match_the_whole_frame_with_white_balance() {
    let mut wb = RawWhiteBalance::default();
    wb.mode = RawWhiteBalanceMode::Tungsten;
    compare(wb);
}
