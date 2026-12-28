use super::*;

fn database() -> &'static Database {
    static READ: OnceLock<Database> = OnceLock::new();
    READ.get_or_init(|| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/lensfun/lensfun.json");
        Database::parse(&std::fs::read(path).unwrap()).unwrap()
    })
}

fn shot(camera: (&str, &str), lens: (&str, &str), focal: f64, aperture: f64) -> Shot {
    Shot {
        cameras: vec![(camera.0.into(), camera.1.into())],
        lenses: vec![((!lens.0.is_empty()).then(|| lens.0.into()), lens.1.into())],
        focal,
        aperture: Some(aperture),
        ..Default::default()
    }
}

const Z6: (&str, &str) = ("NIKON CORPORATION", "NIKON Z 6");
const EOS_5D: (&str, &str) = ("Canon", "Canon EOS 5D Mark III");
const D90: (&str, &str) = ("NIKON CORPORATION", "NIKON D90");

pub(in crate::lens) fn wide_zoom() -> Calibration {
    let found = database().find(&shot(Z6, ("", "NIKKOR Z 24-120mm f/4 S"), 24.0, 4.0)).unwrap();
    assert!(found.distortion.is_some() && found.tca.is_some() && found.vignetting.is_some());
    found
}

/// Where the corrected point (x, y), in pixels from the first one's centre,
/// was recorded, for red, green and blue.
fn sources(c: &Calibration, w: f64, h: f64, x: f64, y: f64) -> [f64; 6] {
    let (dx, dy, pitch) = (x - (w - 1.0) / 2.0, y - (h - 1.0) / 2.0, c.pitch(w, h));
    let mut out = [0.0; 6];
    for plane in 0..3 {
        let s = c.source_scale(plane, dx.hypot(dy) * pitch);
        out[plane * 2] = dx * s + (w - 1.0) / 2.0;
        out[plane * 2 + 1] = dy * s + (h - 1.0) / 2.0;
    }
    out
}

/// Numbers from lensfun's own library (commit 4305b300, the database's):
/// `lfModifier` with distortion, TCA and vignetting enabled, on the same lens,
/// settings and picture size.
#[test]
fn corrections_match_the_lensfun_library() {
    type Point = ((f64, f64), [f64; 6], f64);
    let at = |distance, shot: Shot| Shot { distance: Some(distance), ..shot };
    let canon = ("Canon", "EF24-70mm f/2.8L II USM");
    let cases: [(Shot, (f64, f64), [Point; 3]); 5] = [
        // Between calibrated focal lengths and apertures.
        (at(1000.0, shot(Z6, ("NIKON", "NIKKOR Z 24-120mm f/4 S"), 31.0, 4.5)), (6048.0, 4032.0), [
            ((0.0, 0.0), [7.5635, 5.0419, 7.8661, 5.2436, 7.6088, 5.0719], 2.417169),
            ((1512.0, 2016.0), [1504.7823, 2016.0024, 1504.9347, 2016.0023, 1504.8051, 2016.0023], 1.099338),
            ((5443.2, 806.4), [5434.7119, 810.6414, 5434.4697, 810.7623, 5434.6758, 810.6595], 1.416393),
        ]),
        // Close up; fringing with terms that scale with the focal length.
        (at(3.0, shot(EOS_5D, canon, 45.0, 3.2)), (5472.0, 3648.0), [
            ((0.0, 0.0), [-33.8524, -22.5662, -34.1352, -22.7548, -34.0915, -22.7256], 2.885286),
            ((1368.0, 1824.0), [1372.795, 1823.9983, 1372.7876, 1823.9983, 1372.7996, 1823.9983], 1.112785),
            ((4924.8, 729.6), [4929.4473, 727.2778, 4929.5547, 727.2241, 4929.5283, 727.2372], 1.437225),
        ]),
        // A full frame lens on a smaller sensor.
        (at(1000.0, shot(("Canon", "Canon EOS 7D"), canon, 24.0, 2.8)), (6000.0, 4000.0), [
            ((0.0, 0.0), [66.8004, 44.5299, 67.3412, 44.8904, 67.1861, 44.787], 1.406837),
            ((1500.0, 2000.0), [1499.7665, 2000.0001, 1500.0748, 2000.0, 1499.9955, 2000.0], 1.039984),
            ((5400.0, 800.0), [5372.1387, 813.9218, 5371.6748, 814.1537, 5371.8003, 814.091], 1.166817),
        ]),
        // No vignetting data.
        (at(1000.0, shot(D90, ("", "AF-S DX VR Zoom-Nikkor 18-200mm f/3.5-5.6G IF-ED"), 20.0, 3.5)), (4288.0, 2848.0), [
            ((0.0, 0.0), [6.1975, 4.1159, 7.0753, 4.6987, 6.923, 4.5976], 1.0),
            ((1072.0, 1424.0), [1059.3992, 1424.0059, 1059.7211, 1424.0057, 1059.5503, 1424.0059], 1.0),
            ((3859.2, 569.6), [3854.0923, 572.1421, 3853.4951, 572.4393, 3853.697, 572.3388], 1.0),
        ]),
        // A compact's own lens: 4:3, and the poly5 model.
        (at(1000.0, shot(("Canon", "Canon PowerShot G12"), ("", ""), 7.0, 2.8)), (3648.0, 2736.0), [
            ((0.0, 0.0), [67.0709, 50.2987, 67.4694, 50.5975, 66.9809, 50.2313], 1.0),
            ((912.0, 1368.0), [919.8578, 1367.9957, 920.4164, 1367.9954, 920.1616, 1367.9955], 1.0),
            ((3283.2, 547.2), [3245.7251, 568.2595, 3245.1021, 568.6096, 3245.5005, 568.3857], 1.0),
        ]),
    ];
    for (shot, (w, h), points) in cases {
        let found = database().find(&shot).unwrap_or_else(|| panic!("no profile for {shot:?}"));
        for ((x, y), want, gain) in points {
            let got = sources(&found, w, h, x, y);
            let off = got.iter().zip(want).map(|(g, w)| (g - w).abs()).fold(0.0, f64::max);
            assert!(off < 0.05, "{} at ({x}, {y}): {got:?}, lensfun {want:?}", found.name);
            let r = (x - (w - 1.0) / 2.0).hypot(y - (h - 1.0) / 2.0) * found.pitch(w, h);
            assert!((found.gain(r) / gain - 1.0).abs() < 2e-3, "{} at ({x}, {y}): gain {}, lensfun {gain}", found.name, found.gain(r));
        }
    }
}

