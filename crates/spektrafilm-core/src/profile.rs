/// Film and paper profile loading from JSON.
///
/// Mirrors Python `profiles/io.py`. Profiles contain spectral sensitivity data,
/// density curves, and metadata for each film stock and paper type.
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub metadata: ProfileMetadata,
    pub info: ProfileInfo,
    pub data: ProfileData,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileMetadata {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub copyright: String,
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub citation: String,
    #[serde(default)]
    pub datasource: String,
    /// False where the profile is modelled from sample photographs rather
    /// than the manufacturer's published data (some Fotufilm ports).
    #[serde(default = "default_true")]
    pub manufacturer_data: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileInfo {
    pub stock: Option<String>,
    pub name: Option<String>,
    #[serde(rename = "type", default = "default_negative")]
    pub film_type: String,
    #[serde(default = "default_film")]
    pub support: String,
    #[serde(default = "default_filming")]
    pub stage: String,
    #[serde(rename = "use", default = "default_still")]
    pub usage: String,
    #[serde(default = "default_weak")]
    pub antihalation: String,
    pub target_print: Option<String>,
    #[serde(default = "default_color")]
    pub channel_model: String,
    #[serde(default = "default_status_m")]
    pub densitometer: String,
    #[serde(default = "default_log_sens")]
    pub log_sensitivity_density_over_min: f64,
    #[serde(default = "default_d55")]
    pub reference_illuminant: String,
    #[serde(default = "default_d50")]
    pub viewing_illuminant: String,
}

fn default_negative() -> String {
    "negative".into()
}
fn default_film() -> String {
    "film".into()
}
fn default_filming() -> String {
    "filming".into()
}
fn default_still() -> String {
    "still".into()
}
fn default_weak() -> String {
    "weak".into()
}
fn default_color() -> String {
    "color".into()
}
fn default_status_m() -> String {
    "status_M".into()
}
fn default_log_sens() -> f64 {
    0.2
}
fn default_d55() -> String {
    "D55".into()
}
fn default_d50() -> String {
    "D50".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct ProfileData {
    #[serde(default)]
    pub wavelengths: Vec<f64>,
    // A missing log sensitivity must stay NaN until the spectral code maps
    // 10^NaN to zero. Mapping null to 0 here would give 10^0 = 1 sensitivity
    // outside a stock's measured band (especially harmful for B&W stocks).
    #[serde(default, deserialize_with = "deser_nullable_matrix")]
    pub log_sensitivity: Vec<Vec<f64>>,
    #[serde(default, deserialize_with = "deser_zero_vec")]
    pub hanatos2025_adaptation_window_params: Vec<f64>,
    #[serde(default, deserialize_with = "deser_zero_matrix")]
    pub hanatos2025_adaptation_surface_params: Vec<Vec<f64>>,
    /// NaN-preserving: null values mean "no data at this wavelength"
    #[serde(default, deserialize_with = "deser_nullable_matrix")]
    pub channel_density: Vec<Vec<f64>>,
    /// NaN-preserving base+fog as stored in the JSON: one row per wavelength,
    /// with 1 column for colour profiles or N columns (one per development
    /// time) for B&W families. `base_density` below holds the resolved column.
    #[serde(
        rename = "base_density",
        default,
        deserialize_with = "deser_base_density_rows"
    )]
    pub base_density_rows: Vec<Vec<f64>>,
    /// Resolved base+fog spectrum (the selected development-time column of
    /// `base_density_rows`). `load_profile` selects the default column;
    /// `resolve_for_render` re-selects it from the chosen development time.
    #[serde(skip)]
    pub base_density: Vec<f64>,
    /// NaN-preserving
    #[serde(default, deserialize_with = "deser_nullable_vec")]
    pub midscale_neutral_density: Vec<f64>,
    #[serde(default)]
    pub log_exposure: Vec<f64>,
    #[serde(default, deserialize_with = "deser_zero_matrix")]
    pub density_curves: Vec<Vec<f64>>,
    #[serde(default, deserialize_with = "deser_zero_tensor")]
    pub density_curves_layers: Vec<Vec<Vec<f64>>>,
    /// Parametric fit of the density curves (sum-of-CDFs per channel), used by
    /// the print-curve morph. Absent on older profiles. On B&W profiles the
    /// first axis indexes development time instead of channels.
    #[serde(default)]
    pub density_curves_model: Option<DensityCurvesModel>,
    /// Development-time family axis (minutes), one entry per density-curves
    /// column on B&W profiles. Empty for colour profiles.
    #[serde(default, deserialize_with = "deser_zero_vec")]
    pub development_time: Vec<f64>,
    /// The family entry used when no time is requested. Absent means the
    /// floor-middle entry, as upstream picks; ported films whose normal time
    /// isn't the middle one (HP5 Plus: 6.5 of 6.5/9.5/14 min) name it here.
    #[serde(default)]
    pub default_development_time: Option<f64>,
}

