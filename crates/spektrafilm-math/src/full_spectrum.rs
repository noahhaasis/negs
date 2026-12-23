//! Physical 320–950 nm full-spectrum optical engine (127 bands, 5 nm step).
//!
//! Models broadband solar/D65 illumination, Schott/Hoya/Kolari optical glass
//! taking filters, silicon CMOS Bayer NIR convergence, and classic infrared
//! film emulsions (`Aerochrome 1443`, `Kodak HIE`, `Rollei IR 400`).

/// Shortest wavelength on the full-spectrum grid (nm).
pub const FS_WL_MIN_NM: f64 = 320.0;
/// Longest wavelength on the full-spectrum grid (nm).
pub const FS_WL_MAX_NM: f64 = 950.0;
/// Spacing between adjacent wavelength samples (nm).
pub const FS_WL_STEP_NM: f64 = 5.0;
/// Number of spectral samples in `320..=950` nm at 5 nm step.
pub const FS_N_BANDS: usize = 127;

/// Wavelength (nm) for band index `i` in `0..FS_N_BANDS`.
#[inline]
pub fn wavelength_nm(i: usize) -> f64 {
    FS_WL_MIN_NM + i as f64 * FS_WL_STEP_NM
}

#[inline]
fn logistic(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

#[inline]
fn gauss(wl: f64, center: f64, sigma: f64) -> f64 {
    let d = (wl - center) / sigma;
    (-0.5 * d * d).exp()
}

/// Broadband solar / D65 irradiance over `320–950 nm`, normalized so
/// `d65_extended(560.0) == 1.0`. Includes smooth UV ozone roll-off below
/// 380 nm, gentle NIR decline, and weak atmospheric O2-A (760 nm) and H2O
/// (935 nm) absorption dips.
pub fn d65_extended(wl_nm: f64) -> f64 {
    fn raw(wl: f64) -> f64 {
        let uv_roll = logistic((wl - 348.0) / 14.0);
        // Smooth solar-like continuum peaking near 480–560 nm and tapering to 950 nm.
        let continuum = 0.58 + 0.48 * gauss(wl, 485.0, 155.0) - 0.16 * logistic((wl - 720.0) / 95.0);
        let o2_a = 1.0 - 0.22 * gauss(wl, 760.0, 7.0);
        let h2o = 1.0 - 0.28 * gauss(wl, 935.0, 22.0);
        (uv_roll * continuum * o2_a * h2o).max(0.0)
    }
    raw(wl_nm) / raw(560.0)
}

/// Optical taking filters mounted in front of a full-spectrum camera or film.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FullSpectrumFilter {
    /// Fused-silica clear window (full UV + visible + NIR transmission).
    FullSpectrum,
    /// UV-pass bandpass filter (Baader U / UG11+BG39 style, ~358 nm peak).
    Uv360,
    /// Schott OG550 long-pass filter (550 nm cut-on).
    Ir550,
    /// Schott OG590 long-pass filter (590 nm cut-on, "Super Color IR").
    Ir590,
    /// Schott RG665 long-pass filter (665 nm cut-on).
    Ir665,
    /// Hoya R72 / Schott RG715 long-pass filter (720 nm cut-on).
    Ir720,
    /// Schott RG850 deep-IR long-pass filter (850 nm cut-on).
    Ir850,
    /// Kolari IR Chrome dual-bandpass (blue-green visible + deep orange notch + NIR).
    IrChrome,
}