/// The name of the lens found for a photograph with `lens`.
fn lens(camera: (&str, &str), lens: (&str, &str), focal: f64) -> Option<String> {
    database().find(&shot(camera, lens, focal, 5.6)).map(|c| c.name)
}

#[test]
fn a_lens_is_found_under_the_names_files_use() {
    for (camera, name, focal, want) in [
        (Z6, ("NIKON", "NIKKOR Z 28mm f/2.8"), 28.0, "Nikkor Z 28mm f/2.8"),
        (Z6, ("", "Nokton 58mm F1.4 SLII"), 58.0, "Nokton 58mm F1.4 SLII"),
        (D90, ("Nikon", "AF-S Nikkor 50mm f/1.8G"), 50.0, "50mm f/1.8G"),
        (D90, ("Tamron", "SP 85mm f/1.8 Di VC USD (F016)"), 85.0, "85mm f/1.8 Di VC USD F016"),
        (EOS_5D, ("", "EF85mm f/1.8 USM"), 85.0, "EF 85mm f/1.8 USM"),
        (EOS_5D, ("Sigma", "50mm F1.4 DG HSM | A"), 50.0, "50mm f/1.4 DG HSM"),
        (EOS_5D, ("", "TAMRON SP 70-200mm F/2.8 Di VC USD A009"), 100.0, "70-200mm f/2.8 Di VC USD"),
    ] {
        let found = lens(camera, name, focal).unwrap_or_else(|| panic!("nothing for {name:?}"));
        assert!(found.contains(want), "{name:?} became {found}");
    }
}

/// A wrong profile is worse than none.
#[test]
fn a_similar_lens_is_not_the_lens() {
    for (camera, name, focal) in [
        // Only a focal length: any maker's.
        (D90, ("", "50.0 mm f/1.8"), 50.0),
        (EOS_5D, ("Canon", "35mm"), 35.0),
        (EOS_5D, ("", ""), 35.0),
        // Lenses the database lacks, next to ones it has.
        (EOS_5D, ("Canon", "EF 35mm f/1.4L II USM"), 35.0),
        (EOS_5D, ("Canon", "EF 70-200mm f/2.8L IS III USM"), 100.0),
        (D90, ("Nikon", "AF Nikkor 85mm f/1.4D IF"), 85.0),
        (EOS_5D, ("Sigma", "150-600mm f/5-6.3 DG OS HSM | S"), 200.0),
        // A teleconverter changes the glass.
        (EOS_5D, ("Canon", "EF 70-200mm f/4L IS USM + 2x"), 300.0),
        // A prime can't have been at another focal length.
        (EOS_5D, ("", "EF85mm f/1.8 USM"), 120.0),
        // Another maker's lens of the same name.
        (EOS_5D, ("Pentax", "EF85mm f/1.8 USM"), 85.0),
    ] {
        assert_eq!(lens(camera, name, focal), None, "{name:?}");
    }
}

