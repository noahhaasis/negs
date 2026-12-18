//! A contact sheet from a folder of developed JPEGs, for looking at:
//! `cargo run --release --example sheet -- FOLDER OUT.pdf [a4|letter] [actual|roll] [black|white] [pdf|jpeg]`.
//! Frames are named by their files; every fifth is picked, every seventh
//! rejected, so the marks show.
use negs_sheet::*;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let folder = std::path::Path::new(&args[1]);
    let out = std::path::Path::new(&args[2]);
    let has = |w: &str| args.iter().skip(3).any(|a| a == w);
    let options = Options {
        paper: if has("letter") { Paper::Letter } else { Paper::A4 },
        size: if has("roll") { FrameSize::Roll } else { FrameSize::Actual },
        ground: if has("white") { Ground::White } else { Ground::Black },
        format: if has("jpeg") { Format::Jpeg } else { Format::Pdf },
        ..Options::default()
    };
    let mut files: Vec<_> = std::fs::read_dir(folder)?.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e == "jpg")).collect();
    files.sort();
    let frames: Vec<Frame> = files
        .iter()
        .take(std::env::var("FRAMES").ok().and_then(|n| n.parse().ok()).unwrap_or(36))
        .enumerate()
        .map(|(i, path)| {
            let jpeg = std::fs::read(path).unwrap();
            let (width, height) = image::ImageReader::new(std::io::Cursor::new(&jpeg)).with_guessed_format().unwrap().into_dimensions().unwrap();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let name = match i {
                4 => "京都・夜の路地_0042.ARW".into(),
                9 => "🌊 beach day – final final (2).CR2".into(),
                _ => name,
            };
            Frame {
                name,
                film_name: "Kodak Portra 400".into(),
                edge: "KODAK PORTRA 400".into(),
                flag: if i % 5 == 2 { Some(Flag::Pick) } else if i % 7 == 5 { Some(Flag::Reject) } else { None },
                stars: [0, 3, 0, 5, 1, 0, 2][i % 7],
                jpeg,
                width,
                height,
                ..Frame::default()
            }
        })
        .collect();
    let heading = Heading { title: folder.file_name().unwrap().to_string_lossy().into_owned(), date: "17 December 2026".into() };
    let start = std::time::Instant::now();
    let fonts = Fonts::new(true);
    let loaded = start.elapsed();
    match render(&frames, &heading, &options, &fonts, &|| false)? {
        Output::Pdf(bytes) => std::fs::write(out, bytes)?,
        Output::Jpegs(pages) => {
            for (i, page) in pages.iter().enumerate() {
                std::fs::write(out.with_extension(format!("{}.jpg", i + 1)), page)?;
            }
        }
    }
    eprintln!("{} frames: fonts {:?}, sheet {:?}", frames.len(), loaded, start.elapsed() - loaded);
    Ok(())
}
