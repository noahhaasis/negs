//! GENERATED FILE - do not edit by hand.
//!
//! The Planckian (blackbody) locus in CIE 1931 xy, sampled every 100 K from
//! 2000 K to 12000 K.
//!
//! Generated from `colour-science` 0.4.7 using `CCT_to_XYZ_Ohno2013` with `D_uv = 0`
//! against the CIE 1931 2 Degree Standard Observer, then converted to xy. Ohno
//! (2013) computes the locus from the colour-matching functions rather than from a
//! fitted polynomial:
//!
//! ```text
//! cmfs = MSDS_CMFS['CIE 1931 2 Degree Standard Observer']
//! xyz  = CCT_to_XYZ_Ohno2013(np.array([T, 0.0]), cmfs=cmfs)
//! x, y = XYZ_to_xy(xyz)
//! ```
//!
//! Literals are the shortest decimal strings that round-trip to the same f32, so
//! no digit here is noise.
//!
//! ## Why not a fitted locus
//!
//! `CCT_to_xy_Hernandez1999` was tried first and produced a table that was **not
//! monotone** in x: 17 non-decreasing points across the range, with jumps at
//! 2200 K, 2800 K and 3100 K where x must fall, and 0.49 at 2000 K where the locus
//! is really 0.5267. A fit is only as good as the range it was fitted over, and a
//! non-monotone locus makes a temperature search return whichever branch is
//! nearest. `the_locus_is_monotone_in_the_expected_direction` now pins this, so it
//! cannot come back silently.
//!
//! ## Caveat, and it is a real one
//!
//! This is the *Planckian* locus, which is physically defined. Camera Kelvin
//! white-balance settings typically follow the *CIE daylight* locus above about
//! 4000 K instead. Measured against `CCT_to_xy_CIE_D`, the gap is 0.0007 in x and
//! 0.0056 in y at 6500 K, and 0.0021 in x and 0.0033 in y at 12000 K - close over this
//! range, unlike the bad fit's numbers. Nothing here has been verified against a
//! Fujifilm Kelvin setting, so a Kelvin override is a principled model, not a
//! measured emulation. calibration settles it by shooting one scene across the
//! camera's Kelvin range.

/// First temperature in the table, in kelvin.
pub const LOCUS_START_K: u32 = 2000;
/// Spacing between table entries, in kelvin.
pub const LOCUS_STEP_K: u32 = 100;
/// Number of table entries.
pub const LOCUS_LEN: usize = 101;