impl FullSpectrumFilter {
    pub const ALL: [Self; 8] = [
        Self::FullSpectrum,
        Self::Uv360,
        Self::Ir550,
        Self::Ir590,
        Self::Ir665,
        Self::Ir720,
        Self::Ir850,
        Self::IrChrome,
    ];

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim() {
            "full_spectrum" => Self::FullSpectrum,
            "uv_360" => Self::Uv360,
            "ir_550" => Self::Ir550,
            "ir_590" => Self::Ir590,
            "ir_665" => Self::Ir665,
            "ir_720" => Self::Ir720,
            "ir_850" => Self::Ir850,
            "ir_chrome" => Self::IrChrome,
            _ => Self::Ir720,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::FullSpectrum => "full_spectrum",
            Self::Uv360 => "uv_360",
            Self::Ir550 => "ir_550",
            Self::Ir590 => "ir_590",
            Self::Ir665 => "ir_665",
            Self::Ir720 => "ir_720",
            Self::Ir850 => "ir_850",
            Self::IrChrome => "ir_chrome",
        }
    }

    /// Filter spectral transmittance in `[0, 1]` at `wl_nm`.
    pub fn transmittance(&self, wl_nm: f64) -> f64 {
        match self {
            Self::FullSpectrum => 0.98,
            // Dielectric UV bandpass (Baader U / UG11+BG39): peak ~0.90 at 358 nm,
            // FWHM ~48 nm, steep out-of-band blocking (< 1e-4 above 415 nm).
            Self::Uv360 => {
                let d = (wl_nm - 358.0) / 22.0;
                let d2 = d * d;
                0.90 * (-0.5 * d2 * d2).exp()
            }
            Self::Ir550 => 0.92 * logistic((wl_nm - 550.0) / 6.0),
            Self::Ir590 => 0.92 * logistic((wl_nm - 590.0) / 6.0),
            Self::Ir665 => 0.92 * logistic((wl_nm - 665.0) / 6.5),
            Self::Ir720 => 0.92 * logistic((wl_nm - 720.0) / 7.0),
            Self::Ir850 => 0.92 * logistic((wl_nm - 850.0) / 8.0),
            // Kolari IR Chrome dual-bandpass: blue-green pass (420–560 nm),
            // deep orange/red notch (580–695 nm < 0.02), NIR pass (> 710 nm).
            Self::IrChrome => {
                let vis_pass = 0.48 * logistic((wl_nm - 412.0) / 9.0) * (1.0 - logistic((wl_nm - 562.0) / 8.0));
                let nir_pass = 0.92 * logistic((wl_nm - 712.0) / 8.0);
                (vis_pass + nir_pass).clamp(0.0, 0.95)
            }
        }
    }
}

/// Physical image receiver spectral sensitivities over `320–950 nm`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FullSpectrumReceiver {
    /// Silicon CMOS sensor with organic Bayer CFA dyes (realistic NIR convergence).
    SiliconCmos,
    /// Kodak Aerochrome III 1443 false-color infrared reversal film.
    Aerochrome1443,
    /// Kodak High-Speed Infrared (HIE) monochrome film.
    KodakHie,
    /// Rollei Infrared 400 monochrome film.
    RolleiIr400,
}

impl FullSpectrumReceiver {
    pub const ALL: [Self; 4] = [
        Self::SiliconCmos,
        Self::Aerochrome1443,
        Self::KodakHie,
        Self::RolleiIr400,
    ];

    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim() {
            "silicon_cmos" => Self::SiliconCmos,
            "aerochrome_1443" => Self::Aerochrome1443,
            "kodak_hie" => Self::KodakHie,
            "rollei_ir_400" => Self::RolleiIr400,
            _ => Self::SiliconCmos,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SiliconCmos => "silicon_cmos",
            Self::Aerochrome1443 => "aerochrome_1443",
            Self::KodakHie => "kodak_hie",
            Self::RolleiIr400 => "rollei_ir_400",
        }
    }

    /// Channel spectral sensitivity `[R, G, B]` at `wl_nm`.
    pub fn sensitivity(&self, wl_nm: f64) -> [f64; 3] {
        match self {
            Self::SiliconCmos => {
                // Silicon photodiode quantum efficiency: drops in deep UV and near
                // the ~1.1 eV silicon bandgap past 800 nm.
                let qe = logistic((wl_nm - 355.0) / 28.0) * (1.0 - 0.82 * logistic((wl_nm - 890.0) / 62.0));
                // Visible organic Bayer dye responses.
                let r_vis = 0.92 * gauss(wl_nm, 615.0, 42.0);
                let g_vis = 0.96 * gauss(wl_nm, 540.0, 40.0);
                let b_vis = 0.90 * gauss(wl_nm, 460.0, 36.0);
                // Weak UV bleed (R and B leak slightly stronger than G → magenta cast).
                let uv_gate = 1.0 - logistic((wl_nm - 395.0) / 14.0);
                let r_uv = 0.34 * uv_gate;
                let g_uv = 0.16 * uv_gate;
                let b_uv = 0.42 * uv_gate;
                // Organic Bayer NIR convergence: R transmits first (~690 nm), B leaks
                // next (~760 nm), G catches up (~810 nm); by 850 nm all three converge
                // to a near-monochrome response.
                let r_nir = 0.88 * logistic((wl_nm - 688.0) / 18.0);
                let b_nir = 0.86 * logistic((wl_nm - 758.0) / 22.0);
                let g_nir = 0.85 * logistic((wl_nm - 802.0) / 14.0);
                let r = (qe * (r_vis + r_uv + r_nir).clamp(0.0, 1.0)).max(0.0);
                let g = (qe * (g_vis + g_uv + g_nir).clamp(0.0, 1.0)).max(0.0);
                let b = (qe * (b_vis + b_uv + b_nir).clamp(0.0, 1.0)).max(0.0);
                [r, g, b]
            }
            // Kodak Aerochrome III 1443 false-color IR reversal film:
            // output R (cyan layer) <- NIR (700–900 nm, peak 780 nm),
            // output G (magenta layer) <- Red (580–690 nm, peak 645 nm),
            // output B (yellow layer) <- Green (500–590 nm, peak 545 nm).
            Self::Aerochrome1443 => {
                let nir_band = 0.96 * gauss(wl_nm, 780.0, 56.0) * logistic((wl_nm - 685.0) / 16.0);
                let red_band = 0.92 * gauss(wl_nm, 645.0, 34.0);
                let grn_band = 0.88 * gauss(wl_nm, 545.0, 28.0);
                // Mild cross-sensitivity typical of real IR reversal emulsions.
                let r = (nir_band + 0.04 * gauss(wl_nm, 405.0, 20.0)).max(0.0);
                let g = (red_band + 0.06 * gauss(wl_nm, 415.0, 22.0)).max(0.0);
                let b = (grn_band + 0.05 * gauss(wl_nm, 430.0, 25.0)).max(0.0);
                [r, g, b]
            }
            // Kodak High-Speed Infrared (HIE): strong panchromatic + extended NIR
            // to 900 nm, with a slight blue-green dip near 500 nm.
            Self::KodakHie => {
                let uv_vis = logistic((wl_nm - 335.0) / 18.0);
                let dip_500 = 1.0 - 0.28 * gauss(wl_nm, 500.0, 32.0);
                let nir_end = 1.0 - logistic((wl_nm - 898.0) / 18.0);
                let s = (0.94 * uv_vis * dip_500 * nir_end).max(0.0);
                [s, s, s]
            }
            // Rollei Infrared 400: panchromatic with NIR shoulder tapering steeply
            // above 820 nm.
            Self::RolleiIr400 => {
                let uv_vis = logistic((wl_nm - 345.0) / 20.0);
                let nir_end = 1.0 - logistic((wl_nm - 818.0) / 18.0);
                let s = (0.92 * uv_vis * nir_end).max(0.0);
                [s, s, s]
            }
        }
    }
}