/// Calibrations made on a small sensor say nothing about the rest of a large
/// one.
#[test]
fn a_crop_calibration_is_not_stretched_over_a_larger_sensor() {
    let dx = ("Nikon", "AF-S DX VR Zoom-Nikkor 18-200mm f/3.5-5.6G IF-ED");
    assert!(lens(D90, dx, 35.0).is_some());
    assert_eq!(lens(Z6, dx, 35.0), None);
    // In the camera's DX mode it is used for the frame it was made on.
    let mode = Shot { focal_35mm: 52.0, ..shot(Z6, dx, 35.0, 2.0) };
    let found = database().find(&mode).unwrap();
    assert!((found.crop / 1.5 - 1.0).abs() < 0.05, "{}", found.crop);
}

#[test]
fn the_frame_is_the_cameras_or_what_its_35mm_length_says() {
    let said = |focal, focal_35mm| Shot { focal, focal_35mm, ..Default::default() };
    assert_eq!(photo_crop(Some(1.53), &said(50.0, 75.0)), Some(1.53));
    assert_eq!(photo_crop(Some(1.0), &said(50.0, 0.0)), Some(1.0));
    assert_eq!(photo_crop(Some(1.0), &said(24.0, 36.0)), Some(1.5));
    assert_eq!(photo_crop(None, &said(50.0, 75.0)), Some(1.5));
    assert_eq!(photo_crop(None, &said(50.0, 100.0)), Some(2.0));
    assert_eq!(photo_crop(None, &said(50.0, 0.0)), None);
}

/// 16:9 and 1:1 pictures are parts of the sensor's.
#[test]
fn another_shape_is_a_part_of_the_sensor() {
    let c = database().find(&shot(Z6, ("Nikon", "Nikkor Z 28mm f/2.8"), 28.0, 5.6)).unwrap();
    let whole = c.pitch(6000.0, 4000.0);
    assert!((c.pitch(3000.0, 2000.0) / whole - 2.0).abs() < 1e-9);
    assert!((c.pitch(4000.0, 4000.0) / whole - 1.0).abs() < 1e-9);
    assert!((c.pitch(6000.0, 3375.0) / whole - 1.0).abs() < 1e-9);
}

/// A little-endian DNG of one IFD with these (tag, value) shorts.
fn dng(tags: &[(u16, u32)]) -> RawSource {
    let mut entries = tags.to_vec();
    entries.push((50706, 0x0000_0401));
    entries.sort();
    let mut b = b"II\x2a\0\x08\0\0\0".to_vec();
    b.extend((entries.len() as u16).to_le_bytes());
    for (tag, value) in entries {
        b.extend(tag.to_le_bytes());
        b.extend((if tag == 50706 { 1u16 } else { 4 }).to_le_bytes());
        b.extend((if tag == 50706 { 4u32 } else { 1 }).to_le_bytes());
        b.extend(value.to_le_bytes());
    }
    b.extend([0; 4]);
    RawSource::new_from_slice(&b)
}

/// DxO's and phones' finished DNGs may be corrected already; Adobe's Enhance
/// leaves the lens as it was.
#[test]
fn a_finished_dng_is_left_alone() {
    assert!(baked_in(&dng(&[(262, 34892)])));
    assert!(!baked_in(&dng(&[(262, 32803)])));
    assert!(!baked_in(&dng(&[(262, 34892), (0xC7EE, 1)])));
}

#[test]
fn every_entry_has_models_the_reader_knows() {
    for lens in &database().data.lenses {
        for terms in lens.distortion.iter() {
            let row = &terms.rows[0][1..];
            let zero = row.iter().all(|&v| v == 0.0);
            assert!(zero || Distortion::new(&terms.model, row, 1.0).is_some(), "{:?}", lens.models);
        }
        for terms in lens.tca.iter() {
            let row = &terms.rows[0][1..];
            let none = Tca::new(&terms.model, row, 1.0).is_none();
            assert!(!none || row.iter().all(|&v| v == 0.0 || v == 1.0), "{:?}", lens.models);
        }
    }
}