/// `(x, y)` chromaticity per entry, ascending from `LOCUS_START_K`.
pub const LOCUS_XY: [(f32, f32); LOCUS_LEN] = [
    (0.526681, 0.41329646),   // 2000 K
    (0.5159608, 0.41460148),  // 2100 K
    (0.5056288, 0.4152075),   // 2200 K
    (0.49569035, 0.41520178), // 2300 K
    (0.4861472, 0.41466606),  // 2400 K
    (0.47699815, 0.41367584), // 2500 K
    (0.46823886, 0.41229984), // 2600 K
    (0.4598626, 0.41059983),  // 2700 K
    (0.45186037, 0.40863094), // 2800 K
    (0.44422165, 0.4064418),  // 2900 K
    (0.43693447, 0.40407515), // 3000 K
    (0.42998606, 0.4015681),  // 3100 K
    (0.4233629, 0.398953),    // 3200 K
    (0.41705126, 0.39625752), // 3300 K
    (0.41103715, 0.39350548), // 3400 K
    (0.40530667, 0.39071724), // 3500 K
    (0.3998462, 0.38790998),  // 3600 K
    (0.3946423, 0.38509828),  // 3700 K
    (0.38968197, 0.3822943),  // 3800 K
    (0.38495266, 0.37950826), // 3900 K
    (0.38044235, 0.3767486),  // 4000 K
    (0.3761395, 0.3740222),   // 4100 K
    (0.37203303, 0.3713347),  // 4200 K
    (0.3681125, 0.36869064),  // 4300 K
    (0.364368, 0.36609358),   // 4400 K
    (0.36079004, 0.36354628), // 4500 K
    (0.35736975, 0.36105078), // 4600 K
    (0.35409868, 0.3586086),  // 4700 K
    (0.35096887, 0.35622075), // 4800 K
    (0.3479728, 0.35388774),  // 4900 K
    (0.34510344, 0.35160986), // 5000 K
    (0.34235406, 0.349387),   // 5100 K
    (0.33971843, 0.34721887), // 5200 K
    (0.33719057, 0.34510496), // 5300 K
    (0.334765, 0.34304458),   // 5400 K
    (0.33243638, 0.34103695), // 5500 K
    (0.33019984, 0.3390811),  // 5600 K
    (0.32805067, 0.3371761),  // 5700 K
    (0.32598454, 0.33532083), // 5800 K
    (0.3239973, 0.3335142),   // 5900 K
    (0.32208502, 0.33175507), // 6000 K
    (0.3202441, 0.3300422),   // 6100 K
    (0.31847107, 0.32837445), // 6200 K
    (0.31676266, 0.3267506),  // 6300 K
    (0.31511575, 0.3251695),  // 6400 K
    (0.31352752, 0.3236299),  // 6500 K
    (0.31199515, 0.32213062), // 6600 K
    (0.31051612, 0.32067055), // 6700 K
    (0.30908796, 0.31924853), // 6800 K
    (0.30770835, 0.31786337), // 6900 K
    (0.30637512, 0.31651405), // 7000 K
    (0.30508617, 0.31519946), // 7100 K
    (0.3038396, 0.31391856),  // 7200 K
    (0.3026335, 0.3126703),   // 7300 K
    (0.30146614, 0.3114537),  // 7400 K
    (0.30033585, 0.31026778), // 7500 K
    (0.2992411, 0.30911162),  // 7600 K
    (0.2981803, 0.3079843),   // 7700 K
    (0.29715216, 0.30688488), // 7800 K
    (0.2961552, 0.3058126),   // 7900 K
    (0.29518825, 0.30476654), // 8000 K
    (0.29425004, 0.30374593), // 8100 K
    (0.2933394, 0.30274996),  // 8200 K
    (0.2924553, 0.30177793),  // 8300 K
    (0.29159662, 0.30082905), // 8400 K
    (0.29076242, 0.29990268), // 8500 K
    (0.2899517, 0.29899806),  // 8600 K
    (0.28916362, 0.29811457), // 8700 K
    (0.2883973, 0.29725158),  // 8800 K
    (0.2876519, 0.29640844),  // 8900 K
    (0.28692666, 0.2955846),  // 9000 K
    (0.28622085, 0.29477945), // 9100 K
    (0.2855337, 0.29399246),  // 9200 K
    (0.2848646, 0.29322305),  // 9300 K
    (0.28421286, 0.29247075), // 9400 K
    (0.2835779, 0.29173502),  // 9500 K
    (0.28295907, 0.29101542), // 9600 K
    (0.28235584, 0.29031146), // 9700 K
    (0.28176767, 0.28962266), // 9800 K
    (0.28119406, 0.2889486),  // 9900 K
    (0.28063446, 0.2882889),  // 10000 K
    (0.28008845, 0.2876431),  // 10100 K
    (0.27955553, 0.28701082), // 10200 K
    (0.2790353, 0.28639168),  // 10300 K
    (0.27852735, 0.28578535), // 10400 K
    (0.27803123, 0.2851914),  // 10500 K
    (0.2775466, 0.28460956),  // 10600 K
    (0.2770731, 0.28403944),  // 10700 K
    (0.2766103, 0.28348076),  // 10800 K
    (0.27615795, 0.28293318), // 10900 K
    (0.27571568, 0.28239644), // 11000 K
    (0.2752832, 0.2818702),   // 11100 K
    (0.27486017, 0.2813542),  // 11200 K
    (0.2744463, 0.28084818),  // 11300 K
    (0.27404138, 0.28035188), // 11400 K
    (0.2736451, 0.279865),    // 11500 K
    (0.2732572, 0.27938733),  // 11600 K
    (0.2728774, 0.27891865),  // 11700 K
    (0.27250552, 0.27845868), // 11800 K
    (0.27214128, 0.27800724), // 11900 K
    (0.2717845, 0.27756408),  // 12000 K
];

/// Highest temperature in the table, in kelvin.
pub const LOCUS_END_K: u32 = LOCUS_START_K + (LOCUS_LEN as u32 - 1) * LOCUS_STEP_K;

/// Chromaticity for a colour temperature, linearly interpolated between entries
/// and clamped to the table's range.
pub fn xy_for_kelvin(kelvin: f32) -> (f32, f32) {
    if !kelvin.is_finite() {
        return LOCUS_XY[0];
    }
    let t = kelvin.clamp(LOCUS_START_K as f32, LOCUS_END_K as f32);
    let pos = (t - LOCUS_START_K as f32) / LOCUS_STEP_K as f32;
    let i = pos.floor().max(0.0).min((LOCUS_LEN - 2) as f32);
    let frac = pos - i;
    let (ix, iy) = LOCUS_XY[i as usize];
    let (jx, jy) = LOCUS_XY[i as usize + 1];
    (ix + (jx - ix) * frac, iy + (jy - iy) * frac)
}