/// 5-band `[UV, B, G, R, NIR]` partition-of-unity basis weights at `wl_nm`.
///
/// The five overlapping bands cover UV (320–400 nm), Blue (380–510 nm),
/// Green (490–600 nm), Red (580–710 nm), and NIR (690–950 nm) and always sum
/// to `1.0`.
pub fn basis_weights(wl_nm: f64) -> [f64; 5] {
    let raw = [
        // UV
        1.0 - logistic((wl_nm - 392.0) / 10.0),
        // Blue
        logistic((wl_nm - 392.0) / 10.0) * (1.0 - logistic((wl_nm - 498.0) / 12.0)),
        // Green
        logistic((wl_nm - 498.0) / 12.0) * (1.0 - logistic((wl_nm - 590.0) / 12.0)),
        // Red
        logistic((wl_nm - 590.0) / 12.0) * (1.0 - logistic((wl_nm - 700.0) / 12.0)),
        // NIR
        logistic((wl_nm - 700.0) / 12.0),
    ];
    let sum = raw[0] + raw[1] + raw[2] + raw[3] + raw[4];
    if sum > 0.0 {
        raw.map(|v| v / sum)
    } else {
        [0.0, 0.0, 1.0, 0.0, 0.0]
    }
}

/// Physical 5×3 raw-sensor projection mapping `[R, G, B]` from an unfiltered
/// full-spectrum capture onto `[UV, B, G, R, NIR]`. Each row sums to `1.0` so
/// neutral `[1, 1, 1]` maps to `[1, 1, 1, 1, 1]`.
pub const P_RAW_3TO5: [[f64; 3]; 5] = [
    // UV: silicon UV bleed strongest in B and R.
    [0.35, 0.15, 0.50],
    // Blue
    [0.00, 0.00, 1.00],
    // Green
    [0.00, 1.00, 0.00],
    // Red
    [1.00, 0.00, 0.00],
    // NIR: converged silicon response weighted by R > B > G early leak.
    [0.45, 0.25, 0.30],
];

