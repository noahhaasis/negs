//! What a preset saved from a choice of settings holds: the groups a preset's
//! params fall in, the choice itself with its JSON form in the file
//! ([`INCLUDES_KEY`]), and the border a preset may carry. [`crate::presets`]
//! writes and applies files by it. See `docs/presets-design.md`.

use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use crate::params::RuntimeParams;
use crate::presets::KEPT;

/// The file's top-level key saying what the preset includes. Python's loader
/// and older Negs versions ignore it. A file without it holds everything.
pub const INCLUDES_KEY: &str = "negs_includes";

/// A group of settings. The film is its own tick, without params; [`Paper`]
/// is the paper's.
///
/// [`Paper`]: Group::Paper
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    /// What the film is shown on: the paper, a lab scanner or neither.
    Paper,
    Lab,
    Scan,
    WhiteBalance,
    Prep,
    Vignette,
}

impl Group {
    pub const ALL: [Group; 6] = [Group::Paper, Group::Lab, Group::Scan, Group::WhiteBalance, Group::Prep, Group::Vignette];

    /// Its key in the file and in the helper's catalog.
    pub fn id(self) -> &'static str {
        match self {
            Group::Paper => "paper",
            Group::Lab => "lab",
            Group::Scan => "scan",
            Group::WhiteBalance => "white_balance",
            Group::Prep => "prep",
            Group::Vignette => "vignette",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Group::Paper => "Film and paper",
            Group::Lab => "Lab",
            Group::Scan => "Scan",
            Group::WhiteBalance => "White balance and metering",
            Group::Prep => "Prep tone, color and detail",
            Group::Vignette => "Vignette",
        }
    }

    /// The params paths it holds. The longest match decides, so
    /// `camera.auto_exposure` is white balance and metering's, not the Lab's.
    fn prefixes(self) -> &'static [&'static str] {
        match self {
            Group::Paper => &["lab_scan.active", "lab_scan.scanner", "io.scan_film"],
            Group::Lab => &["camera", "enlarger", "film_render", "print_render"],
            Group::Scan => &[
                "lab_scan",
                "scanner",
                "io.output_gamut_compress",
                "io.input_gamut_compress",
                "settings.rgb_to_raw_method",
                "settings.apply_hanatos2025_adaptation_window",
                "settings.apply_hanatos2025_adaptation_surface",
                "settings.spectral_gaussian_blur",
                "settings.use_cat16",
            ],
            Group::WhiteBalance => &["io.raw_white_balance", "camera.auto_exposure", "camera.auto_exposure_method"],
            // The sliders a file carries (`presets::PREP_LOOK`).
            Group::Prep => &[
                "prep.highlights",
                "prep.shadows",
                "prep.contrast",
                "prep.lift",
                "prep.gain",
                "prep.color_boost",
                "prep.saturation",
                "prep.midtone_detail",
            ],
            Group::Vignette => &["vignette"],
        }
    }
}

/// Settings that only make sense together: one row in a chooser and one entry
/// in a [`Pick`]. White balance's mode, temperature and tint, and grain's
/// per-channel (or per-sublayer) triples.
pub const JOINED: [&str; 5] = [
    "io.raw_white_balance",
    "film_render.grain.rms_granularity",
    "film_render.grain.density_min",
    "film_render.grain.uniformity",
    "film_render.grain.particle_scale_sublayers",
];

/// The lab scanner's tunings that act on colour film alone
/// (`lab_scan::look::ScannerLook::resolve`).
pub(crate) const LAB_TUNING_COLOR_ONLY: [&str; 10] = [
    "lab_scan.tuning.saturation",
    "lab_scan.tuning.sat_damping",
    "lab_scan.tuning.skin_protect",
    "lab_scan.tuning.blue_protect",
    "lab_scan.tuning.shadow_desat",
    "lab_scan.tuning.highlight_desat",
    "lab_scan.tuning.sat_in_film",
    "lab_scan.tuning.shadow_tint",
    "lab_scan.tuning.midtone_tint",
    "lab_scan.tuning.highlight_tint",
];

