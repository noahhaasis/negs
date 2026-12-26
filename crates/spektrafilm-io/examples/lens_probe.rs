//! The lens corrections Negs finds for RAW files, one line each, to check the
//! lens database's matching (docs/lens-corrections-plan.md):
//!
//!     cargo run --release -p spektrafilm-io --example lens_probe -- FILE…
//!
//! `--names` matches every lens rawler knows by name instead.
use std::path::Path;

use spektrafilm_io::lens;

fn main() {
    lens::database::use_data_folder(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data"));
    let mut files = std::env::args().skip(1).peekable();
    if files.peek().is_some_and(|a| a == "--names") {
        for known in rawler::lens::get_lenses() {
            let found = lens::database::match_name(&known.lens_make, &known.lens_model, known.focal_range.map(|r| r.n as f64 / r.d as f64), known.aperture_range.map(|r| r.n as f64 / r.d as f64));
            println!("{}|{} / {}|{}", known.mount, known.lens_make, known.lens_model, found);
        }
        return;
    }
    for file in files {
        let path = Path::new(&file);
        let meta = spektrafilm_io::metadata::read_metadata(path).unwrap_or_default();
        let ratio = |r: Option<rawler::formats::tiff::Rational>| r.map_or(0.0, |r| r.n as f64 / r.d as f64);
        let found = lens::read_profile(path);
        println!(
            "{}|{}|{}|{} mm f/{}|{}",
            path.file_name().unwrap_or_default().to_string_lossy(),
            meta.model.as_deref().unwrap_or("?"),
            meta.exif.lens_model.as_deref().unwrap_or("-"),
            ratio(meta.exif.focal_length),
            ratio(meta.exif.fnumber),
            found.map_or("none".into(), |p| format!("{} {}", p.source.name(), p.describe())),
        );
    }
}