impl ProfileData {
    /// Index of the development time to render: `requested` if given (nearest
    /// entry), else the profile's default.
    pub fn development_index(&self, requested: Option<f64>) -> usize {
        development_time_index(
            &self.development_time,
            requested.or(self.default_development_time),
        )
    }
}

/// Sum-of-CDFs parametric model of a profile's density curves.
///
/// `centers`, `amplitudes`, `sigmas` are each `[n_channels][n_layers]`. Each
/// channel's density is `sum_i amplitudes[i] * Phi((x - centers[i]) / sigmas[i])`,
/// where `Phi` is the (sign-flipped for positive stocks) standard-normal CDF.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DensityCurvesModel {
    #[serde(default)]
    pub model_type: String,
    #[serde(default)]
    pub centers: Vec<Vec<f64>>,
    #[serde(default)]
    pub amplitudes: Vec<Vec<f64>>,
    #[serde(default)]
    pub sigmas: Vec<Vec<f64>>,
    /// Per-layer skew of upstream's `sept_norm_cdfs` model, `[n_channels][n_layers]`.
    /// `null` (every shipped profile) means no skew. The Gaussian `norm_cdfs`
    /// model ignores it, as upstream does; the skewed model isn't ported.
    #[serde(default)]
    pub alphas: Option<Vec<Vec<f64>>>,
}

impl DensityCurvesModel {
    pub fn n_channels(&self) -> usize {
        self.centers.len()
    }
    pub fn n_layers(&self) -> usize {
        self.centers.first().map_or(0, Vec::len)
    }
}

/// Deserialize with null → 0.0 (for data that must be finite, e.g. density curves).
/// Whole-field `null` (B&W profiles null out unused fields) reads as empty.
fn deser_zero_vec<'de, D>(deserializer: D) -> Result<Vec<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: Option<Vec<Option<f64>>> = Deserialize::deserialize(deserializer)?;
    Ok(v.unwrap_or_default()
        .into_iter()
        .map(|x| x.unwrap_or(0.0))
        .collect())
}
fn deser_zero_matrix<'de, D>(deserializer: D) -> Result<Vec<Vec<f64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: Option<Vec<Vec<Option<f64>>>> = Deserialize::deserialize(deserializer)?;
    Ok(v.unwrap_or_default()
        .into_iter()
        .map(|row| row.into_iter().map(|x| x.unwrap_or(0.0)).collect())
        .collect())
}
fn deser_zero_tensor<'de, D>(deserializer: D) -> Result<Vec<Vec<Vec<f64>>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: Option<Vec<Vec<Vec<Option<f64>>>>> = Deserialize::deserialize(deserializer)?;
    Ok(v.unwrap_or_default()
        .into_iter()
        .map(|m| {
            m.into_iter()
                .map(|r| r.into_iter().map(|x| x.unwrap_or(0.0)).collect())
                .collect()
        })
        .collect())
}