/// Pre-integrated full-spectrum optical transfer matrices and focus shift.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FullSpectrumOptics {
    /// Channel transfer matrix mapping `[UV, B, G, R, NIR]` → linear `[R, G, B]`.
    pub mat3x5: [[f32; 5]; 3],
    /// Direct raw transfer matrix mapping unfiltered full-spectrum `[R, G, B]`
    /// → filtered linear `[R, G, B]` (`mat3x5 * P_RAW_3TO5`).
    pub mat3x3: [[f32; 3]; 3],
    /// Transmitted energy-weighted mean wavelength (nm).
    pub lambda_mean_nm: f32,
    /// Wavelength-scaled optical blur radius (µm) representing axial IR/UV focus shift.
    pub effective_ir_blur_um: f32,
}

/// Integrate `d65_extended * T_filter * S_receiver * B_k` over `320–950 nm`
/// (127 bands, 5 nm step) and build the optical transfer matrices.
pub fn build_optics(
    filter: FullSpectrumFilter,
    receiver: FullSpectrumReceiver,
    channel_swap: bool,
    ir_white_balance: bool,
    ir_focus_shift_um: f32,
) -> FullSpectrumOptics {
    let mut m5 = [[0.0f64; 5]; 3];
    let mut wl_num = 0.0f64;
    let mut wl_den = 0.0f64;

    for i in 0..FS_N_BANDS {
        let wl = wavelength_nm(i);
        let e = d65_extended(wl);
        let t = filter.transmittance(wl);
        let s = receiver.sensitivity(wl);
        let b = basis_weights(wl);
        let et = e * t * FS_WL_STEP_NM;
        let s_sum = s[0] + s[1] + s[2];
        wl_num += wl * et * s_sum;
        wl_den += et * s_sum;
        for c in 0..3 {
            let ets = et * s[c];
            for k in 0..5 {
                m5[c][k] += ets * b[k];
            }
        }
    }

    let lambda_mean_nm = if wl_den > 1e-12 {
        (wl_num / wl_den) as f32
    } else {
        550.0
    };
    let effective_ir_blur_um = ir_focus_shift_um.max(0.0)
        * (((lambda_mean_nm - 550.0).abs() / 250.0).clamp(0.0, 1.5));

    // Neutral white response per output channel.
    let w = [
        m5[0][0] + m5[0][1] + m5[0][2] + m5[0][3] + m5[0][4],
        m5[1][0] + m5[1][1] + m5[1][2] + m5[1][3] + m5[1][4],
        m5[2][0] + m5[2][1] + m5[2][2] + m5[2][3] + m5[2][4],
    ];
    let w_max = w[0].max(w[1]).max(w[2]).max(1e-12);

    if ir_white_balance {
        for c in 0..3 {
            let denom = if w[c] > 1e-6 * w_max { w[c] } else { w_max };
            for k in 0..5 {
                m5[c][k] /= denom;
            }
        }
    } else {
        for c in 0..3 {
            for k in 0..5 {
                m5[c][k] /= w_max;
            }
        }
    }

    if channel_swap {
        m5.swap(0, 2);
    }

    let mut mat3x3_f64 = [[0.0f64; 3]; 3];
    for c in 0..3 {
        for j in 0..3 {
            let mut acc = 0.0f64;
            for k in 0..5 {
                acc += m5[c][k] * P_RAW_3TO5[k][j];
            }
            mat3x3_f64[c][j] = acc;
        }
    }

    let mut mat3x5 = [[0.0f32; 5]; 3];
    let mut mat3x3 = [[0.0f32; 3]; 3];
    for c in 0..3 {
        for k in 0..5 {
            mat3x5[c][k] = m5[c][k] as f32;
        }
        for j in 0..3 {
            mat3x3[c][j] = mat3x3_f64[c][j] as f32;
        }
    }

    FullSpectrumOptics {
        mat3x5,
        mat3x3,
        lambda_mean_nm,
        effective_ir_blur_um,
    }
}