/// Whether the setting at `path` does nothing to a photograph with `params`,
/// on a black-and-white film if `film_bw`: the lab scanner's settings while it
/// is off, its colour tunings on black and white, and the vignette's shape at
/// amount 0. A preset saved from a choice writes such a setting at its
/// default, and the apps give it no row.
pub(crate) fn without_effect(path: &str, params: &RuntimeParams, film_bw: bool) -> bool {
    let is = |prefix: &&str| under(path, prefix);
    if under(path, "lab_scan") {
        let chosen_with_the_paper = ["lab_scan.active", "lab_scan.scanner"].iter().any(is);
        (!params.lab_scan.active && !chosen_with_the_paper) || (film_bw && LAB_TUNING_COLOR_ONLY.iter().any(is))
    } else {
        params.vignette.is_identity() && ["vignette.midpoint", "vignette.roundness", "vignette.feather"].iter().any(is)
    }
}

impl Selection {
    /// Takes out of each [`Pick::Only`] what does nothing to a photograph with
    /// `params` ([`without_effect`]), and a group with nothing left: kept,
    /// applying the preset would set the other photograph's to the default. An
    /// entry that stands for several settings becomes those that do something.
    pub(crate) fn drop_without_effect(&mut self, params: &RuntimeParams, film_bw: bool) {
        for (group, pick) in [
            (Group::Lab, &mut self.lab),
            (Group::Scan, &mut self.scan),
            (Group::WhiteBalance, &mut self.white_balance),
            (Group::Prep, &mut self.prep),
            (Group::Vignette, &mut self.vignette),
        ] {
            let Some(Pick::Only(entries)) = pick else { continue };
            *entries = entries
                .iter()
                .flat_map(|entry| {
                    let paths = Pick::Only(vec![entry.clone()]).taken(group);
                    let all = paths.len();
                    let acting: Vec<String> = paths.into_iter().filter(|path| !without_effect(path, params, film_bw)).collect();
                    if all > 0 && acting.len() == all { vec![entry.clone()] } else { acting }
                })
                .collect();
            // Two entries can come down to the same setting.
            let mut seen = std::collections::HashSet::new();
            entries.retain(|entry| seen.insert(entry.clone()));
            if entries.is_empty() {
                *pick = None;
            }
        }
    }
}

/// `path` is `prefix` or lies under it.
pub(crate) fn under(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The group `path` (a params path, or an element of one) belongs to; `None`
/// for what applying keeps. A group's settings a file can't hold aren't in
/// [`carried_paths`].
pub fn group_of(path: &str) -> Option<Group> {
    let kept = KEPT.iter().any(|kept| under(path, kept));
    Group::ALL
        .iter()
        .flat_map(|&group| group.prefixes().iter().map(move |&prefix| (group, prefix)))
        .filter(|(_, prefix)| under(path, prefix))
        .max_by_key(|(_, prefix)| prefix.len())
        // A file carries these two of what applying otherwise keeps.
        .filter(|&(group, prefix)| !kept || group == Group::Prep || prefix == "settings.use_cat16")
        .map(|(group, _)| group)
}

/// Every params value presets carry with its group, as [`RuntimeParams`]
/// lists them (an array is one value): those a file holds.
pub fn carried_paths() -> &'static [(String, Group)] {
    static PATHS: OnceLock<Vec<(String, Group)>> = OnceLock::new();
    PATHS.get_or_init(|| grouped_paths().iter().filter(|(path, _)| crate::presets::in_file(path)).cloned().collect())
}

/// Every params value a group takes in, held by a file or not: what a preset
/// without [`INCLUDES_KEY`] overwrites.
pub(crate) fn grouped_paths() -> &'static [(String, Group)] {
    static PATHS: OnceLock<Vec<(String, Group)>> = OnceLock::new();
    PATHS.get_or_init(|| {
        let defaults = serde_json::to_value(RuntimeParams::default()).expect("RuntimeParams serializes");
        let mut leaves = Vec::new();
        crate::presets::leaves(&defaults, String::new(), &mut leaves);
        leaves.into_iter().filter_map(|(path, _)| group_of(&path).map(|group| (path, group))).collect()
    })
}

/// The group table, for the helper's catalog: each group's id, title and
/// params paths.
pub fn group_table() -> Value {
    Group::ALL
        .iter()
        .map(|&group| {
            let paths: Vec<&str> = carried_paths().iter().filter(|(_, g)| *g == group).map(|(path, _)| path.as_str()).collect();
            json!({"id": group.id(), "title": group.title(), "paths": paths})
        })
        .collect()
}