/// Deserialize with null → NaN (for spectral data where null means "no measurement").
/// Whole-field `null` reads as empty.
fn deser_nullable_vec<'de, D>(deserializer: D) -> Result<Vec<f64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: Option<Vec<Option<f64>>> = Deserialize::deserialize(deserializer)?;
    Ok(v.unwrap_or_default()
        .into_iter()
        .map(|x| x.unwrap_or(f64::NAN))
        .collect())
}

/// Deserialize a Vec<Vec<f64>> where elements may be null.
/// For channel_density, null means "no data at this wavelength" — we use NaN
/// to propagate this correctly through spectral calculations (matching Python).
fn deser_nullable_matrix<'de, D>(deserializer: D) -> Result<Vec<Vec<f64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v: Option<Vec<Vec<Option<f64>>>> = Deserialize::deserialize(deserializer)?;
    Ok(v.unwrap_or_default()
        .into_iter()
        .map(|row| row.into_iter().map(|x| x.unwrap_or(f64::NAN)).collect())
        .collect())
}

/// Base+fog density: accepts both the colour shape (1-D, one value per
/// wavelength) and the B&W development-time family shape (n_wl × N rows).
/// Normalized to one row per wavelength; nulls → NaN.
fn deser_base_density_rows<'de, D>(deserializer: D) -> Result<Vec<Vec<f64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Row {
        One(Option<f64>),
        Many(Vec<Option<f64>>),
    }
    let v: Option<Vec<Row>> = Deserialize::deserialize(deserializer)?;
    Ok(v.unwrap_or_default()
        .into_iter()
        .map(|r| match r {
            Row::One(x) => vec![x.unwrap_or(f64::NAN)],
            Row::Many(xs) => xs.into_iter().map(|x| x.unwrap_or(f64::NAN)).collect(),
        })
        .collect())
}

impl Profile {
    pub fn is_negative(&self) -> bool {
        self.info.film_type == "negative"
    }
    pub fn is_positive(&self) -> bool {
        self.info.film_type == "positive"
    }
    pub fn is_film(&self) -> bool {
        self.info.support == "film"
    }
    pub fn is_paper(&self) -> bool {
        self.info.support == "paper"
    }
    pub fn is_color(&self) -> bool {
        self.info.channel_model == "color"
    }
    pub fn is_bw(&self) -> bool {
        self.info.channel_model == "bw"
    }
    pub fn is_filming(&self) -> bool {
        self.info.stage == "filming"
    }
    pub fn is_printing(&self) -> bool {
        self.info.stage == "printing"
    }

    /// Get density curves as [N][3] f64 array for calibration precision.
    pub fn density_curves_f64(&self) -> Vec<[f64; 3]> {
        self.data
            .density_curves
            .iter()
            .map(|row| {
                [
                    row.get(0).copied().unwrap_or(0.0),
                    row.get(1).copied().unwrap_or(0.0),
                    row.get(2).copied().unwrap_or(0.0),
                ]
            })
            .collect()
    }

    /// Per-sub-layer density curves as `[n_le][n_layers][3]`, the emulsion
    /// sub-layer breakdown of [`Self::density_curves_f64`] (upstream's
    /// `density_curves_layers`; for the film, the Film Curves morph is baked
    /// in). `None` for a single-layer model. Read it from a resolved profile
    /// (`Pipeline::film`), where B&W stocks are broadcast to three lanes.
    pub fn density_curves_layers_f64(&self) -> Option<Vec<Vec<[f64; 3]>>> {
        if self.data.density_curves_layers.is_empty() {
            return None;
        }
        Some(
            self.data
                .density_curves_layers
                .iter()
                .map(|layers| {
                    layers
                        .iter()
                        .map(|row| {
                            [
                                row.first().copied().unwrap_or(0.0),
                                row.get(1).copied().unwrap_or(0.0),
                                row.get(2).copied().unwrap_or(0.0),
                            ]
                        })
                        .collect()
                })
                .collect(),
        )
    }

    /// Get log_exposure as f64 slice.
    pub fn log_exposure_f64(&self) -> Vec<f64> {
        self.data.log_exposure.clone()
    }