const ZF: (&str, &str) = ("NIKON CORPORATION", "NIKON Z f");
const NOKTON: &str = "Voigtl\u{e4}nder Nokton 28mm F1.5 Aspherical";

/// A lens without contacts, picked by hand: by the name its camera's owner
/// gave it the database has none.
#[test]
fn a_lens_is_picked_by_hand() {
    let shot = shot(ZF, ("", "THYPOCH 28"), 28.0, 1.4);
    assert_eq!(database().find(&shot), None);
    let found = database().find_chosen(&shot, NOKTON).unwrap();
    assert_eq!(found.name, NOKTON);
    let corner = FULL_FRAME / 2.0;
    assert!((found.vignetting.unwrap().gain(corner).log2() - 2.66).abs() < 0.05);
    assert!((found.distortion.unwrap().scale(corner) - 1.0 + 0.0087).abs() < 2e-3);
    // Under a name from another version of the database.
    assert_eq!(database().find_chosen(&shot, "Voigtlander Nokton 28mm F1.5 Aspherical").unwrap().name, NOKTON);
    assert_eq!(database().find_chosen(&shot, "Thypoch Simera 28mm f/1.4"), None);
}

/// A file with no focal length and no aperture: a prime says the first
/// itself, the rest has to be said.
#[test]
fn a_picked_lens_works_without_what_the_file_lacks() {
    let bare = Shot { focal: 0.0, aperture: None, lenses: Vec::new(), ..shot(ZF, ("", ""), 0.0, 1.0) };
    assert_eq!(database().find(&bare), None);
    let prime = database().find_chosen(&bare, NOKTON).unwrap();
    assert!(prime.distortion.is_some() && prime.vignetting.is_none());
    let set = |focal, aperture| bare.clone().completed(Set { focal, aperture });
    assert!(database().find_chosen(&set(0.0, 2.8), NOKTON).unwrap().vignetting.is_some());
    let zoom = database().find(&shot(Z6, ("", "NIKKOR Z 24-120mm f/4 S"), 24.0, 4.0)).unwrap();
    assert_eq!(database().find_chosen(&bare, &zoom.name), None);
    let picked = database().find_chosen(&set(24.0, 4.0), &zoom.name).unwrap();
    assert_eq!((picked.distortion, picked.vignetting), (zoom.distortion, zoom.vignetting));
    // What the file says goes before what was set.
    let said = shot(ZF, ("", ""), 28.0, 1.4).completed(Set { focal: 50.0, aperture: 8.0 });
    assert_eq!((said.focal, said.aperture), (28.0, Some(1.4)));
}

#[test]
fn the_lenses_to_pick_from_start_with_the_likest() {
    let thypoch = shot(ZF, ("", "THYPOCH 28"), 28.0, 1.4);
    let mut choices = database().choices(&thypoch);
    choices.sort_by(|a, b| a.unlike.total_cmp(&b.unlike));
    let first: Vec<&str> = choices.iter().take(2).map(|c| c.name.as_str()).collect();
    assert_eq!(first, ["Sigma 28mm F1.4 DG HSM | Art", NOKTON]);
    let nokton = &choices[1];
    assert!(!nokton.zoom() && nokton.widest == Some(1.5) && nokton.at == 1.4);
    let details = Details::of(&database().called(NOKTON));
    assert!(!details.zoom() && details.widest == Some(1.5) && details.focals == [28.0] && details.distortion && details.vignetting);
    assert!((nokton.vignetting.unwrap() - 2.66).abs() < 0.05 && nokton.distortion.unwrap() < 0.0);
    // Every one offered corrects the photograph, under the name it has here.
    for choice in &choices {
        let found = database().find_chosen(&thypoch, &choice.name).unwrap_or_else(|| panic!("{} corrects nothing", choice.name));
        assert_eq!(found.name, choice.name);
    }
    // A picture from a small sensor isn't stretched over a large one.
    assert!(!choices.iter().any(|c| c.name.contains("AF-S DX")));
    let bare = Shot { focal: 0.0, aperture: None, lenses: Vec::new(), ..thypoch };
    let choices = database().choices(&bare);
    let named = |part: &str| choices.iter().find(|c| c.name.contains(part)).unwrap();
    assert_eq!((named("Nokton 28mm").at, named("Nokton 28mm").vignetting.is_some()), (1.5, true));
    let zoom = named("Z 24-120mm");
    assert!(zoom.zoom() && zoom.distortion.is_none());
    assert!(Details::of(&database().called(&zoom.name)).focals.len() > 2);
}