/// Which of a group's settings are ticked. An entry is a params path (or a
/// prefix of several, as in [`JOINED`], or an array element).
#[derive(Clone, Debug, PartialEq)]
pub enum Pick {
    /// The group's settings, those at their defaults too, but these: they
    /// stay as the photograph has them.
    Except(Vec<String>),
    /// Just these.
    Only(Vec<String>),
}

impl Pick {
    pub fn everything() -> Self {
        Pick::Except(Vec::new())
    }

    /// The params paths of `group` it takes: whole values, or elements of an
    /// array some of whose elements are left out. Entries that name nothing
    /// of the group are skipped.
    pub fn taken(&self, group: Group) -> Vec<String> {
        let (entries, only) = match self {
            Pick::Except(entries) => (entries, false),
            Pick::Only(entries) => (entries, true),
        };
        let entries: Vec<&str> = entries.iter().map(String::as_str).filter(|e| group_of(e) == Some(group)).collect();
        let mut taken = Vec::new();
        for (leaf, _) in carried_paths().iter().filter(|(_, g)| *g == group) {
            let whole = entries.iter().any(|entry| under(leaf, entry));
            let elements: Vec<usize> = entries
                .iter()
                .filter_map(|entry| entry.strip_prefix(leaf.as_str())?.strip_prefix('.')?.parse().ok())
                .collect();
            if whole {
                if only {
                    taken.push(leaf.clone());
                }
            } else if elements.is_empty() {
                if !only {
                    taken.push(leaf.clone());
                }
            } else {
                // The elements' count, from any params: arrays have a fixed length.
                let length = array_length(leaf);
                taken.extend((0..length).filter(|i| elements.contains(i) == only).map(|i| format!("{leaf}.{i}")));
            }
        }
        taken
    }
}

fn array_length(path: &str) -> usize {
    static DEFAULTS: OnceLock<Value> = OnceLock::new();
    let defaults = DEFAULTS.get_or_init(|| serde_json::to_value(RuntimeParams::default()).expect("RuntimeParams serializes"));
    crate::presets::get(defaults, path).and_then(Value::as_array).map_or(0, Vec::len)
}

/// What a preset includes, but its border.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    pub film: bool,
    /// The paper, or the lab scanner or film scan instead.
    pub paper: bool,
    pub lab: Option<Pick>,
    pub scan: Option<Pick>,
    pub white_balance: Option<Pick>,
    /// The Prep tone and colour sliders.
    pub prep: Option<Pick>,
    pub vignette: Option<Pick>,
}

impl Selection {
    /// Everything a preset without the key holds, with the Prep sliders if `prep`.
    pub fn everything(prep: bool) -> Self {
        let all = || Some(Pick::everything());
        Self { film: true, paper: true, lab: all(), scan: all(), white_balance: all(), prep: prep.then(Pick::everything), vignette: all() }
    }

    /// The group's choice; `None` for a group left out.
    pub fn pick(&self, group: Group) -> Option<Pick> {
        match group {
            Group::Paper => self.paper.then(Pick::everything),
            Group::Lab => self.lab.clone(),
            Group::Scan => self.scan.clone(),
            Group::WhiteBalance => self.white_balance.clone(),
            Group::Prep => self.prep.clone(),
            Group::Vignette => self.vignette.clone(),
        }
    }

