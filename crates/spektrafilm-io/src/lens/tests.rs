use super::vendor::{fuji_radial, olympus_radial, panasonic_radial, sony_radial};
use super::*;

fn opcode_list(ops: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut b = (ops.len() as u32).to_be_bytes().to_vec();
    for (id, body) in ops {
        for v in [*id, 0x0103_0000, 0, body.len() as u32] {
            b.extend(v.to_be_bytes());
        }
        b.extend(body);
    }
    b
}

fn doubles(v: &[f64]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

fn warp_body(planes: &[[f64; 6]], centre: (f64, f64)) -> Vec<u8> {
    let mut b = (planes.len() as u32).to_be_bytes().to_vec();
    for p in planes {
        b.extend(doubles(p));
    }
    b.extend(doubles(&[centre.0, centre.1]));
    b
}

fn dng_profile(bytes: &[u8]) -> Profile {
    Profile { source: Source::Dng, model: Model::Dng(dng::parse(bytes).unwrap()), amounts: Amounts::ALL, chosen: false }
}

/// A DNG's: each plane its own warp, off centre, and vignetting.
pub(crate) fn warp_and_vignette() -> Profile {
    let planes = [
        [0.99, -0.05, 0.01, 0.0, 0.001, 0.0],
        [0.99, -0.04, 0.01, 0.0, 0.0, 0.002],
        [0.99, -0.03, 0.01, 0.0, 0.0, 0.0],
    ];
    let vignette = doubles(&[0.3, 0.1, 0.0, 0.0, 0.0, 0.5, 0.5]);
    dng_profile(&opcode_list(&[(3, vignette), (1, warp_body(&planes, (0.48, 0.53)))]))
}

/// The database's, for a zoom at its wide end.
pub(crate) fn calibrated() -> Profile {
    Profile { source: Source::Lensfun, model: Model::Calibrated(database::tests::wide_zoom()), amounts: Amounts::ALL, chosen: false }
}

/// Distortion and vignetting each in the amount asked for, colour fringing
/// always; all of both is the profile as it was, to the bit.
#[test]
fn a_profile_is_applied_in_part() {
    let (w, h) = (6000.0, 4000.0);
    let whole = calibrated();
    let with = |distortion, vignetting| {
        let set = LensCorrection { distortion, vignetting, ..LensCorrection::ON };
        Profile { amounts: Amounts::of(set), ..whole.clone() }
    };
    let (all, none, half) = (with(100.0, 100.0), with(0.0, 0.0), with(50.0, 50.0));
    assert!(matches!(Prepared::new(&all, w, h, None), Prepared::Calibrated { .. }));
    assert!(none.warps() && !none.vignettes(), "the fringes are still corrected");
    assert!(!none.clone().monochrome().warps());
    let [all, none, half] = [&all, &none, &half].map(|p| Prepared::new(p, w, h, None));
    for (x, y) in [(3000.5, 2000.5), (10.0, 20.0), (4321.0, 1234.0), (5990.0, 60.0)] {
        assert!((half.gain(x, y).log2() * 2.0 - all.gain(x, y).log2()).abs() < 1e-9);
        let (a, n, p) = (all.sources(x, y), none.sources(x, y), half.sources(x, y));
        assert!((n[1].0 - x).abs() < 1e-9 && (n[1].1 - y).abs() < 1e-9, "green stays");
        assert!((p[1].0 - (x + a[1].0) / 2.0).abs() < 1e-9);
        for plane in [0, 2] {
            assert!((n[plane].0 - x - (a[plane].0 - a[1].0)).abs() < 1e-9);
            assert_eq!(p[plane], half.source(plane, x, y));
        }
    }
    // What a file can't mean.
    assert_eq!(with(f32::NAN, 900.0).amounts, Amounts { distortion: 1.0, vignetting: 2.0 });
}

/// The table the GPU corrects with against the model it was made from, all
/// over the picture.
#[test]
fn a_table_is_the_profile() {
    let sony = Profile {
        source: Source::Sony,
        model: Model::Radial(Radial {
            knots_dist: vec![0.0, 0.3, 0.7, 1.0],
            cor: [vec![1.0, 1.002, 0.99, 0.97], vec![1.0, 1.001, 0.991, 0.972], vec![1.0, 1.0, 0.992, 0.974]],
            knots_vig: vec![0.0, 0.5, 1.0],
            vig: vec![1.0, 0.9, 0.5],
        }),
        amounts: Amounts::ALL,
        chosen: false,
    };
    let round = [[0.99, -0.05, 0.01, 0.0, 0.0, 0.0], [0.99, -0.04, 0.01, 0.0, 0.0, 0.0], [0.99, -0.03, 0.01, 0.0, 0.0, 0.0]];
    let dng = dng_profile(&opcode_list(&[(1, warp_body(&round, (0.48, 0.53)))]));
    let (w, h) = (6000usize, 4000usize);
    let half = Amounts { distortion: 0.5, vignetting: 1.5 };
    let partly = [Profile { amounts: half, ..sony.clone() }, Profile { amounts: half, ..dng.clone() }, Profile { amounts: half, ..calibrated() }];
    for profile in [sony, dng, calibrated()].into_iter().chain(partly) {
        let table = profile.table((w, h), None).unwrap();
        let lens = Prepared::new(&profile, w as f64, h as f64, None);
        assert_eq!(table.zoom, fill_zoom(&lens, w as f64, h as f64, profile.least_zoom()));
        let entry = |r: f64| {
            let at = r / table.reach * (table.entries.len() - 1) as f64;
            let (i, t) = (at as usize, at.fract());
            assert!(i + 1 < table.entries.len(), "past the table at {r}");
            std::array::from_fn::<f64, 4, _>(|k| table.entries[i][k] as f64 * (1.0 - t) + table.entries[i + 1][k] as f64 * t)
        };
        for y in (0..=h).step_by(200) {
            for x in (0..=w).step_by(200) {
                let (x, y) = (w as f64 / 2.0 + (x as f64 - w as f64 / 2.0) / table.zoom, h as f64 / 2.0 + (y as f64 - h as f64 / 2.0) / table.zoom);
                let (dx, dy) = (x - table.centre.0, y - table.centre.1);
                let scale = entry(dx.hypot(dy));
                for (plane, (sx, sy)) in lens.sources(x, y).into_iter().enumerate() {
                    assert_eq!((sx, sy), lens.source(plane, x, y));
                    let off = (table.centre.0 + dx * scale[plane] - sx).hypot(table.centre.1 + dy * scale[plane] - sy);
                    assert!(off < 0.01, "{:?} plane {plane} at {x},{y}: {off} px", profile.source);
                }
                let gain = lens.gain(x, y);
                assert!((entry(dx.hypot(dy))[3] / gain - 1.0).abs() < 1e-3, "{:?} gain at {x},{y}", profile.source);
            }
        }
    }
    assert!(warp_and_vignette().table((w, h), None).is_none(), "not round");
}

#[test]
fn spline_is_linear_between_knots_and_constant_outside() {
    let (x, y) = ([0.0, 0.5, 1.0], [1.0, 2.0, 4.0]);
    assert_eq!(spline(&x, &y, -1.0), 1.0);
    assert_eq!(spline(&x, &y, 0.25), 1.5);
    assert_eq!(spline(&x, &y, 0.75), 3.0);
    assert_eq!(spline(&x, &y, 2.0), 4.0);
}

#[test]
fn dng_opcodes_parse_and_skip_unknown_ones() {
    let warp = [1.0, -0.05, 0.01, 0.0, 0.001, -0.002];
    let bytes = opcode_list(&[
        (4, vec![0; 8]),
        (1, warp_body(&[warp], (0.5, 0.5))),
        (3, doubles(&[-0.2, 0.05, 0.0, 0.0, 0.0, 0.4, 0.6])),
    ]);
    let ops = dng::parse(&bytes).unwrap();
    assert_eq!(ops.warp.as_ref().unwrap().planes, vec![warp]);
    assert_eq!(ops.vignettes[0].centre, (0.4, 0.6));
    // Identity warps and empty vignettes are not corrections.
    let identity = opcode_list(&[(1, warp_body(&[[1.0, 0.0, 0.0, 0.0, 0.0, 0.0]], (0.5, 0.5)))]);
    assert!(dng::parse(&identity).is_none());
    // Truncated data is rejected, not read past.
    assert!(dng::parse(&bytes[..bytes.len() - 3]).is_none());
}

#[test]
fn dng_warp_maps_points_as_the_specification_says() {
    // 200 x 100 area, centre in the middle: m is the half diagonal.
    let k = [0.98, -0.05, 0.0, 0.0, 0.002, -0.001];
    let p = dng_profile(&opcode_list(&[(1, warp_body(&[k], (0.5, 0.5)))]));
    let lens = Prepared::new(&p, 200.0, 100.0, None);
    let m = 100f64.hypot(50.0);
    let (x, y) = (180.0, 20.0);
    let (dx, dy) = ((x - 100.0) / m, (y - 50.0) / m);
    let r2 = dx * dx + dy * dy;
    let f = k[0] + k[1] * r2;
    let want_x = 100.0 + m * (f * dx + k[4] * 2.0 * dx * dy + k[5] * (r2 + 2.0 * dx * dx));
    let want_y = 50.0 + m * (f * dy + k[5] * 2.0 * dx * dy + k[4] * (r2 + 2.0 * dy * dy));
    let (sx, sy) = lens.source(1, x, y);
    assert!((sx - want_x).abs() < 1e-9 && (sy - want_y).abs() < 1e-9);
    // One plane applies to all three.
    assert_eq!(lens.source(0, x, y), lens.source(2, x, y));
}

#[test]
fn dng_area_offsets_the_optical_centre() {
    // The developed image starts 10 px into a 220 x 120 active area.
    let k = [0.95, 0.0, 0.0, 0.0, 0.0, 0.0];
    let p = dng_profile(&opcode_list(&[(1, warp_body(&[k], (0.5, 0.5)))]));
    let lens = Prepared::new(&p, 200.0, 100.0, Some([-10.0, -10.0, 220.0, 120.0]));
    // The area centre (100, 50) in image pixels stays fixed.
    assert_eq!(lens.source(1, 100.0, 50.0), (100.0, 50.0));
}

#[test]
fn dng_vignette_gain_at_the_corner_is_the_polynomial() {
    let k = [0.3, 0.1, 0.0, 0.0, 0.0];
    let mut body = doubles(&k);
    body.extend(doubles(&[0.5, 0.5]));
    let p = dng_profile(&opcode_list(&[(3, body)]));
    let lens = Prepared::new(&p, 200.0, 100.0, None);
    assert!((lens.gain(0.0, 0.0) - 1.4).abs() < 1e-12);
    assert_eq!(lens.gain(100.0, 50.0), 1.0);
    assert!(!p.warps());
}

/// A DNG's vignetting in `OpcodeList2`, `OpcodeList3` and both: the gains
/// multiply, and a warp in list 2 is left alone.
#[test]
fn dng_vignetting_of_both_lists_is_corrected() {
    let vignette = |k: f64| (3, doubles(&[k, 0.0, 0.0, 0.0, 0.0, 0.5, 0.5]));
    let warp = || (1, warp_body(&[[0.95, 0.0, 0.0, 0.0, 0.0, 0.0]], (0.5, 0.5)));
    let early = || dng::early_vignette(dng::parse(&opcode_list(&[warp(), vignette(0.3)])).unwrap());
    let late = |ops: &[(u32, Vec<u8>)]| Some(dng_profile(&opcode_list(ops)));
    let corner = |p: &Profile| Prepared::new(p, 200.0, 100.0, None).gain(0.0, 0.0);
    let unasked = || -> Option<Profile> { panic!("the file's own corrections go first") };

    let list3 = choose(late(&[vignette(0.5), warp()]), None, unasked).unwrap();
    assert!(list3.warps() && (corner(&list3) - 1.5).abs() < 1e-12);
    let warp_and_list2 = choose(late(&[warp()]), early(), unasked).unwrap();
    assert!(warp_and_list2.warps() && (corner(&warp_and_list2) - 1.3).abs() < 1e-12);
    let both = choose(late(&[vignette(0.5)]), early(), unasked).unwrap();
    assert!(!both.warps() && (corner(&both) - 1.95).abs() < 1e-12);
    assert_eq!(both.table((200, 100), None).unwrap().centre, (100.0, 50.0));
    assert!(both.after_apple().is_none(), "Apple corrects both");

    let list2 = choose(None, early(), || None).unwrap();
    assert_eq!((list2.source, list2.warps()), (Source::Dng, false));
    assert!((corner(&list2) - 1.3).abs() < 1e-12);
    // The database's may have the distortion too.
    assert_eq!(choose(None, early(), || Some(calibrated())).unwrap().source, Source::Lensfun);
    assert!(choose(None, None, || None).is_none());
}

fn constant(w: u32, h: u32, rgb: [f32; 3]) -> ImageBuf {
    let data = (0..w * h).flat_map(|_| rgb.map(from_f32)).collect();
    ImageBuf::from_data(w, h, data)
}

#[test]
fn warps_keep_a_flat_field_flat_and_fill_the_frame() {
    // Barrel correction with lateral CA: every output pixel samples real
    // data, so a constant image stays constant (no black corners, weights
    // sum to one).
    let planes = [
        [1.0, 0.08, 0.0, 0.0, 0.0, 0.0],
        [1.0, 0.07, 0.0, 0.0, 0.0, 0.0],
        [1.0, 0.06, 0.0, 0.0, 0.0, 0.0],
    ];
    let p = dng_profile(&opcode_list(&[(1, warp_body(&planes, (0.5, 0.5)))]));
    let mut img = constant(64, 48, [0.2, 1.5, -0.1]);
    apply(&mut img, &p, None);
    for px in img.data.chunks_exact(3) {
        for (v, want) in px.iter().zip([0.2, 1.5, -0.1]) {
            assert!((to_f32(*v) - want).abs() < 1e-5, "{v} vs {want}");
        }
    }
    let lens = Prepared::new(&p, 64.0, 48.0, None);
    assert!(fill_zoom(&lens, 64.0, 48.0, 1.0) > 1.0);
}

#[test]
fn vignette_only_profiles_do_not_resample() {
    let mut body = doubles(&[1.0, 0.0, 0.0, 0.0, 0.0]);
    body.extend(doubles(&[0.5, 0.5]));
    let p = dng_profile(&opcode_list(&[(3, body)]));
    // A single bright pixel stays where it is.
    let mut img = constant(9, 9, [0.0; 3]);
    img.set(2, 3, [from_f32(1.0); 3]);
    apply(&mut img, &p, None);
    let lit: Vec<_> = (0..81).filter(|i| to_f32(img.data[i * 3]) != 0.0).collect();
    assert_eq!(lit, vec![3 * 9 + 2]);
    assert!(to_f32(img.data[(3 * 9 + 2) * 3]) > 1.0);
}

/// Values from a Sony ARW (`DSC09488.ARW`).
#[test]
fn sony_coefficients_follow_darktable() {
    let dist = [16., -2., 0., 2., 4., 6., 9., 12., 13., 14., 13., 10., 2., -10., -28., -52., -84.];
    let ca = [
        32., -640., -512., -384., -256., -256., -256., -256., -128., -128., -128., -128., -128., -128., 0., 0., 0.,
        -1024., -768., -640., -512., -512., -512., -640., -512., -512., -512., -512., -512., -512., -512., -512., -384.,
    ];
    let vig = [16., 0., 96., 448., 1024., 1744., 2560., 3472., 4432., 5424., 6432., 7440., 8432., 9424., 10400., 11344., 12256.];
    let r = sony_radial(&dist, &ca, &vig).unwrap();
    assert_eq!(r.knots_dist[0], 0.5 / 15.0);
    assert_eq!(r.cor[1][15], 1.0 - 84.0 / 16384.0);
    assert_eq!(r.cor[0][0], (1.0 - 2.0 / 16384.0) * (1.0 - 640.0 / 2097152.0));
    // No vignetting correction at the centre; about +0.9 EV in the corner.
    assert_eq!(r.vig[0], 1.0);
    let corner_ev = -r.vig[15].log2();
    assert!((0.85..0.95).contains(&corner_ev), "{corner_ev}");
    // Mismatched counts are not Sony data.
    assert!(sony_radial(&dist, &ca[..20], &vig).is_none());
}

/// Values from a Fujifilm X100V RAF: vignetting and CA, no distortion.
#[test]
fn fujifilm_coefficients_follow_darktable() {
    let knots = [502., 710., 870., 1004., 1123., 1230., 1328., 1420., 1506.].map(|k| k / 1420.0);
    let mut dist = vec![416.5];
    dist.extend(knots);
    dist.extend([0.0; 9]);
    let mut vig = vec![416.5];
    vig.extend(knots);
    vig.extend([95.7, 93.7, 91.9, 90.0, 87.9, 85.3, 82.0, 79.5, 69.6]);
    let mut ca = vec![416.5];
    ca.extend(knots);
    ca.extend([48., 42., 38., 32., 26., 22., 18., 12., 12.].map(|v| v / 65536.0));
    ca.extend([-28., -24., -14., -6., 2., 10., 16., 24., 24.].map(|v| v / 65536.0));
    ca.push(416.5);
    let r = fuji_radial(&dist, &ca, &vig).unwrap();
    // A knot without correction is added at the centre.
    assert_eq!((r.knots_vig[0], r.vig[0]), (0.0, 1.0));
    assert!((r.vig[1] - 0.957).abs() < 1e-12);
    // No distortion: green is unmoved, red and blue scale by their CA.
    assert!(r.cor[1].iter().all(|&m| m == 1.0));
    assert!(r.cor[0][15] > 1.0 && r.cor[2][15] > 1.0);
    assert!(fuji_radial(&dist[..18], &ca, &vig).is_none());
}

/// `DistortionInfo` from a Panasonic RW2 (`6269228880.rw2`).
#[test]
fn panasonic_distortion_follows_darktable() {
    let v: [i16; 16] = [-10583, -3487, 1, 642, 252, -12, 335, -1535, 2150, 616, 344, 428, 3605, 1116, 31400, -4762];
    let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
    let r = panasonic_radial(&bytes).unwrap();
    assert_eq!(r.cor[1][0], 1.0);
    // a, b, c > 0: barrel; the source radius shrinks toward the corner.
    let corner = r.cor[1][15];
    let (scale, a, b, c) = (1.0 / (1.0 - 12.0 / 32768.0), 2150.0 / 32768.0, 252.0 / 32768.0, 428.0 / 32768.0);
    let rd = corner;
    let ru = rd + scale * (a * rd.powi(3) + b * rd.powi(5) + c * rd.powi(7));
    assert!((ru - 1.0).abs() < 1e-6, "{ru}");
    assert!(corner < 0.95);
    // Correction off (low nibble of entry 7 not 1).
    let mut off = bytes.clone();
    off[14] = 0;
    assert!(panasonic_radial(&off).is_none());
}

/// An OM/Olympus E-M1 Mark III ORF: no distortion ('0 0 0 1'), lateral CA.
#[test]
fn olympus_coefficients_follow_darktable() {
    let dist = [0.0, 0.0, 0.0, 1.0];
    let ca = [-0.000128627, 0.00019455, -0.0000100136, 0.00019634, -0.000285864, 0.0000486374];
    let r = olympus_radial(Some(&dist), Some(&ca)).unwrap();
    assert!(r.cor[1].iter().all(|&g| g == 1.0));
    let (red, blue) = (r.cor[0][15], r.cor[2][15]);
    assert!((red - (1.0 - 0.000128627 + 0.00019455 - 0.0000100136)).abs() < 1e-9);
    assert!((blue - (1.0 + 0.00019634 - 0.000285864 + 0.0000486374)).abs() < 1e-9);
    assert!(olympus_radial(Some(&dist), None).is_none());
    // Distortion scales the radius by drs (1 + dk2 (r drs)² ...).
    let barrel = olympus_radial(Some(&[-0.05, 0.0, 0.0, 0.98]), None).unwrap();
    assert!((barrel.cor[1][15] - 0.98 * (1.0 - 0.05 * 0.98f64.powi(2))).abs() < 1e-12);
}

#[test]
#[ignore = "requires local camera RAWs: set SPEKTRAFILM_LENS_TEST_FILES (colon-separated)"]
fn real_files_have_profiles() {
    let files = std::env::var("SPEKTRAFILM_LENS_TEST_FILES").unwrap();
    for path in files.split(':') {
        let p = read_profile(Path::new(path));
        eprintln!("{path}: {:?}", p.as_ref().map(|p| (p.source, p.warps(), p.vignettes())));
        assert!(p.is_some(), "{path}");
    }
}

#[test]
#[ignore = "benchmark: cargo test --release -- --ignored bench_resample --nocapture"]
fn bench_resample() {
    let planes = [
        [0.99, -0.05, 0.01, 0.0, 0.0, 0.0],
        [0.99, -0.051, 0.01, 0.0, 0.0, 0.0],
        [0.99, -0.052, 0.01, 0.0, 0.0, 0.0],
    ];
    for (name, planes) in [("ca", planes.to_vec()), ("shared", vec![planes[1]])] {
        let p = dng_profile(&opcode_list(&[(1, warp_body(&planes, (0.5, 0.5)))]));
        let mut img = constant(6000, 4000, [0.2, 0.3, 0.4]);
        for _ in 0..3 {
            let t = std::time::Instant::now();
            apply(&mut img, &p, None);
            eprintln!("{name} 24 MP: {:?} ({} threads)", t.elapsed(), rayon::current_num_threads());
        }
    }
}