    /// Get density curves as [N][3] f32 array for fast interpolation.
    pub fn density_curves_f32(&self) -> Vec<[f32; 3]> {
        self.data
            .density_curves
            .iter()
            .map(|row| {
                [
                    row.get(0).copied().unwrap_or(0.0) as f32,
                    row.get(1).copied().unwrap_or(0.0) as f32,
                    row.get(2).copied().unwrap_or(0.0) as f32,
                ]
            })
            .collect()
    }

    /// Get log_exposure as f32 slice.
    pub fn log_exposure_f32(&self) -> Vec<f32> {
        self.data.log_exposure.iter().map(|&v| v as f32).collect()
    }

    /// Get log_sensitivity as [81][3] f32 array.
    pub fn log_sensitivity_f32(&self) -> Vec<[f32; 3]> {
        self.data
            .log_sensitivity
            .iter()
            .map(|row| {
                [
                    row.get(0).copied().unwrap_or(0.0) as f32,
                    row.get(1).copied().unwrap_or(0.0) as f32,
                    row.get(2).copied().unwrap_or(0.0) as f32,
                ]
            })
            .collect()
    }

    /// Get log_sensitivity as [81][3] f64 array (precision-preserving).
    pub fn log_sensitivity_f64(&self) -> Vec<[f64; 3]> {
        self.data
            .log_sensitivity
            .iter()
            .map(|row| {
                [
                    row.get(0).copied().unwrap_or(0.0),
                    row.get(1).copied().unwrap_or(0.0),
                    row.get(2).copied().unwrap_or(0.0),
                ]
            })
            .collect()
    }
}

/// Load a profile from a JSON file on disk.
pub fn load_profile(path: &Path) -> Result<Profile, ProfileError> {
    let bytes =
        crate::data_fs::read(path).map_err(|e| ProfileError::Io(path.display().to_string(), e))?;
    let mut profile: Profile = serde_json::from_slice(&bytes)
        .map_err(|e| ProfileError::Parse(path.display().to_string(), e))?;
    refresh_density_curves_from_model(&mut profile)?;
    validate_profile(&profile)?;
    // Resolve the default base+fog column so the field is usable straight
    // after load. `resolve_for_render` re-selects it for B&W development-time
    // families when a specific time is requested.
    let idx = profile.data.development_index(None);
    profile.data.base_density = base_density_column(&profile.data.base_density_rows, idx);
    Ok(profile)
}

/// The fitted `density_curves_model` is the source of truth, as in upstream
/// experimental's `refresh_density_curves_from_model` (run on film and print
/// at pipeline construction): sample it onto the profile's own
/// `log_exposure` grid so every consumer (develop, couplers, D-max probes,
/// the print stage) reads model-derived curves. The stored JSON curves are
/// rounded and differ from the model by up to ~1e-5. A missing model is an
/// error, as upstream raises. On a B&W development-time family the model's
/// rows index development times; the whole family is rebuilt before
/// `resolve_for_render` chooses a member.
///
/// `density_curves_layers` (`[n_le][n_layers][n_channels]`) holds the
/// per-sub-layer curves for multi-layer models and is empty for a
/// single-layer model (upstream's `None`).
fn refresh_density_curves_from_model(profile: &mut Profile) -> Result<(), ProfileError> {
    let positive = profile.is_positive();
    let stock = profile.info.stock.clone().unwrap_or_default();
    let d = &mut profile.data;
    let Some(model) = &d.density_curves_model else {
        return Err(ProfileError::Validation(format!(
            "profile {stock:?} has no density_curves_model; density curves are derived from it"
        )));
    };
    let n_ch = model.n_channels();
    let n_layers = model.n_layers();
    if !matches!(model.model_type.as_str(), "cdfs" | "norm_cdfs")
        || n_ch == 0
        || n_layers == 0
        || [&model.centers, &model.amplitudes, &model.sigmas]
            .iter()
            .any(|m| {
                m.len() != n_ch
                    || m.iter()
                        .any(|row| row.len() != n_layers || row.iter().any(|v| !v.is_finite()))
            })
        || model.sigmas.iter().flatten().any(|&v| v <= 0.0)
    {
        return Err(ProfileError::Validation(format!(
            "invalid density curve model in profile {stock:?}"
        )));
    }
    let sign = if positive { -1.0 } else { 1.0 };
    d.density_curves = vec![vec![0.0; n_ch]; d.log_exposure.len()];
    d.density_curves_layers = if n_layers > 1 {
        vec![vec![vec![0.0; n_ch]; n_layers]; d.log_exposure.len()]
    } else {
        Vec::new()
    };
    for (i, &x) in d.log_exposure.iter().enumerate() {
        for ch in 0..n_ch {
            for layer in 0..n_layers {
                let z = sign * (x - model.centers[ch][layer]) / model.sigmas[ch][layer];
                let density = model.amplitudes[ch][layer] * crate::print_morph::norm_cdf(z);
                d.density_curves[i][ch] += density;
                if n_layers > 1 {
                    d.density_curves_layers[i][layer][ch] = density;
                }
            }
        }
    }
    Ok(())
}