/// Apply the 3×3 full-spectrum RAW optical matrix to a linear `[R, G, B]` pixel.
#[inline]
pub fn apply_raw_pixel(rgb: [f32; 3], mat3x3: &[[f32; 3]; 3]) -> [f32; 3] {
    let r = rgb[0].max(0.0);
    let g = rgb[1].max(0.0);
    let b = rgb[2].max(0.0);
    [
        (mat3x3[0][0] * r + mat3x3[0][1] * g + mat3x3[0][2] * b).max(0.0),
        (mat3x3[1][0] * r + mat3x3[1][1] * g + mat3x3[1][2] * b).max(0.0),
        (mat3x3[2][0] * r + mat3x3[2][1] * g + mat3x3[2][2] * b).max(0.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basis_forms_partition_of_unity() {
        for i in 0..FS_N_BANDS {
            let wl = wavelength_nm(i);
            let b = basis_weights(wl);
            let sum: f64 = b.iter().sum();
            assert!((sum - 1.0).abs() < 1e-12, "sum={sum} at {wl} nm");
            for v in b {
                assert!(v >= 0.0 && v <= 1.0);
            }
        }
        assert!((d65_extended(560.0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn filter_transmittance_curves_match_optical_specs() {
        assert!(FullSpectrumFilter::FullSpectrum.transmittance(340.0) > 0.95);
        assert!(FullSpectrumFilter::FullSpectrum.transmittance(900.0) > 0.95);

        assert!(FullSpectrumFilter::Uv360.transmittance(358.0) > 0.85);
        assert!(FullSpectrumFilter::Uv360.transmittance(420.0) < 1e-4);
        assert!(FullSpectrumFilter::Uv360.transmittance(800.0) < 1e-4);

        assert!(FullSpectrumFilter::Ir850.transmittance(700.0) < 1e-4);
        assert!(FullSpectrumFilter::Ir850.transmittance(900.0) > 0.9);

        assert!(FullSpectrumFilter::IrChrome.transmittance(500.0) > 0.4);
        assert!(FullSpectrumFilter::IrChrome.transmittance(640.0) < 0.02);
        assert!(FullSpectrumFilter::IrChrome.transmittance(780.0) > 0.9);
    }

    #[test]
    fn silicon_cmos_bayer_converges_in_deep_nir() {
        let [r, g, b] = FullSpectrumReceiver::SiliconCmos.sensitivity(850.0);
        assert!(r > 0.4);
        assert!((r - g).abs() / r < 0.08, "R={r}, G={g}");
        assert!((r - b).abs() / r < 0.08, "R={r}, B={b}");
    }

    #[test]
    fn aerochrome_maps_nir_to_r_red_to_g_green_to_b() {
        let s_nir = FullSpectrumReceiver::Aerochrome1443.sensitivity(780.0);
        let s_red = FullSpectrumReceiver::Aerochrome1443.sensitivity(645.0);
        let s_grn = FullSpectrumReceiver::Aerochrome1443.sensitivity(545.0);
        assert!(s_nir[0] > s_nir[1] * 5.0 && s_nir[0] > s_nir[2] * 5.0);
        assert!(s_red[1] > s_red[0] * 5.0 && s_red[1] > s_red[2] * 5.0);
        assert!(s_grn[2] > s_grn[0] * 5.0 && s_grn[2] > s_grn[1] * 5.0);
    }

    #[test]
    fn ir_white_balance_preserves_neutral_and_swap_is_involution() {
        for &filter in &FullSpectrumFilter::ALL {
            for &receiver in &FullSpectrumReceiver::ALL {
                let opt = build_optics(filter, receiver, false, true, 0.0);
                let out = apply_raw_pixel([1.0, 1.0, 1.0], &opt.mat3x3);
                // Any channel with transmitted energy neutralizes to 1.0; channels
                // completely blocked by the glass (e.g. Ir720 on Aerochrome's
                // green-sensitive B layer) stay near 0 rather than amplifying noise.
                let mut any_active = false;
                for c in 0..3 {
                    if out[c] > 1e-4 {
                        any_active = true;
                        assert!(
                            (out[c] - 1.0).abs() < 1e-5,
                            "neutral failed for {filter:?}/{receiver:?}: {out:?}"
                        );
                    }
                }
                assert!(any_active, "all channels blocked for {filter:?}/{receiver:?}");
                let swapped = build_optics(filter, receiver, true, true, 0.0);
                let mut unswapped = swapped.mat3x3;
                unswapped.swap(0, 2);
                assert_eq!(unswapped, opt.mat3x3, "swap not involution for {filter:?}/{receiver:?}");
            }
        }
    }

    #[test]
    fn effective_ir_blur_scales_with_wavelength_shift() {
        let vis = build_optics(
            FullSpectrumFilter::FullSpectrum,
            FullSpectrumReceiver::SiliconCmos,
            false,
            true,
            10.0,
        );
        let ir850 = build_optics(
            FullSpectrumFilter::Ir850,
            FullSpectrumReceiver::SiliconCmos,
            false,
            true,
            10.0,
        );
        assert!(ir850.lambda_mean_nm > 850.0);
        assert!(ir850.effective_ir_blur_um > vis.effective_ir_blur_um * 3.0);
    }
}