    /// Reads the file's or a caller's JSON. Whatever isn't understood is left
    /// out, never taken as more than it says.
    pub fn from_json(value: &Value) -> Self {
        let flag = |key: &str| value.get(key) == Some(&Value::Bool(true));
        let pick = |group: Group| {
            let section = value.get(group.id())?.as_object()?;
            match (section.get("except"), section.get("only")) {
                // An entry that can't be read could be one left out.
                (Some(Value::Array(entries)), None) => {
                    entries.iter().map(|e| e.as_str().map(str::to_owned)).collect::<Option<_>>().map(Pick::Except)
                }
                (None, Some(Value::Array(entries))) => {
                    Some(Pick::Only(entries.iter().filter_map(|e| e.as_str().map(str::to_owned)).collect()))
                }
                _ => None,
            }
        };
        Self {
            film: flag("film"),
            paper: flag("paper"),
            lab: pick(Group::Lab),
            scan: pick(Group::Scan),
            white_balance: pick(Group::WhiteBalance),
            prep: pick(Group::Prep),
            vignette: pick(Group::Vignette),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("film".into(), self.film.into());
        out.insert("paper".into(), self.paper.into());
        for group in Group::ALL.into_iter().filter(|g| *g != Group::Paper) {
            let value = match self.pick(group) {
                Some(Pick::Except(entries)) => json!({"except": entries}),
                Some(Pick::Only(entries)) => json!({"only": entries}),
                None => continue,
            };
            out.insert(group.id().into(), value);
        }
        Value::Object(out)
    }
}

/// The file's [`INCLUDES_KEY`].
#[derive(Clone, Debug, PartialEq)]
pub struct Includes {
    pub selection: Selection,
    /// As [`border`] returns it.
    pub border: Option<Value>,
    /// Included values the photograph left to its stocks (null, or equal to
    /// what its stocks give). The file has them written out for Python;
    /// applying takes the target's stocks'.
    pub stock_defaults: Vec<String>,
    /// Saved from a scanned negative: what was measured on the frame isn't
    /// in it.
    pub from_negative: bool,
}

impl Includes {
    pub fn from_json(value: &Value) -> Result<Self, String> {
        if !value.is_object() {
            return Err(format!("“{INCLUDES_KEY}” has a value of the wrong kind (not a set of choices)."));
        }
        Ok(Self {
            selection: Selection::from_json(value),
            border: value.get("border").and_then(border),
            stock_defaults: value
                .get("stock_defaults")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect(),
            from_negative: value.get("from_negative") == Some(&Value::Bool(true)),
        })
    }