/// Load a profile by stock name from a data directory.
pub fn load_profile_by_name(data_dir: &Path, stock: &str) -> Result<Profile, ProfileError> {
    let path = data_dir.join("profiles").join(format!("{stock}.json"));
    load_profile(&path)
}

/// Index into a development-time family: nearest entry to `requested` by
/// absolute difference, or the floor-middle entry when unset. Mirrors
/// Python `select_development_time` (`None` → `(N-1)//2`, else nearest).
/// Public so the GUI's picker resolves the selection identically.
pub fn development_time_index(times: &[f64], requested: Option<f64>) -> usize {
    if times.len() <= 1 {
        return 0;
    }
    match requested {
        Some(t) => times
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (*a - t)
                    .abs()
                    .partial_cmp(&(*b - t).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
            .unwrap_or(0),
        None => (times.len() - 1) / 2,
    }
}

/// Extract one column of the per-wavelength base-density rows (clamping the
/// index for single-column colour profiles).
fn base_density_column(rows: &[Vec<f64>], idx: usize) -> Vec<f64> {
    rows.iter()
        .map(|row| {
            let i = idx.min(row.len().saturating_sub(1));
            row.get(i).copied().unwrap_or(f64::NAN)
        })
        .collect()
}

/// Resolve a profile for rendering: collapse a B&W development-time family
/// to the requested time and broadcast the single channel onto the engine's
/// 3-channel layout. Colour profiles pass through untouched.
///
/// Mirrors upstream's `select_development_time` (nearest entry; default the
/// floor-middle of the family) followed by its `n_channels == 1` semantics:
/// the engine runs the same per-channel math on identical replicated
/// channels, while `channel_density` becomes `[dye, 0, 0]` so every spectral
/// integration computes exactly the upstream single-channel
/// `density · dye_spectrum` (the G/B lanes carry no spectral weight).
pub fn resolve_for_render(mut profile: Profile, development_time: Option<f64>) -> Profile {
    if !profile.is_bw() {
        return profile;
    }
    let idx = profile.data.development_index(development_time);
    let d = &mut profile.data;

    // 1. Collapse the development-time family (columns of density_curves,
    //    base_density, and rows of the curves model) to the chosen entry.
    for row in &mut d.density_curves {
        let i = idx.min(row.len().saturating_sub(1));
        *row = vec![row.get(i).copied().unwrap_or(0.0)];
    }
    d.base_density = base_density_column(&d.base_density_rows, idx);
    d.base_density_rows = d.base_density.iter().map(|&v| vec![v]).collect();
    if let Some(model) = &mut d.density_curves_model {
        let pick = |m: &[Vec<f64>]| -> Vec<Vec<f64>> {
            m.get(idx.min(m.len().saturating_sub(1)))
                .cloned()
                .map(|row| vec![row])
                .unwrap_or_default()
        };
        model.centers = pick(&model.centers);
        model.amplitudes = pick(&model.amplitudes);
        model.sigmas = pick(&model.sigmas);
        model.alphas = model.alphas.as_deref().map(pick);
    }
    // Layers are n_le × n_layers × n_times on B&W families (upstream slices
    // `[:, :, idx]`).
    for layer_row in &mut d.density_curves_layers {
        for layer in layer_row.iter_mut() {
            let i = idx.min(layer.len().saturating_sub(1));
            *layer = vec![layer.get(i).copied().unwrap_or(0.0)];
        }
    }
    if !d.development_time.is_empty() {
        let i = idx.min(d.development_time.len() - 1);
        d.development_time = vec![d.development_time[i]];
    }

    // 2. Broadcast the single channel to the 3-channel engine layout.
    for row in &mut d.log_sensitivity {
        let s = row.first().copied().unwrap_or(0.0);
        *row = vec![s, s, s];
    }
    for row in &mut d.density_curves {
        let v = row.first().copied().unwrap_or(0.0);
        *row = vec![v, v, v];
    }
    for row in &mut d.channel_density {
        let c = row.first().copied().unwrap_or(f64::NAN);
        *row = vec![c, 0.0, 0.0];
    }
    if let Some(model) = &mut d.density_curves_model {
        let bcast = |m: &mut Vec<Vec<f64>>| {
            if let Some(row) = m.first().cloned() {
                *m = vec![row.clone(), row.clone(), row];
            }
        };
        bcast(&mut model.centers);
        bcast(&mut model.amplitudes);
        bcast(&mut model.sigmas);
        if let Some(alphas) = &mut model.alphas {
            bcast(alphas);
        }
    }
    for layer_row in &mut d.density_curves_layers {
        for layer in layer_row.iter_mut() {
            let v = layer.first().copied().unwrap_or(0.0);
            *layer = vec![v, v, v];
        }
    }
    profile
}

fn validate_profile(profile: &Profile) -> Result<(), ProfileError> {
    let data = &profile.data;
    if data.log_exposure.is_empty() {
        return Err(ProfileError::Validation("log_exposure is empty".into()));
    }
    if data.density_curves.len() != data.log_exposure.len() {
        return Err(ProfileError::Validation(
            "density_curves length must match log_exposure length".into(),
        ));
    }
    if profile.is_bw() {
        // B&W: one sensitivity/dye channel; density-curve columns index the
        // development-time family (validated against its length when present).
        if data.log_sensitivity.iter().any(|r| r.len() != 1) {
            return Err(ProfileError::Validation(
                "bw profile log_sensitivity must have exactly 1 channel".into(),
            ));
        }
        if data.channel_density.iter().any(|r| r.len() != 1) {
            return Err(ProfileError::Validation(
                "bw profile channel_density must have exactly 1 channel".into(),
            ));
        }
        if let Some(t) = data.default_development_time
            && !data.development_time.iter().any(|v| (v - t).abs() < 1e-9)
        {
            return Err(ProfileError::Validation(
                "default_development_time must be one of development_time".into(),
            ));
        }
        let n_times = data.development_time.len().max(1);
        if data.density_curves.iter().any(|r| r.len() != n_times) {
            return Err(ProfileError::Validation(
                "bw profile density_curves columns must match development_time length".into(),
            ));
        }
        if data
            .base_density_rows
            .iter()
            .any(|r| r.len() != 1 && r.len() != n_times)
        {
            return Err(ProfileError::Validation(
                "bw profile base_density columns must be 1 or match development_time".into(),
            ));
        }
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("loading profile {0}: {1}")]
    Io(String, std::io::Error),
    #[error("parsing profile {0}: {1}")]
    Parse(String, serde_json::Error),
    #[error("invalid profile: {0}")]
    Validation(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_profile(name: &str) -> Option<Profile> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("data/profiles/{name}.json"));
        if !path.exists() {
            eprintln!("Skipping test — profile not found at {}", path.display());
            return None;
        }
        Some(load_profile(&path).unwrap())
    }

    /// B&W profiles carry whole-field nulls, single-channel arrays, and a
    /// development-time family — all of which the loader must accept.
    #[test]
    fn loads_bw_development_time_family() {
        let Some(p) = data_profile("kodak_doublex") else {
            return;
        };
        assert!(p.is_bw());
        assert_eq!(p.data.development_time, vec![4.0, 5.0, 6.5, 9.0, 12.0]);
        assert!(p.data.log_sensitivity.iter().all(|r| r.len() == 1));
        assert!(p.data.density_curves.iter().all(|r| r.len() == 5));
        assert!(p.data.base_density_rows.iter().all(|r| r.len() == 5));
        // load_profile resolves the default (floor-middle) base column.
        assert_eq!(p.data.base_density.len(), 81);
        // Whole-field nulls parse as empty.
        assert!(p.data.midscale_neutral_density.is_empty());
        assert!(p.data.hanatos2025_adaptation_window_params.is_empty());
    }

    #[test]
    fn bw_missing_sensitivity_remains_inactive_after_resolution() {
        for stock in ["kodak_doublex", "kodak_trix", "kodak_2302"] {
            let p = data_profile(stock).expect("bundled B&W profile");
            let missing: Vec<_> = p
                .data
                .log_sensitivity
                .iter()
                .enumerate()
                .filter_map(|(i, row)| row[0].is_nan().then_some(i))
                .collect();
            assert!(
                !missing.is_empty(),
                "{stock} must contain unmeasured wavelengths"
            );
            let resolved = resolve_for_render(p, None);
            for i in missing {
                for log_sensitivity in resolved.log_sensitivity_f64()[i] {
                    assert!(log_sensitivity.is_nan(), "{stock} wavelength index {i}");
                    let raw = 10.0f64.powf(log_sensitivity);
                    let sensitivity = if raw.is_nan() { 0.0 } else { raw };
                    assert_eq!(sensitivity, 0.0);
                }
            }
        }
    }

    /// Resolving collapses the family to the requested (nearest) time and
    /// broadcasts the single channel to the 3-channel engine layout with the
    /// `[dye, 0, 0]` spectral encoding.
    #[test]
    fn resolve_bw_selects_time_and_broadcasts() {
        let Some(p) = data_profile("kodak_doublex") else {
            return;
        };
        // 10.0 is nearest to 9.0 (index 3).
        let want_curve: Vec<f64> = p.data.density_curves.iter().map(|r| r[3]).collect();
        let r = resolve_for_render(p, Some(10.0));
        assert_eq!(r.data.development_time, vec![9.0]);
        assert!(r.data.log_sensitivity.iter().all(|row| row.len() == 3
            && row[0].to_bits() == row[1].to_bits()
            && row[1].to_bits() == row[2].to_bits()));
        for (row, want) in r.data.density_curves.iter().zip(&want_curve) {
            assert_eq!(row.len(), 3);
            assert_eq!(row[0], *want);
            assert_eq!(row[0], row[1]);
            assert_eq!(row[1], row[2]);
        }
        // Spectral dye encoding: [dye, 0, 0] so every integration computes
        // the upstream single-channel density · dye_spectrum.
        assert!(
            r.data
                .channel_density
                .iter()
                .all(|row| row.len() == 3 && row[1] == 0.0 && row[2] == 0.0)
        );
        let model = r.data.density_curves_model.as_ref().unwrap();
        assert_eq!(model.n_channels(), 3);
        assert_eq!(model.centers[0], model.centers[1]);
    }

    /// A family whose normal time isn't the middle entry names it: HP5 Plus
    /// opens at 6.5 of 6.5/9.5/14 min. A requested time still wins, and
    /// families without the field keep the floor-middle default.
    #[test]
    fn default_development_time_overrides_middle() {
        let p = data_profile("ilford_hp5_plus").expect("bundled HP5 Plus profile");
        assert_eq!(p.data.development_time, vec![6.5, 9.5, 14.0]);
        assert_eq!(p.data.development_index(None), 0);
        assert_eq!(p.data.base_density, base_density_column(&p.data.base_density_rows, 0));
        let want: Vec<f64> = p.data.density_curves.iter().map(|r| r[0]).collect();
        let r = resolve_for_render(p.clone(), None);
        assert_eq!(r.data.development_time, vec![6.5]);
        assert!(r.data.density_curves.iter().zip(&want).all(|(row, w)| row[0] == *w));
        let r = resolve_for_render(p, Some(14.0));
        assert_eq!(r.data.development_time, vec![14.0]);
        let doublex = data_profile("kodak_doublex").expect("bundled Double-X");
        assert_eq!(doublex.data.default_development_time, None);
        assert_eq!(doublex.data.development_index(None), 2);
    }

    #[test]
    fn default_development_time_must_be_listed() {
        let mut p = data_profile("ilford_hp5_plus").expect("bundled HP5 Plus profile");
        p.data.default_development_time = Some(7.0);
        assert!(validate_profile(&p).is_err());
    }

    /// Colour profiles pass through `resolve_for_render` untouched.
    #[test]
    fn resolve_is_identity_for_colour() {
        let Some(p) = data_profile("kodak_gold_200") else {
            return;
        };
        let before = p.data.density_curves.clone();
        let r = resolve_for_render(p, Some(5.0));
        assert!(!r.is_bw());
        assert_eq!(r.data.density_curves, before);
    }

    #[test]
    fn test_load_kodak_portra_400() {
        // This test requires the data directory to be present
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("data/profiles/kodak_portra_400.json");
        if !path.exists() {
            eprintln!("Skipping test — profile not found at {}", path.display());
            return;
        }
        let profile = load_profile(&path).unwrap();
        assert_eq!(profile.info.stock.as_deref(), Some("kodak_portra_400"));
        assert_eq!(profile.info.film_type, "negative");
        assert_eq!(profile.info.support, "film");
        assert_eq!(profile.data.wavelengths.len(), 81);
        assert_eq!(profile.data.log_exposure.len(), 256);
        assert_eq!(profile.data.density_curves.len(), 256);
    }

    /// Bundled colour profile JSONs store `density_curves_layers` in
    /// `[n_le][layer][channel]` order matching `density_curves_model`.
    /// `load_profile` refreshes the field from the model, so this checks the
    /// raw JSON on disk to prevent regressions for external consumers.
    #[test]
    fn bundled_colour_profiles_store_layers_in_layer_channel_order() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("data/profiles");
        if !dir.exists() {
            eprintln!("Skipping test — profiles dir not found at {}", dir.display());
            return;
        }
        let mut checked = 0usize;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let mut profile: Profile = serde_json::from_slice(&bytes).unwrap();
            if profile.is_bw() || profile.data.density_curves_layers.is_empty() {
                continue;
            }
            let raw_layers = profile.data.density_curves_layers.clone();
            refresh_density_curves_from_model(&mut profile).unwrap();
            let expected = &profile.data.density_curves_layers;
            let name = path.file_name().unwrap().to_string_lossy();
            assert_eq!(raw_layers.len(), expected.len(), "{name}: log_exposure length mismatch");
            let mut max_err = 0.0f64;
            for (raw_row, exp_row) in raw_layers.iter().zip(expected) {
                assert_eq!(raw_row.len(), exp_row.len(), "{name}: layer count mismatch");
                for (raw_l, exp_l) in raw_row.iter().zip(exp_row) {
                    assert_eq!(raw_l.len(), exp_l.len(), "{name}: channel count mismatch");
                    for (&r, &e) in raw_l.iter().zip(exp_l) {
                        max_err = max_err.max((r - e).abs());
                    }
                }
            }
            assert!(
                max_err <= 1e-4,
                "{name}: raw density_curves_layers diverges from density_curves_model by {max_err:.6} (swapped axes?)"
            );
            checked += 1;
        }
        assert!(checked > 0, "expected at least one bundled colour profile");
    }
}
