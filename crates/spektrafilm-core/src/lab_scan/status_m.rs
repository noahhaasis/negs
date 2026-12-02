//! ISO 5-3:1984 Table 4 Status M transmission densitometer spectral weights.
//!
//! Used to read developed film spectral density into clean net RGB densities
//! above the film base. The 5 nm weights (380..=780 nm, 81 wavelengths) are
//! normalized per channel so each row sums to 1.

use std::sync::OnceLock;

use serde::Deserialize;
use spektrafilm_math::spectral::{N_WAVELENGTHS, WAVELENGTH_MIN, WAVELENGTH_STEP};

const STATUS_M_JSON: &str = include_str!("../../../../data/scanners/status_m.json");

#[derive(Deserialize)]
struct Row {
    start_nm: f64,
    step_nm: f64,
    log_product: Vec<f64>,
    slope_below: f64,
    slope_above: f64,
}

#[derive(Deserialize)]
struct StatusMTable {
    blue: Row,
    green: Row,
    red: Row,
}

impl Row {
    fn log_at(&self, nm: f64) -> f64 {
        let last = self.log_product.len() - 1;
        let end = self.start_nm + self.step_nm * last as f64;
        if nm <= self.start_nm {
            self.log_product[0] + self.slope_below * (nm - self.start_nm)
        } else if nm >= end {
            self.log_product[last] + self.slope_above * (nm - end)
        } else {
            let t = (nm - self.start_nm) / self.step_nm;
            let i = (t.floor() as usize).min(last - 1);
            let f = t - i as f64;
            self.log_product[i] * (1.0 - f) + self.log_product[i + 1] * f
        }
    }

    fn weights(&self) -> [f64; N_WAVELENGTHS] {
        let mut w = [0.0; N_WAVELENGTHS];
        for (i, v) in w.iter_mut().enumerate() {
            let nm = WAVELENGTH_MIN as f64 + WAVELENGTH_STEP as f64 * i as f64;
            *v = 10f64.powf(self.log_at(nm));
        }
        let sum: f64 = w.iter().sum();
        debug_assert!(sum > 0.0 && sum.is_finite());
        for v in &mut w {
            *v /= sum;
        }
        w
    }
}

/// Normalized Status M spectral weights `[R, G, B]` on 380–780 nm in 5 nm steps.
#[derive(Debug, Clone)]
pub struct StatusM {
    pub weights: [[f64; N_WAVELENGTHS]; 3],
}

impl StatusM {
    pub fn global() -> &'static StatusM {
        static TABLE: OnceLock<StatusM> = OnceLock::new();
        TABLE.get_or_init(|| {
            let parsed: StatusMTable =
                serde_json::from_str(STATUS_M_JSON).expect("bundled status_m.json is valid JSON");
            StatusM {
                weights: [parsed.red.weights(), parsed.green.weights(), parsed.blue.weights()],
            }
        })
    }

    /// `-log10(Σ 10^(-D(λ)) · w_c(λ))` per Status M channel.
    pub fn density(&self, cmy: [f64; 3], channel_density: &[[f64; 3]], base: &[f64]) -> [f64; 3] {
        let n = channel_density.len().min(base.len()).min(N_WAVELENGTHS);
        let mut signal = [0.0f64; 3];
        for i in 0..n {
            let cd = &channel_density[i];
            let d = cmy[0] * cd[0] + cmy[1] * cd[1] + cmy[2] * cd[2] + base[i];
            let t = 10f64.powf(-d);
            let t = if t.is_finite() { t } else { 0.0 };
            signal[0] += t * self.weights[0][i];
            signal[1] += t * self.weights[1][i];
            signal[2] += t * self.weights[2][i];
        }
        signal.map(|s| -s.max(1e-12).log10())
    }
}