    pub fn to_json(&self) -> Value {
        let mut out = self.selection.to_json();
        if let Some(border) = &self.border {
            out["border"] = border.clone();
        }
        if !self.stock_defaults.is_empty() {
            out["stock_defaults"] = json!(self.stock_defaults);
        }
        if self.from_negative {
            out["from_negative"] = true.into();
        }
        out
    }
}

/// A preset's border as the apps keep it (`negs-app`'s `BorderSettings`), with
/// every key: the style "white" (also read as "solid"), "film", "keyline" or
/// "35mm", widths as fractions of the photograph's long edge and colours as
/// "#rrggbb". `None` for what isn't a border: not switched on, or of a style
/// this version doesn't know.
pub fn border(value: &Value) -> Option<Value> {
    let fields = value.as_object()?;
    if fields.get("enabled") != Some(&Value::Bool(true)) {
        return None;
    }
    let style = match fields.get("style").map(Value::as_str) {
        None | Some(Some("white" | "solid")) => "white",
        Some(Some(style @ ("film" | "keyline" | "35mm"))) => style,
        _ => return None,
    };
    let flag = |key: &str, default: bool| fields.get(key).and_then(Value::as_bool).unwrap_or(default);
    let width = |key: &str, default: f64, low: f64, high: f64| {
        fields.get(key).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(default).clamp(low, high)
    };
    let colour = |key: &str, default: &str| {
        fields
            .get(key)
            .and_then(Value::as_str)
            .map(|hex| hex.strip_prefix('#').unwrap_or(hex))
            .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .map_or_else(|| default.to_string(), |hex| format!("#{}", hex.to_ascii_lowercase()))
    };
    Some(json!({
        "enabled": true,
        "style": style,
        "export": flag("export", true),
        "instagram": flag("instagram", false),
        "width": width("width", 0.03, 0.0, 0.15),
        "filmWidth": width("filmWidth", 0.0, 0.0, 0.15),
        "line": width("line", 0.004, 0.0005, 0.02),
        "color": colour("color", "#ffffff"),
        "lineColor": colour("lineColor", "#000000"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every value presets carry, by group. A new param fails here until it's
    /// given a group (and this list).
    #[test]
    fn every_carried_value_is_in_exactly_one_group() {
        let list = |parent: &str, keys: &str| -> Vec<String> { keys.split_whitespace().map(|k| format!("{parent}.{k}")).collect() };
        let diffusion = "active bloom_intensity bloom_size core_intensity core_size filter_family halo_intensity halo_size halo_warmth spatial_scale strength";
        let base = "active cyan magenta scale yellow";
        let morph = "active developer_exhaustion gamma_factor gamma_factor_blue gamma_factor_fast gamma_factor_green gamma_factor_red gamma_factor_slow";
        let glare = "active blur percent roughness";
        // Grouped, but no file holds them.
        let unsaved = [
            list("camera.full_spectrum", "active channel_swap filter ir_focus_shift_um ir_white_balance receiver sky_ir_darkening source uv_melanin_contrast wood_effect"),
            list("enlarger", "c_filter_neutral lens_blur m_filter_neutral normalize_print_exposure y_filter_neutral"),
            list("film_render.glare", glare),
            list("film_render.grain", "monochrome"),
            list("io.input_gamut_compress", "center"),
        ];
        let expected = [
            (Group::Paper, vec![list("lab_scan", "active scanner"), list("io", "scan_film")]),
            (
                Group::Lab,
                vec![
                    list("camera", "color_filter exposure_compensation_ev film_format_mm lens_blur_um"),
                    list("camera.diffusion_filter", diffusion),
                    list(
                        "enlarger",
                        "illuminant m_filter_shift preflash_exposure preflash_m_filter_shift preflash_y_filter_shift print_exposure \
                         print_exposure_compensation y_filter_shift",
                    ),
                    list("enlarger.diffusion_filter", diffusion),
                    list("film_render", "development_time"),
                    list("film_render.base", &format!("{base} tilt")),
                    list("film_render.density_curves_morph", morph),
                    list(
                        "film_render.dir_couplers",
                        "active amount diffusion_size_um diffusion_tail_um diffusion_tail_weight gamma_interlayer_b_to_rg gamma_interlayer_g_to_rb \
                         gamma_interlayer_r_to_gb gamma_samelayer_rgb inhibition_interlayer inhibition_samelayer langmuir_donor_k_rgb langmuir_receiver_k_rgb",
                    ),
                    list(
                        "film_render.grain",
                        "active amount blur blur_dye_clouds_um clump_range clumping density_min luma_grain micro_structure \
                         mult_usm_amount mult_usm_sigma particle_scale_sublayers rms_granularity sparkle uniformity",
                    ),
                    list(
                        "film_render.halation",
                        "active boost_ev boost_range halation_amount halation_bounce_decay halation_first_sigma_um halation_n_bounces \
                         halation_renormalize halation_spatial_scale halation_strength protect_ev scatter_amount scatter_core_um \
                         scatter_spatial_scale scatter_tail_um scatter_tail_weight",
                    ),
                    list("print_render", "development_time"),
                    list("print_render.base", base),
                    list("print_render.density_curves_morph", morph),
                    list("print_render.glare", glare),
                ],
            ),
            (
                Group::Scan,
                vec![
                    list("lab_scan", "auto contrast highlights hypertone midtone_contrast shadows"),
                    list("lab_scan.keys", "c d m y"),
                    list(
                        "lab_scan.tuning",
                        "black blue_protect gamma highlight_desat highlight_tint midtone_tint sat_damping sat_in_film saturation \
                         shadow_desat shadow_tint shoulder skin_protect toe white",
                    ),
                    list(
                        "scanner",
                        "black_correction black_level chroma_noise_radius_um chroma_noise_reduction lens_blur unsharp_mask white_correction white_level",
                    ),
                    list("io.input_gamut_compress", "algorithm boundary hull_detail knee"),
                    list("io.output_gamut_compress", "algorithm knee lightness_compression"),
                    list("settings", "apply_hanatos2025_adaptation_surface apply_hanatos2025_adaptation_window rgb_to_raw_method spectral_gaussian_blur use_cat16"),
                ],
            ),
            (
                Group::WhiteBalance,
                vec![list("io.raw_white_balance", "mode temperature tint"), list("camera", "auto_exposure auto_exposure_method")],
            ),
            (Group::Prep, vec![list("prep", "highlights shadows contrast lift gain color_boost saturation midtone_detail")]),
            (Group::Vignette, vec![list("vignette", "amount feather midpoint roundness")]),
        ];
        for (group, lists) in expected {
            let mut expected: Vec<String> = lists.into_iter().flatten().collect();
            let mut actual: Vec<String> =
                carried_paths().iter().filter(|(_, g)| *g == group).map(|(path, _)| path.clone()).collect();
            expected.sort();
            actual.sort();
            assert_eq!(actual, expected, "{group:?}");
        }
        let mut unsaved: Vec<String> = unsaved.into_iter().flatten().collect();
        let mut not_in_a_file: Vec<String> =
            grouped_paths().iter().filter(|p| !carried_paths().contains(p)).map(|(path, _)| path.clone()).collect();
        unsaved.sort();
        not_in_a_file.sort();
        assert_eq!(not_in_a_file, unsaved);
        // And what no group takes in is exactly what applying keeps.
        let defaults = serde_json::to_value(RuntimeParams::default()).unwrap();
        let mut leaves = Vec::new();
        crate::presets::leaves(&defaults, String::new(), &mut leaves);
        for (path, _) in leaves {
            if group_of(&path).is_none() {
                assert!(KEPT.iter().any(|kept| under(&path, kept)), "{path} has no group");
            }
        }
        for joined in JOINED {
            assert!(carried_paths().iter().any(|(path, _)| under(path, joined)), "{joined}");
        }
    }

    #[test]
    fn a_pick_takes_what_it_says() {
        let entries = |e: &[&str]| e.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let taken = Pick::Only(entries(&["scanner.unsharp_mask.1", "scanner.lens_blur", "camera.lens_blur_um", "made.up"])).taken(Group::Scan);
        assert_eq!(taken, ["scanner.lens_blur", "scanner.unsharp_mask.1"]);
        let left = Pick::Except(entries(&["io.raw_white_balance", "made.up"])).taken(Group::WhiteBalance);
        assert_eq!(left, ["camera.auto_exposure", "camera.auto_exposure_method"]);
        let taken = Pick::Except(entries(&["scanner.unsharp_mask.0"])).taken(Group::Scan);
        assert!(taken.contains(&"scanner.unsharp_mask.1".to_string()) && !taken.iter().any(|p| p == "scanner.unsharp_mask"));
    }

    #[test]
    fn a_malformed_choice_takes_no_more_than_it_says() {
        let read = |value: Value| Selection::from_json(&value);
        assert_eq!(read(json!({})), Selection::default());
        assert_eq!(read(json!({"film": "yes", "paper": 1, "lab": true, "scan": [], "vignette": {}})), Selection::default());
        assert_eq!(read(json!({"lab": {"except": [], "only": []}, "scan": {"except": "all"}, "prep": {"except": [7]}})), Selection::default());
        let read = read(json!({"film": true, "lab": {"only": [7, "camera.lens_blur_um"]}, "sharpening": {"except": []}}));
        assert_eq!(read, Selection { film: true, lab: Some(Pick::Only(vec!["camera.lens_blur_um".into()])), ..Default::default() });
        assert!(Includes::from_json(&json!(true)).is_err());
        assert!(Includes::from_json(&json!("everything")).is_err());
    }

    #[test]
    fn a_border_is_normalised_or_left_out() {
        let read = border(&json!({"enabled": true, "style": "solid", "width": 4, "color": "#ABCDEF", "lineColor": "red", "made": 1})).unwrap();
        assert_eq!(
            read,
            json!({"enabled": true, "style": "white", "export": true, "instagram": false, "width": 0.15, "filmWidth": 0.0,
                "line": 0.004, "color": "#abcdef", "lineColor": "#000000"})
        );
        for value in [json!(null), json!(true), json!({}), json!({"enabled": false}), json!({"enabled": true, "style": "gilt"}),
            json!({"enabled": true, "style": 3})]
        {
            assert_eq!(border(&value), None, "{value}");
        }
    }

    #[test]
    fn entries_that_come_down_to_one_setting_are_named_once() {
        let only = Pick::Only(vec!["vignette".into(), "vignette.amount".into()]);
        let mut selection = Selection { vignette: Some(only), ..Default::default() };
        selection.drop_without_effect(&RuntimeParams::default(), false);
        assert_eq!(selection.vignette, Some(Pick::Only(vec!["vignette.amount".into()])));
    }
}
