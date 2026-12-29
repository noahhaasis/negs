//! Presets: Python spektrafilm's saved GUI state (`spektrafilm_gui/persistence.py`
//! at experimental 28bf883), the format shared on pixls.us, read into and
//! written from Negs params. See `docs/presets-design.md`.
//!
//! Reading follows Python's loader: the file is merged onto the default GUI
//! state (`PROJECT_DEFAULT_GUI_STATE`, frozen in
//! `data/presets/spektrafilm-gui-default-28bf883.json` by
//! `scripts/parity/freeze_preset_default_state.py`), with unknown keys
//! ignored, missing ones kept and a non-list never replacing a list. The
//! state is then translated as `spektrafilm_gui/params_mapper.py` does.
//! Anything Negs can't render as Python would is refused with the reason.
//!
//! A preset saved from a choice of settings says in its own key what it
//! includes ([`crate::preset_selection`]); [`apply_on`] then leaves the rest
//! as the photograph has it. A file without the key holds everything.
//!
//! Python's `json.dump` writes `Infinity` and `NaN`, which JSON lacks. Only
//! `+Infinity` in a Langmuir knee means something (the linear law, `null` in
//! Negs params); any other non-finite number is refused.
use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::params::RuntimeParams;
use crate::prep::PrepParams;
use crate::preset_selection::{self, Group, INCLUDES_KEY, Includes, Pick, Selection, under};
use crate::profile::{self, Profile};

const DEFAULT_GUI_STATE: &str = include_str!("../../../data/presets/spektrafilm-gui-default-28bf883.json");

const PRINT_ROUTE: &str = "input > film > print > scan";
const SCAN_ROUTE: &str = "input > film > scan";

/// Stand-ins for Python's non-finite numbers while the file is JSON.
const INFINITY: &str = "\u{1}Infinity";
const NEG_INFINITY: &str = "\u{1}-Infinity";
const NAN: &str = "\u{1}NaN";

/// GUI-state sections whose keys are the Negs group's: params_mapper copies
/// them whole.
const SECTIONS: [(&str, &str); 16] = [
    ("grain", "film_render.grain"),
    ("halation", "film_render.halation"),
    ("couplers", "film_render.dir_couplers"),
    ("chemistry", "print_render.density_curves_morph"),
    ("film_chemistry", "film_render.density_curves_morph"),
    ("film_base", "film_render.base"),
    ("print_base", "print_render.base"),
    ("camera", "camera"),
    ("camera_diffusion", "camera.diffusion_filter"),
    ("enlarger_diffusion", "enlarger.diffusion_filter"),
    ("glare", "print_render.glare"),
    ("scanner", "scanner"),
    ("lab_scan", "lab_scan"),
    ("vignette", "vignette"),
    ("input_gamut_compress", "io.input_gamut_compress"),
    ("output_gamut_compress", "io.output_gamut_compress"),
];

/// Single GUI-state values and their Negs paths, before [`SECTIONS`].
const FIELDS: [(&str, &str); 17] = [
    ("simulation.print_illuminant", "enlarger.illuminant"),
    ("simulation.print_exposure", "enlarger.print_exposure"),
    ("simulation.print_exposure_compensation", "enlarger.print_exposure_compensation"),
    ("simulation.print_y_filter_shift", "enlarger.y_filter_shift"),
    ("simulation.print_m_filter_shift", "enlarger.m_filter_shift"),
    ("preflashing.preflash_exposure", "enlarger.preflash_exposure"),
    ("preflashing.preflash_y_filter_shift", "enlarger.preflash_y_filter_shift"),
    ("preflashing.preflash_m_filter_shift", "enlarger.preflash_m_filter_shift"),
    ("chemistry.development_time", "print_render.development_time"),
    ("film_chemistry.development_time", "film_render.development_time"),
    ("input_image.rgb_to_raw_method", "settings.rgb_to_raw_method"),
    ("input_image.apply_hanatos2025_adaptation_window", "settings.apply_hanatos2025_adaptation_window"),
    ("input_image.apply_hanatos2025_adaptation_surface", "settings.apply_hanatos2025_adaptation_surface"),
    ("input_image.spectral_gaussian_blur", "settings.spectral_gaussian_blur"),
    ("load_raw.white_balance", "io.raw_white_balance.mode"),
    ("load_raw.temperature", "io.raw_white_balance.temperature"),
    ("load_raw.tint", "io.raw_white_balance.tint"),
];

/// Keys inside [`SECTIONS`] that aren't copied: unused upstream, overwritten
/// by `camera_diffusion` (params_mapper `_apply_camera`), or translated
/// separately (`active: false` is Negs's algorithm `"off"`).
const SKIPPED: [&str; 3] = ["grain.micro_sublayers", "camera.diffusion_filter", "input_gamut_compress.active"];

/// The Negs settings a file holds by itself, with no value of its own that
/// [`negs_path`] maps to them: the route, and CAT16, which the default state
/// lacks. ([`PREP_LOOK`] is held too.)
const WRITTEN_APART: [&str; 2] = ["io.scan_film", "settings.use_cat16"];

/// Whether a preset file holds the params value at `path`, so that saving it
/// saves it and applying it brings it.
pub(crate) fn in_file(path: &str) -> bool {
    static MAPPED: OnceLock<HashSet<String>> = OnceLock::new();
    let mapped = MAPPED.get_or_init(|| {
        let mut values = Vec::new();
        leaves(default_state(), String::new(), &mut values);
        values.into_iter().filter_map(|(gui, _)| negs_path(&gui)).collect()
    });
    mapped.contains(path) || WRITTEN_APART.contains(&path) || path.strip_prefix("prep.").is_some_and(|key| PREP_LOOK.contains(&key))
}

/// What applying a preset keeps from the photograph: how the source is read,
/// its colour space and size, the output encoding, crop and rotation, the
/// speed and memory settings, the colour management switches (Negs-only),
/// the Prep and Post tabs and how a scanned negative is read (its route and
/// scan light). Two of these a file may carry itself, and then [`apply`]
/// takes its values: the Prep tone and colour sliders ([`PREP_LOOK`], only
/// on a scene) and CAT16. Every other params value comes from the preset or,
/// where Python's GUI has no such setting, Negs's default.
pub const KEPT: [&str; 28] = [
    "prep",
    "workflow",
    "film_render.convert",
    "io.lens_correction",
    "io.input_interpretation",
    "io.input_color_space",
    "io.input_cctf_decoding",
    "io.output_color_space",
    "io.output_cctf_encoding",
    "io.crop",
    "io.crop_center",
    "io.crop_size",
    "io.upscale_factor",
    "io.photo_long_side_px",
    "io.rotate_cw",
    "io.flip",
    "settings.use_enlarger_lut",
    "settings.use_scanner_lut",
    "settings.serial_grain",
    "settings.lut_resolution",
    "settings.use_fast_stats",
    "settings.preview_max_size",
    "settings.preview_mode",
    "settings.neutral_print_filters_from_database",
    "settings.use_cat16",
    "settings.output_adaptation",
    "settings.spectral_boundary",
    "post",
];

/// The Prep tone and colour sliders a preset may carry, in a top-level
/// `prep` object Python's loader ignores. Never `exposure_ev`: it holds the
/// photograph's own brightness match.
pub(crate) const PREP_LOOK: [&str; 8] =
    ["highlights", "shadows", "contrast", "lift", "gain", "color_boost", "saturation", "midtone_detail"];

/// A preset as Negs settings: the stocks, the params (with Negs's defaults
/// for [`KEPT`]) and what a file may carry of [`KEPT`] (see [`apply`]).
#[derive(Debug, Clone)]
pub struct Preset {
    pub film: String,
    pub paper: String,
    pub params: RuntimeParams,
    /// The file's Prep sliders, `exposure_ev` zero; `None` keeps the
    /// photograph's.
    pub prep: Option<PrepParams>,
    /// The file's CAT16 setting; `None` keeps the photograph's.
    pub use_cat16: Option<bool>,
    /// What the file says it includes; `None` for a file that holds
    /// everything. `film` and `paper` are stand-ins where it leaves one out.
    pub includes: Option<Includes>,
}

/// A preset applied to a photograph: the stocks to render it with and its
/// params.
#[derive(Debug, Clone)]
pub struct Applied {
    pub film: String,
    pub paper: String,
    pub params: RuntimeParams,
}

/// What stands in a file for a film or paper the preset leaves out.
const PLACEHOLDER_FILM: &str = "kodak_gold_200";
const PLACEHOLDER_PAPER: &str = "kodak_supra_endura";

/// The values the engine takes from the film when unset (null): choosing
/// another film resets them.
const FILM_STOCK_VALUES: [&str; 11] = [
    "film_render.development_time",
    "film_render.grain.rms_granularity",
    "film_render.grain.density_min",
    "film_render.grain.uniformity",
    "film_render.grain.particle_scale_sublayers",
    "film_render.dir_couplers.gamma_samelayer_rgb",
    "film_render.dir_couplers.gamma_interlayer_r_to_gb",
    "film_render.dir_couplers.gamma_interlayer_g_to_rb",
    "film_render.dir_couplers.gamma_interlayer_b_to_rg",
    "film_render.halation.halation_strength",
    "film_render.halation.halation_first_sigma_um",
];
const PRINT_DEVELOPMENT: &str = "print_render.development_time";

/// What was measured on a scanned negative's frame, or says how it was read
/// (`lab_scan.auto` because reading a negative sets it to colour). A preset
/// saved from a negative holds none of it.
pub(crate) const FRAME: [&str; 7] = [
    "film_render.base",
    "enlarger.m_filter_shift",
    "enlarger.y_filter_shift",
    "enlarger.print_exposure",
    "io.raw_white_balance",
    "lab_scan.keys",
    "lab_scan.auto",
];

/// Read a preset file. Errors name the reason, for the user.
pub fn import(text: &str, data_dir: &Path) -> Result<Preset, String> {
    let file = parse(text)?;
    let state = gui_state(&file)?;
    let (film, paper) = (stock(&state, "simulation.film_stock")?, stock(&state, "simulation.print_paper")?);
    let film_stock = load_stock(data_dir, &film, false)?;
    let paper_stock = load_stock(data_dir, &paper, true)?;
    let mut params = translate(&state)?;
    check(&state, &params)?;
    params.settings.rgb_to_raw_method =
        crate::spectral_service::canonical_upsampling_identifier(&params.settings.rgb_to_raw_method)
            .to_string();
    let includes = file.get(INCLUDES_KEY).map(Includes::from_json).transpose()?;
    // A stock the preset leaves out is a stand-in: its development time is
    // checked against the photograph's when applying.
    if includes.as_ref().is_none_or(|i| i.selection.film) {
        params.film_render.development_time = listed_time(&film_stock, params.film_render.development_time);
    }
    if includes.as_ref().is_none_or(|i| i.selection.paper) {
        params.print_render.development_time = listed_time(&paper_stock, params.print_render.development_time);
    }
    Ok(Preset { film, paper, params, prep: saved_prep(&file)?, use_cat16: saved_cat16(&file)?, includes })
}

/// The file's `prep` object, `None` without one. A slider it lacks is 0.
fn saved_prep(file: &Value) -> Result<Option<PrepParams>, String> {
    let Some(section) = file.get("prep") else { return Ok(None) };
    let Value::Object(section) = section else {
        return Err("“prep” has a value of the wrong kind (not a set of settings).".into());
    };
    let mut look = Map::new();
    for key in PREP_LOOK {
        let Some(value) = section.get(key) else { continue };
        let name = format!("prep.{key}");
        let value = finite(&name, &name, value)?;
        if !value.is_number() {
            return Err(format!("“{name}” has a value of the wrong kind (not a number)."));
        }
        // Alone, so a refusal names the value. Deserializing checks the range.
        serde_json::from_value::<PrepParams>(Value::Object(Map::from_iter([(key.to_string(), value.clone())])))
            .map_err(|e| format!("“{name}”: {e}."))?;
        look.insert(key.into(), value);
    }
    serde_json::from_value(Value::Object(look)).map(Some).map_err(|e| format!("“prep”: {e}."))
}

/// `input_image.use_cat16`, `None` without it.
fn saved_cat16(file: &Value) -> Result<Option<bool>, String> {
    match file.get("input_image").map(saved_input_image).as_ref().and_then(|section| section.get("use_cat16")) {
        None => Ok(None),
        Some(Value::Bool(on)) => Ok(Some(*on)),
        Some(_) => Err("“input_image.use_cat16” must be true or false.".into()),
    }
}

/// A development time as the stock's family lists it: the entry the engine
/// picks anyway (the nearest), so the apps' pickers show it. A stock without
/// a family ignores the time; it becomes unset (Python writes 1.0 there).
fn listed_time(stock: &Profile, time: Option<f64>) -> Option<f64> {
    let times = &stock.data.development_time;
    if times.len() <= 1 {
        return None;
    }
    time.map(|t| times[profile::development_time_index(times, Some(t))])
}

/// What a preset also leaves on a scanned negative (the convert-film
/// route), beside [`KEPT`]: its film base and its print balance, which
/// belong to the frame and its roll, that it isn't scanned as film, and
/// the RAW white balance it is read with (with the lens correction and the
/// interpretation in [`KEPT`], all that decides how the scan is read: a
/// new white balance would need the base found again). A preset brings
/// the look and the paper (the film it's read as is the caller's to keep).
pub const KEPT_NEGATIVE: [&str; 7] = [
    "io.raw_white_balance",
    "film_render.base",
    "enlarger.m_filter_shift",
    "enlarger.y_filter_shift",
    "enlarger.print_exposure",
    "lab_scan.keys",
    "io.scan_film",
];

/// The params after applying a preset: its own, with [`KEPT`] from
/// `current`, and on a negative [`KEPT_NEGATIVE`] too. A file's CAT16 and
/// Prep sliders then replace the kept ones; scene Prep doesn't act on a
/// negative, which keeps its own.
pub fn apply(preset: &Preset, current: &RuntimeParams) -> RuntimeParams {
    let negative = current.workflow.converts_film();
    let mut params = serde_json::to_value(&preset.params).expect("RuntimeParams serializes");
    let photograph = serde_json::to_value(current).expect("RuntimeParams serializes");
    let kept = if negative { &KEPT_NEGATIVE[..] } else { &[] };
    for path in KEPT.iter().chain(kept) {
        let value = get(&photograph, path).expect("kept paths exist").clone();
        set(&mut params, path, value).expect("kept paths exist");
    }
    let mut params: RuntimeParams = serde_json::from_value(params).expect("kept values come from RuntimeParams");
    if let Some(on) = preset.use_cat16 {
        params.settings.use_cat16 = on;
    }
    if let Some(prep) = preset.prep
        && !negative
    {
        params.prep = PrepParams { exposure_ev: current.prep.exposure_ev, ..prep };
    }
    params
}

/// The preset applied to a photograph on `film` and `paper` with `current`
/// params. A file that holds everything applies as [`apply`] does, with its
/// own stocks. One that says what it includes changes only that: an unticked
/// setting stays as the photograph has it, and the photograph keeps a film
/// or paper the preset leaves out. Another film brings its own grain, DIR,
/// halation and development presets where the preset doesn't say, as
/// choosing it does. On a negative the film stays too.
pub fn apply_on(
    preset: &Preset,
    film: &str,
    paper: &str,
    current: &RuntimeParams,
    data_dir: &Path,
) -> Result<Applied, String> {
    let Some(includes) = &preset.includes else {
        return Ok(Applied { film: preset.film.clone(), paper: preset.paper.clone(), params: apply(preset, current) });
    };
    let selection = &includes.selection;
    let negative = current.workflow.converts_film();
    let new_film = if selection.film && !negative { preset.film.as_str() } else { film };
    let new_paper = if selection.paper { preset.paper.as_str() } else { paper };
    let film_stock = load_stock(data_dir, new_film, false)?;
    let paper_stock = load_stock(data_dir, new_paper, true)?;

    let mut theirs = serde_json::to_value(&preset.params).expect("RuntimeParams serializes");
    if let Some(prep) = preset.prep {
        theirs["prep"] = serde_json::to_value(prep).expect("PrepParams serializes");
    }
    if let Some(on) = preset.use_cat16 {
        theirs["settings"]["use_cat16"] = on.into();
    }
    let mut result = serde_json::to_value(current).expect("RuntimeParams serializes");
    let decided: Vec<String> = taken(preset, negative).into_iter().filter(|path| get(&theirs, path).is_some()).collect();
    for path in &decided {
        let value = get(&theirs, path).expect("filtered to values the preset has").clone();
        // An element of an array the photograph leaves to its stock stays so.
        let _ = set(&mut result, path, value);
    }
    let unticked: Vec<String> = Group::ALL
        .into_iter()
        .filter_map(|group| match selection.pick(group) {
            Some(Pick::Except(entries)) => Some(entries),
            _ => None,
        })
        .flatten()
        .collect();
    // Whether the preset decides `path`, or leaves it as the photograph has it.
    let settled = |path: &str| decided.iter().any(|d| under(d, path)) || unticked.iter().any(|u| under(path, u) || under(u, path));
    let reset = |result: &mut Value, path: &str| {
        if !settled(path) {
            set(result, path, Value::Null).expect("stock values exist");
        }
    };
    if new_film != film {
        for path in FILM_STOCK_VALUES {
            reset(&mut result, path);
        }
        // Slides and negatives are shown differently; a paper says how.
        let positive = film_stock.is_positive();
        if !selection.paper && positive != load_stock(data_dir, film, false)?.is_positive() {
            set(&mut result, "io.scan_film", positive.into())?;
        }
    }
    if new_paper != paper {
        reset(&mut result, PRINT_DEVELOPMENT);
    }
    for path in &includes.stock_defaults {
        if (FILM_STOCK_VALUES.contains(&path.as_str()) || path == PRINT_DEVELOPMENT) && decided.contains(path) {
            set(&mut result, path, Value::Null)?;
        }
    }
    let mut params: RuntimeParams =
        serde_json::from_value(result).map_err(|e| format!("The preset's settings don't fit this photograph ({e})."))?;
    if new_film != film || decided.iter().any(|d| d == FILM_STOCK_VALUES[0]) {
        params.film_render.development_time = listed_time(&film_stock, params.film_render.development_time);
    }
    if new_paper != paper || decided.iter().any(|d| d == PRINT_DEVELOPMENT) {
        params.print_render.development_time = listed_time(&paper_stock, params.print_render.development_time);
    }
    Ok(Applied { film: new_film.into(), paper: new_paper.into(), params })
}

/// The params paths applying the preset overwrites with its own values, on a
/// scene or a `negative`; the film and paper aside. Everything else of the
/// photograph's shows through (but see [`apply_on`] on another film).
pub fn taken(preset: &Preset, negative: bool) -> Vec<String> {
    let paths: Vec<String> = match &preset.includes {
        Some(includes) => Group::ALL.into_iter().filter_map(|group| Some(includes.selection.pick(group)?.taken(group))).flatten().collect(),
        // [`apply`] writes all it doesn't keep, what a file can't hold too.
        None => Group::ALL
            .into_iter()
            .flat_map(|group| preset_selection::grouped_paths().iter().filter(move |(_, g)| *g == group))
            .map(|(path, _)| path.clone())
            .collect(),
    };
    let mut kept: Vec<&str> = Vec::new();
    if negative {
        kept.extend(KEPT_NEGATIVE);
        kept.push("prep");
    }
    if preset.includes.as_ref().is_some_and(|i| i.from_negative) {
        kept.extend(FRAME);
    }
    if preset.prep.is_none() {
        kept.push("prep");
    }
    if preset.use_cat16.is_none() {
        kept.push("settings.use_cat16");
    }
    paths.into_iter().filter(|path| !kept.iter().any(|kept| under(path, kept))).collect()
}

/// Write the settings as a preset file Python spektrafilm loads. A file can't
/// leave a value to the stock, so the stock presets the engine would use
/// (grain, DIR gammas, halation baseline, development time) are written out.
/// From a scanned negative, what was measured on the frame stays out
/// ([`forget_frame`]).
///
/// With neither `selection` nor `border` the file holds everything (and no
/// Prep sliders). Otherwise it says what it includes: the settings of
/// `selection` (all of them, for a border alone), with defaults written for
/// the rest and for those that do nothing on this photograph
/// ([`preset_selection::without_effect`]), and `border` if it is one
/// ([`preset_selection::border`]). A vignette that does nothing has its
/// amount written at its default as well, and a setting ticked alone
/// ([`Pick::Only`]) that does nothing isn't in what the file includes, so
/// applying it leaves the other photograph's. Prep isn't saved from a
/// negative.
pub fn export(
    film_id: &str,
    paper_id: &str,
    params: &RuntimeParams,
    selection: Option<&Selection>,
    border: Option<&Value>,
    data_dir: &Path,
) -> Result<String, String> {
    let mut film = load_stock(data_dir, film_id, false)?;
    let mut paper = load_stock(data_dir, paper_id, true)?;
    let negative = params.workflow.converts_film();
    let mut params = params.clone();
    if negative {
        forget_frame(&mut params);
    }
    let (mut film_id, mut paper_id) = (film_id.to_string(), paper_id.to_string());
    let border = border.and_then(preset_selection::border);
    let selection = match selection {
        Some(selection) => Some(selection.clone()),
        None => border.as_ref().map(|_| Selection::everything(!(PrepParams { exposure_ev: 0.0, ..params.prep }).is_identity())),
    };
    let includes = match selection {
        None => None,
        Some(mut selection) => {
            if negative {
                selection.prep = None;
            }
            // Too little to render: saved as none.
            if params.vignette.is_identity() {
                params.vignette.amount = RuntimeParams::default().vignette.amount;
            }
            selection.drop_without_effect(&params, film.is_bw());
            // What the photograph's own stocks give: a setting that says the
            // same (a whole preset writes them out) stays with its stock.
            let mut unset = serde_json::to_value(&params).expect("RuntimeParams serializes");
            for path in FILM_STOCK_VALUES.into_iter().chain([PRINT_DEVELOPMENT]) {
                set(&mut unset, path, Value::Null)?;
            }
            let unset: RuntimeParams = serde_json::from_value(unset).expect("stock values can be unset");
            let own = serde_json::to_value(resolved(&film, &paper, &unset)).expect("RuntimeParams serializes");
            // The photograph's film, before a stand-in replaces it.
            let film_bw = film.is_bw();
            if !selection.film {
                film_id = PLACEHOLDER_FILM.into();
                film = load_stock(data_dir, &film_id, false)?;
            }
            if !selection.paper {
                let pair = film.info.target_print.clone().filter(|id| load_stock(data_dir, id, true).is_ok());
                paper_id = pair.unwrap_or_else(|| PLACEHOLDER_PAPER.into());
                paper = load_stock(data_dir, &paper_id, true)?;
            }
            let photograph = serde_json::to_value(&params).expect("RuntimeParams serializes");
            let mut chosen = serde_json::to_value(RuntimeParams::default()).expect("RuntimeParams serializes");
            let mut stock_defaults = Vec::new();
            for group in Group::ALL {
                for path in selection.pick(group).map(|pick| pick.taken(group)).unwrap_or_default() {
                    if preset_selection::without_effect(&path, &params, film_bw) {
                        continue;
                    }
                    let Some(value) = get(&photograph, &path) else { continue };
                    let stock_value = FILM_STOCK_VALUES.contains(&path.as_str()) || path == PRINT_DEVELOPMENT;
                    if stock_value && (value.is_null() || get(&own, &path) == Some(value)) {
                        stock_defaults.push(path.clone());
                        set(&mut chosen, &path, Value::Null)?;
                    } else {
                        set(&mut chosen, &path, value.clone())?;
                    }
                }
            }
            if !selection.paper {
                set(&mut chosen, "io.scan_film", film.is_positive().into())?;
            }
            params = serde_json::from_value(chosen).expect("chosen values come from RuntimeParams");
            Some(Includes { selection, border, stock_defaults, from_negative: negative })
        }
    };
    let params = resolved(&film, &paper, &params);
    // Through text, so f32 values are their shortest decimals (0.815, not
    // 0.8149999976158142) and read back to the same f32.
    let negs: Value = serde_json::from_str(&serde_json::to_string(&params).expect("RuntimeParams serializes"))
        .expect("serde_json reads its own output");
    let mut state = default_state().clone();
    let mut paths = Vec::new();
    leaves(&state, String::new(), &mut paths);
    let paths: Vec<String> = paths.into_iter().map(|(path, _)| path).collect();
    for gui in paths {
        if let Some(path) = negs_path(&gui) {
            let mut value = get(&negs, &path).cloned().ok_or_else(|| format!("no Negs value at {path}"))?;
            if is_langmuir(&path) {
                // Negs writes an infinite knee as null; Python's json.load reads Infinity.
                for k in value.as_array_mut().into_iter().flatten().filter(|k| k.is_null()) {
                    *k = Value::String(INFINITY.into());
                }
            }
            set(&mut state, &gui, value)?;
        }
    }
    let input_gamut = params.io.input_gamut_compress.algorithm != "off";
    for (path, value) in [
        ("simulation.film_stock", Value::from(film_id)),
        ("simulation.print_paper", Value::from(paper_id)),
        ("simulation.route", Value::from(if params.io.scan_film { SCAN_ROUTE } else { PRINT_ROUTE })),
        ("simulation.output_color_space", Value::from("sRGB")),
        ("input_gamut_compress.active", Value::from(input_gamut)),
        // Python's only input algorithm; `active` turns it off.
        ("input_gamut_compress.algorithm", Value::from("xy")),
        // Unused by Python (camera_diffusion wins), kept consistent.
        ("camera.diffusion_filter", get(&state, "camera_diffusion").cloned().unwrap_or_default()),
    ] {
        set(&mut state, path, value)?;
    }
    // Not in the default state: a file without these keeps the photograph's.
    state["input_image"]["use_cat16"] = params.settings.use_cat16.into();
    if let Some(includes) = includes {
        if includes.selection.prep.is_some() {
            state["prep"] = Value::Object(PREP_LOOK.iter().map(|key| (key.to_string(), negs["prep"][*key].clone())).collect());
        }
        state[INCLUDES_KEY] = includes.to_json();
    }
    let text = serde_json::to_string_pretty(&state).expect("JSON values serialize");
    let marker = serde_json::to_string(INFINITY).expect("strings serialize");
    Ok(text.replace(&marker, "Infinity") + "\n")
}

/// A scanned negative's measured values and how it was read ([`FRAME`]),
/// back to the defaults: they belong to the frame, and would tint another
/// photograph. Applying to a negative keeps the target's ([`KEPT_NEGATIVE`],
/// the app's auto balance).
fn forget_frame(params: &mut RuntimeParams) {
    let defaults = serde_json::to_value(RuntimeParams::default()).expect("RuntimeParams serializes");
    let mut value = serde_json::to_value(&*params).expect("RuntimeParams serializes");
    for path in FRAME {
        set(&mut value, path, get(&defaults, path).expect("frame paths exist").clone()).expect("frame paths exist");
    }
    *params = serde_json::from_value(value).expect("frame values come from RuntimeParams");
}

/// The time a stock renders at while none is chosen: its family's default. A
/// colour stock has no family, and no time.
pub(crate) fn default_development_time(stock: &Profile) -> Option<f64> {
    let times = &stock.data.development_time;
    (times.len() > 1).then(|| times[stock.data.development_index(None)])
}

/// `params` with every value the engine takes from the stocks when unset.
fn resolved(film: &Profile, paper: &Profile, params: &RuntimeParams) -> RuntimeParams {
    let mut params = params.clone();
    let mut stock = params.clone();
    crate::pipeline::apply_film_specific_params(film, &mut stock);
    let (dir, from) = (&mut params.film_render.dir_couplers, &stock.film_render.dir_couplers);
    dir.gamma_samelayer_rgb.get_or_insert(from.gamma_samelayer());
    dir.gamma_interlayer_r_to_gb.get_or_insert(from.gamma_r_to_gb());
    dir.gamma_interlayer_g_to_rb.get_or_insert(from.gamma_g_to_rb());
    dir.gamma_interlayer_b_to_rg.get_or_insert(from.gamma_b_to_rg());
    let (halation, from) = (&mut params.film_render.halation, &stock.film_render.halation);
    halation.halation_strength.get_or_insert(from.strength());
    halation.halation_first_sigma_um.get_or_insert(from.first_sigma_um());
    let stock_grain = crate::grain::grain_settings(film, &params.film_render.grain);
    let grain = &mut params.film_render.grain;
    grain.rms_granularity.get_or_insert(stock_grain.rms_granularity);
    grain.density_min.get_or_insert(stock_grain.density_min);
    grain.uniformity.get_or_insert(stock_grain.uniformity);
    grain.particle_scale_sublayers.get_or_insert(stock_grain.particle_scale_sublayers);
    params.film_render.development_time = params.film_render.development_time.or_else(|| default_development_time(film));
    params.print_render.development_time = params.print_render.development_time.or_else(|| default_development_time(paper));
    params
}

/// The Negs path a GUI-state value maps to, `None` for values Negs doesn't
/// take from a preset (the source image, film-convert, display, saving).
fn negs_path(gui: &str) -> Option<String> {
    if let Some((_, path)) = FIELDS.iter().find(|(field, _)| *field == gui) {
        return Some(path.to_string());
    }
    if SKIPPED.iter().any(|skipped| gui.strip_prefix(skipped).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))) {
        return None;
    }
    SECTIONS.iter().find_map(|(section, group)| {
        let key = gui.strip_prefix(section)?.strip_prefix('.')?;
        Some(format!("{group}.{key}"))
    })
}

fn is_langmuir(path: &str) -> bool {
    matches!(
        path,
        "film_render.dir_couplers.langmuir_donor_k_rgb" | "film_render.dir_couplers.langmuir_receiver_k_rgb"
    )
}

/// JSON with Python's `Infinity`, `-Infinity` and `NaN` tokens read as
/// marker strings. A UTF-8 byte-order mark is skipped.
fn parse(text: &str) -> Result<Value, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut json = String::with_capacity(text.len());
    let (mut in_string, mut escaped) = (false, false);
    let mut rest = text;
    'scan: while let Some(c) = rest.chars().next() {
        if in_string {
            (in_string, escaped) = (escaped || c != '"', !escaped && c == '\\');
        } else if c == '"' {
            in_string = true;
        } else {
            for (token, marker) in [("-Infinity", NEG_INFINITY), ("Infinity", INFINITY), ("NaN", NAN)] {
                if let Some(after) = rest.strip_prefix(token) {
                    json.push_str(&serde_json::to_string(marker).expect("strings serialize"));
                    rest = after;
                    continue 'scan;
                }
            }
        }
        json.push(c);
        rest = &rest[c.len_utf8()..];
    }
    serde_json::from_str(&json).map_err(|e| format!("The file isn't valid JSON ({e})."))
}

/// Negs-only settings a preset carries, as `(section, key)` in the GUI
/// state, beside Python's keys in the section that holds their group.
/// Python's loader ignores keys it doesn't know, so files Negs writes still
/// open there (without these); files that lack them get Negs's defaults.
/// (`input_image.use_cat16` and `prep` aren't listed: a file that lacks them
/// keeps the photograph's.)
const NEGS_EXTENSIONS: [(&str, &str); 7] = [
    ("grain", "amount"),
    ("grain", "luma_grain"),
    ("grain", "clumping"),
    ("grain", "clump_range"),
    ("grain", "sparkle"),
    ("scanner", "chroma_noise_reduction"),
    ("scanner", "chroma_noise_radius_um"),
];

/// The frozen Python GUI state with [`NEGS_EXTENSIONS`] at Negs's defaults.
fn default_state() -> &'static Value {
    static STATE: OnceLock<Value> = OnceLock::new();
    STATE.get_or_init(|| {
        let mut state: Value = serde_json::from_str(DEFAULT_GUI_STATE).expect("the frozen GUI state is JSON");
        let defaults = serde_json::to_value(RuntimeParams::default()).expect("RuntimeParams serializes");
        for (section, key) in NEGS_EXTENSIONS {
            let path = negs_path(&format!("{section}.{key}")).expect("extensions sit in mapped sections");
            let value = get(&defaults, &path).expect("extensions are Negs params").clone();
            state[section].as_object_mut().expect("extension sections exist").insert(key.into(), value);
        }
        state.as_object_mut().expect("GUI state is an object").insert(
            "lab_scan".into(),
            defaults["lab_scan"].clone(),
        );
        state.as_object_mut().expect("GUI state is an object").insert(
            "vignette".into(),
            defaults["vignette"].clone(),
        );
        state
    })
}

/// The file merged onto the default GUI state as Python's loader does
/// (`persistence.gui_state_from_dict`), in the saved file's shape.
fn gui_state(file: &Value) -> Result<Value, String> {
    let Value::Object(file) = file else {
        return Err("The file isn't a spektrafilm preset: it holds no settings.".into());
    };
    let mut file = file.clone();
    if let Some(section) = file.get("input_image") {
        file.insert("input_image".into(), saved_input_image(section));
    }
    if let Some(section) = file.get("simulation") {
        file.insert("simulation".into(), saved_simulation(section));
    }
    // A top-level load_raw replaces gui_only's.
    if !file.get("load_raw").is_some_and(Value::is_object)
        && let Some(load_raw) = file.get("gui_only").and_then(|g| g.get("load_raw")).filter(|v| v.is_object())
    {
        file.insert("load_raw".into(), load_raw.clone());
    }
    let mut state = default_state().clone();
    merge(&mut state, &Value::Object(file));
    Ok(state)
}

/// Python's `_merge_into_dataclass`: only the target's keys; an object
/// merges into an object; only a list replaces a list (tuple); anything
/// replaces a scalar or null.
fn merge(target: &mut Value, data: &Value) {
    match target {
        Value::Object(fields) => {
            if let Value::Object(data) = data {
                for (key, field) in fields.iter_mut() {
                    if let Some(value) = data.get(key) {
                        merge(field, value);
                    }
                }
            }
        }
        Value::Array(_) => {
            if data.is_array() {
                *target = data.clone();
            }
        }
        _ => *target = data.clone(),
    }
}

/// `state.normalize_input_image_dict` in reverse: the saved, flat form, with
/// the legacy name of the upsampling method.
fn saved_input_image(section: &Value) -> Value {
    let Value::Object(data) = section else { return section.clone() };
    if data.contains_key("io") || data.contains_key("settings") {
        let mut flat = Map::new();
        for group in ["io", "settings"] {
            if let Some(Value::Object(values)) = data.get(group) {
                flat.extend(values.clone());
            }
        }
        return Value::Object(flat);
    }
    let mut flat = data.clone();
    if !flat.contains_key("rgb_to_raw_method")
        && let Some(method) = data.get("spectral_upsampling_method")
    {
        flat.insert("rgb_to_raw_method".into(), method.clone());
    }
    Value::Object(flat)
}

/// `state.normalize_simulation_dict`, in the saved, flat form: the dataclass
/// form flattened, and a missing or empty route taken from the legacy
/// `scan_film`, else the default.
fn saved_simulation(section: &Value) -> Value {
    let Value::Object(data) = section else { return section.clone() };
    if ["enlarger", "io", "workflow"].iter().any(|key| data.contains_key(*key)) {
        let mut flat = Map::new();
        for (key, path) in [
            ("film_stock", "selection.film_stock"),
            ("print_paper", "selection.print_paper"),
            ("print_illuminant", "enlarger.illuminant"),
            ("print_exposure", "enlarger.print_exposure"),
            ("print_exposure_compensation", "enlarger.print_exposure_compensation"),
            ("print_y_filter_shift", "enlarger.y_filter_shift"),
            ("print_m_filter_shift", "enlarger.m_filter_shift"),
            ("output_color_space", "io.output_color_space"),
            ("route", "route"),
        ] {
            if let Some(value) = get(section, path) {
                flat.insert(key.into(), value.clone());
            }
        }
        return Value::Object(flat);
    }
    let mut flat = data.clone();
    if !data.get("route").is_some_and(truthy) {
        if data.get("scan_film").is_some_and(truthy) {
            flat.insert("route".into(), SCAN_ROUTE.into());
        } else {
            flat.remove("route");
        }
    }
    Value::Object(flat)
}

/// Python's truthiness.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// The GUI state as Negs params, type-checked value by value.
fn translate(state: &Value) -> Result<RuntimeParams, String> {
    let defaults = serde_json::to_value(RuntimeParams::default()).expect("RuntimeParams serializes");
    let mut params = defaults.clone();
    let mut values = Vec::new();
    leaves(state, String::new(), &mut values);
    for (gui, value) in values {
        let Some(path) = negs_path(&gui) else { continue };
        let value = finite(&gui, &path, value)?;
        // Alone on the defaults, so a refusal names the value.
        let mut probe = defaults.clone();
        set(&mut probe, &path, value.clone())?;
        serde_json::from_value::<RuntimeParams>(probe)
            .map_err(|e| format!("“{gui}” has a value of the wrong kind ({e})."))?;
        set(&mut params, &path, value)?;
    }
    match get(state, "input_gamut_compress.active") {
        Some(Value::Bool(true)) => {}
        Some(Value::Bool(false)) => set(&mut params, "io.input_gamut_compress.algorithm", "off".into())?,
        _ => return Err("“input_gamut_compress.active” must be true or false.".into()),
    }
    let scan_film = match get(state, "simulation.route").and_then(Value::as_str) {
        Some(PRINT_ROUTE) => false,
        Some(SCAN_ROUTE) => true,
        _ => return Err("Negs renders a preset printed or as a film scan; this one uses another route.".into()),
    };
    set(&mut params, "io.scan_film", scan_film.into())?;
    serde_json::from_value(params).map_err(|e| format!("The preset's settings don't fit Negs ({e})."))
}

/// `value` with its non-finite markers resolved: `+Infinity` in a Langmuir
/// knee is `null`, any other is refused.
fn finite(gui: &str, path: &str, value: &Value) -> Result<Value, String> {
    let non_finite = |v: &Value| v.as_str().filter(|s| [INFINITY, NEG_INFINITY, NAN].contains(s)).map(str::to_owned);
    match value {
        Value::Array(items) if is_langmuir(path) => Ok(Value::Array(
            items
                .iter()
                .map(|item| match non_finite(item) {
                    Some(marker) if marker == INFINITY => Ok(Value::Null),
                    Some(marker) => Err(non_finite_error(gui, &marker)),
                    None => Ok(item.clone()),
                })
                .collect::<Result<_, _>>()?,
        )),
        Value::Array(items) => match items.iter().find_map(non_finite) {
            Some(marker) => Err(non_finite_error(gui, &marker)),
            None => Ok(value.clone()),
        },
        _ => match non_finite(value) {
            Some(marker) => Err(non_finite_error(gui, &marker)),
            None => Ok(value.clone()),
        },
    }
}

fn non_finite_error(gui: &str, marker: &str) -> String {
    format!("“{gui}” is {}, which Negs can't use.", &marker[1..])
}

/// What Python checks while loading or rendering and Negs can't follow.
fn check(state: &Value, params: &RuntimeParams) -> Result<(), String> {
    for swap in ["special.film_channel_swap", "special.print_channel_swap"] {
        let identity = get(state, swap)
            .and_then(Value::as_array)
            .is_some_and(|order| order.len() == 3 && order.iter().zip(0..).all(|(c, i)| c.as_f64() == Some(i as f64)));
        if !identity {
            return Err("The preset swaps colour channels, which Negs can't do.".into());
        }
    }
    let output = get(state, "simulation.output_color_space").and_then(Value::as_str).unwrap_or_default();
    if output != "sRGB" {
        return Err(format!("The preset renders into {output}; Negs reads presets made in sRGB only."));
    }
    let input_algorithm = get(state, "input_gamut_compress.algorithm").and_then(Value::as_str).unwrap_or_default();
    if input_algorithm != "xy" {
        return Err(format!("Unknown input gamut compression “{input_algorithm}”."));
    }
    crate::input_gamut::InputGamutCompress::from_params(&params.io.input_gamut_compress)
        .map_err(|e| format!("Input gamut compression: {e}."))?;
    check_output_gamut(&params.io.output_gamut_compress)?;
    crate::illuminants::standard_illuminant_f64(&params.enlarger.illuminant)
        .map_err(|e| format!("Enlarger light: {e}."))?;
    let filter = &params.camera.color_filter;
    if filter != crate::color_filters::NO_COLOR_FILTER
        && !crate::color_filters::COLOR_FILTER_LIBRARY.iter().any(|spec| spec.key == filter)
    {
        return Err(format!("Unknown camera colour filter “{filter}”."));
    }
    let metering = &params.camera.auto_exposure_method;
    if !crate::stages::filming::METERING_METHODS.contains(&metering.as_str()) {
        return Err(format!("Unknown auto-exposure metering “{metering}”."));
    }
    for family in [&params.camera.diffusion_filter.filter_family, &params.enlarger.diffusion_filter.filter_family] {
        if !spektrafilm_model::diffusion::is_known_family(family) {
            return Err(format!("Unknown diffusion filter “{family}”."));
        }
    }
    crate::spectral_service::upsampling_method(&params.settings.rgb_to_raw_method)
        .map_err(|_| format!("Unknown spectral upsampling “{}”.", params.settings.rgb_to_raw_method))?;
    params.io.raw_white_balance.validate().map_err(|e| format!("{e}."))?;
    params.vignette.validate().map_err(|e| format!("{e}."))?;
    Ok(())
}

/// Python `OutputGamutCompressSpec.__post_init__`, less `jzazbz`, which Negs
/// doesn't have.
fn check_output_gamut(gamut: &crate::params::OutputGamutCompressParams) -> Result<(), String> {
    match gamut.algorithm.as_str() {
        "off" | "aces_rgc" | "oklch" | "oklrab" | "cam16ucs" => {}
        "jzazbz" => return Err("The preset uses jzazbz output gamut compression, which Negs doesn't have.".into()),
        other => return Err(format!("Unknown output gamut compression “{other}”.")),
    }
    for (what, knee) in [("knee", Some(gamut.knee)), ("lightness compression", gamut.lightness_compression)] {
        let Some([threshold, limit, power]) = knee else { continue };
        let valid = (0.0..1.0).contains(&threshold) && limit > 0.0 && power > 0.0;
        if !valid {
            return Err(format!("Output gamut compression: invalid {what} {knee:?}.", knee = [threshold, limit, power]));
        }
    }
    Ok(())
}

fn stock(state: &Value, path: &str) -> Result<String, String> {
    match get(state, path) {
        Some(Value::String(id)) => Ok(id.clone()),
        _ => Err(format!("“{path}” isn't a stock name.")),
    }
}

/// The stock `id`, checked to be a paper (or print film) or a camera film.
fn load_stock(data_dir: &Path, id: &str, paper: bool) -> Result<Profile, String> {
    let what = if paper { "print paper" } else { "film" };
    let known = !id.is_empty()
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && crate::data_fs::is_file(&data_dir.join("profiles").join(format!("{id}.json")));
    if !known {
        return Err(format!("Negs doesn't have the {what} “{id}”."));
    }
    let stock = profile::load_profile_by_name(data_dir, id).map_err(|e| format!("The {what} “{id}”: {e}"))?;
    if (stock.is_paper() || stock.is_printing()) != paper {
        return Err(format!("“{id}” isn't a {what}."));
    }
    Ok(stock)
}

/// Every non-object value with its dotted path.
pub(crate) fn leaves<'a>(value: &'a Value, path: String, out: &mut Vec<(String, &'a Value)>) {
    match value {
        Value::Object(fields) => {
            for (key, field) in fields {
                let path = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                leaves(field, path, out);
            }
        }
        _ => out.push((path, value)),
    }
}

/// The value at a dotted path; a number indexes an array.
pub(crate) fn get<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |value, key| match value {
        Value::Array(items) => items.get(key.parse::<usize>().ok()?),
        _ => value.get(key),
    })
}

/// Replace the value at an existing path.
fn set(value: &mut Value, path: &str, new: Value) -> Result<(), String> {
    let slot = path
        .split('.')
        .try_fold(value, |value, key| match value {
            Value::Array(items) => items.get_mut(key.parse::<usize>().ok()?),
            _ => value.get_mut(key),
        })
        .ok_or_else(|| format!("no value at {path}"))?;
    *slot = new;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn data_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")
    }

    /// Negs values a preset sets to Negs's default: Python's GUI has no such
    /// setting and renders with the same default.
    const NEGS_DEFAULTS: [&str; 9] = [
        "camera.full_spectrum",
        "film_render.grain.monochrome",
        "film_render.glare",
        "enlarger.normalize_print_exposure",
        "enlarger.y_filter_neutral",
        "enlarger.m_filter_neutral",
        "enlarger.c_filter_neutral",
        "enlarger.lens_blur",
        "io.input_gamut_compress.center",
    ];

    #[test]
    fn every_negs_value_is_mapped_kept_or_defaulted() {
        let mut gui = Vec::new();
        leaves(default_state(), String::new(), &mut gui);
        let mut mapped: Vec<String> = gui.iter().filter_map(|(path, _)| negs_path(path)).collect();
        mapped.extend(["io.scan_film".into(), "io.input_gamut_compress.algorithm".into()]);
        let defaults = serde_json::to_value(RuntimeParams::default()).unwrap();
        for path in &mapped {
            assert!(get(&defaults, path).is_some(), "{path} has no Negs field");
        }
        let mut negs = Vec::new();
        leaves(&defaults, String::new(), &mut negs);
        let under = |path: &str, prefix: &str| path == prefix || path.starts_with(&format!("{prefix}."));
        for (path, _) in negs {
            let homes = [mapped.iter().any(|m| *m == path), KEPT.iter().any(|k| under(&path, k)),
                NEGS_DEFAULTS.iter().any(|d| under(&path, d))];
            assert_eq!(homes.iter().filter(|h| **h).count(), 1, "{path}: mapped, kept, defaulted = {homes:?}");
        }
        // Kept unless the file carries them: CAT16, and every Prep setting
        // but the exposure.
        assert!(KEPT.contains(&"prep") && KEPT.contains(&"settings.use_cat16"));
        let mut prep: Vec<&str> = defaults["prep"].as_object().unwrap().keys().map(String::as_str).collect();
        let mut carried = [&PREP_LOOK[..], &["exposure_ev"]].concat();
        prep.sort_unstable();
        carried.sort_unstable();
        assert_eq!(prep, carried, "a new Prep setting: carried by presets or the photograph's?");
    }

    #[test]
    fn the_default_state_is_python_s_gold_200_supra_endura() {
        let preset = import(DEFAULT_GUI_STATE, &data_dir()).unwrap();
        assert_eq!((preset.film.as_str(), preset.paper.as_str()), ("kodak_gold_200", "kodak_supra_endura"));
        let p = &preset.params;
        assert_eq!(p.io.raw_white_balance.mode, spektrafilm_io::RawWhiteBalanceMode::Daylight);
        assert_eq!(p.film_render.dir_couplers.gamma_samelayer_rgb, Some([0.5159, 0.5934, 0.2829]));
        assert_eq!(p.film_render.grain.rms_granularity, Some([5.0; 3]));
        assert_eq!(p.film_render.development_time, None);
        assert_eq!(p.film_render.dir_couplers.langmuir_donor_k_rgb, [1.0; 3]);
        assert_eq!(p.io.input_gamut_compress.algorithm, "xy");
        assert!(!p.io.scan_film);
    }

    #[test]
    fn a_sparse_file_means_what_it_means_in_python() {
        // Missing keys keep the default state's; a non-list doesn't replace a
        // list; unknown keys are ignored; a missing route falls back to scan_film.
        let text = r#"{"simulation": {"film_stock": "kodak_portra_400", "scan_film": true},
            "grain": {"rms_granularity": null, "blur": 0.5, "made_up": 1},
            "halation": "not a section", "load_raw": {"white_balance": "tungsten"}}"#;
        let preset = import(text, &data_dir()).unwrap();
        assert_eq!((preset.film.as_str(), preset.paper.as_str()), ("kodak_portra_400", "kodak_supra_endura"));
        let p = &preset.params;
        assert!(p.io.scan_film);
        assert_eq!(p.film_render.grain.rms_granularity, Some([5.0; 3]));
        assert_eq!(p.film_render.grain.blur, 0.5);
        assert_eq!(p.film_render.halation.halation_amount, 1.0);
        assert_eq!(p.io.raw_white_balance.mode, spektrafilm_io::RawWhiteBalanceMode::Tungsten);
        // The default state is Gold 200's: its DIR gammas, not Portra's.
        assert_eq!(p.film_render.dir_couplers.gamma_samelayer_rgb, Some([0.5159, 0.5934, 0.2829]));
    }

    #[test]
    fn python_infinity_is_a_linear_langmuir_knee_and_nothing_else() {
        let text = r#"{"couplers": {"langmuir_donor_k_rgb": [Infinity, 0.5, Infinity]},
            "display": {"output_interpolation": "Infinity"}}"#;
        let preset = import(text, &data_dir()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(preset.params.film_render.dir_couplers.langmuir_donor_k_rgb, [f64::INFINITY, 0.5, f64::INFINITY]);
        for (text, field) in [
            (r#"{"couplers": {"langmuir_donor_k_rgb": [-Infinity, 1, 1]}}"#, "couplers.langmuir_donor_k_rgb"),
            (r#"{"couplers": {"amount": NaN}}"#, "couplers.amount"),
            (r#"{"scanner": {"unsharp_mask": [Infinity, 0.7]}}"#, "scanner.unsharp_mask"),
        ] {
            let error = import(text, &data_dir()).unwrap_err();
            assert!(error.contains(field), "{error}");
        }
    }

    #[test]
    fn refusals_name_the_reason() {
        for (text, reason) in [
            ("[1, 2]", "no settings"),
            ("{", "valid JSON"),
            (r#"{"simulation": {"film_stock": "kodak_nonexistent"}}"#, "doesn't have the film"),
            (r#"{"simulation": {"film_stock": "../profiles/kodak_gold_200"}}"#, "doesn't have the film"),
            (r#"{"simulation": {"film_stock": "kodak_supra_endura"}}"#, "isn't a film"),
            (r#"{"simulation": {"print_paper": "kodak_portra_400"}}"#, "isn't a print paper"),
            (r#"{"simulation": {"film_stock": 7}}"#, "isn't a stock name"),
            (r#"{"simulation": {"route": "input > film > print"}}"#, "another route"),
            (r#"{"simulation": {"output_color_space": "Display P3"}}"#, "Display P3"),
            (r#"{"special": {"film_channel_swap": [0, 2, 1]}}"#, "swaps colour channels"),
            (r#"{"output_gamut_compress": {"algorithm": "jzazbz"}}"#, "jzazbz"),
            (r#"{"output_gamut_compress": {"knee": [1.5, 1, 1]}}"#, "invalid knee"),
            (r#"{"input_gamut_compress": {"algorithm": "cam16ucs"}}"#, "cam16ucs"),
            (r#"{"input_gamut_compress": {"active": "yes"}}"#, "true or false"),
            (r#"{"input_gamut_compress": {"boundary": "circle"}}"#, "circle"),
            (r#"{"grain": {"blur": "soft"}}"#, "grain.blur"),
            (r#"{"grain": {"rms_granularity": [1, 2]}}"#, "grain.rms_granularity"),
            (r#"{"halation": {"halation_n_bounces": 2.5}}"#, "halation.halation_n_bounces"),
            (r#"{"simulation": {"print_illuminant": "F11"}}"#, "F11"),
            (r#"{"camera": {"color_filter": "wratten_25"}}"#, "wratten_25"),
            (r#"{"camera": {"auto_exposure_method": "spot"}}"#, "spot"),
            (r#"{"camera_diffusion": {"filter_family": "vaseline"}}"#, "vaseline"),
            (r#"{"input_image": {"rgb_to_raw_method": "magic"}}"#, "magic"),
            (r#"{"load_raw": {"white_balance": "flash"}}"#, "load_raw.white_balance"),
            (r#"{"load_raw": {"white_balance": "custom", "temperature": 100}}"#, "temperature"),
        ] {
            let error = import(text, &data_dir()).map(|_| ()).unwrap_err();
            assert!(error.contains(reason), "{text}: {error}");
        }
    }

    #[test]
    fn legacy_and_dataclass_forms_load_as_in_python() {
        let text = r#"{"input_image": {"spectral_upsampling_method": "mallett2019"},
            "simulation": {"selection": {"film_stock": "kodak_ektar_100"}, "enlarger": {"print_exposure": 1.5},
                           "route": "input > film > scan"},
            "gui_only": {"load_raw": {"white_balance": "as_shot"}}}"#;
        let preset = import(text, &data_dir()).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(preset.film, "kodak_ektar_100");
        assert_eq!(preset.params.settings.rgb_to_raw_method, "mallett2019");
        assert_eq!(preset.params.enlarger.print_exposure, 1.5);
        assert!(preset.params.io.scan_film);
        assert_eq!(preset.params.io.raw_white_balance.mode, spektrafilm_io::RawWhiteBalanceMode::AsShot);
    }

    #[test]
    fn replaced_upsamplers_canonicalise_on_import() {
        for old in ["athanor2026beta1", "athanor2026beta2", "athanor2026beta2_1"] {
            let text = format!(r#"{{"input_image": {{"rgb_to_raw_method": "{old}"}}}}"#);
            let preset = import(&text, &data_dir()).unwrap_or_else(|e| panic!("{old}: {e}"));
            assert_eq!(preset.params.settings.rgb_to_raw_method, "athanor2027");
        }
        let preset = import(r#"{"input_image": {"rgb_to_raw_method": "arctic2026alpha02"}}"#, &data_dir()).unwrap();
        assert_eq!(preset.params.settings.rgb_to_raw_method, "arctic2026beta04");
    }

    #[test]
    fn applying_keeps_the_photograph_s_settings() {
        let preset = import(DEFAULT_GUI_STATE, &data_dir()).unwrap();
        let mut current = RuntimeParams::default();
        current.io.photo_long_side_px = Some(3000);
        current.io.rotate_cw = 1;
        current.io.flip = true;
        current.settings.use_cat16 = false;
        current.post.contrast = 0.3;
        current.prep.highlights = -65.0;
        current.camera.exposure_compensation_ev = 2.0;
        let applied = apply(&preset, &current);
        assert_eq!(applied.io.photo_long_side_px, Some(3000));
        assert_eq!(applied.io.rotate_cw, 1);
        assert!(applied.io.flip);
        assert!(!applied.settings.use_cat16);
        assert_eq!(applied.post.contrast, 0.3);
        assert_eq!(applied.prep.highlights, -65.0);
        assert_eq!(applied.camera.exposure_compensation_ev, 0.0);
        // A photograph of a scene takes the preset's balance.
        assert_eq!(applied.enlarger.print_exposure, preset.params.enlarger.print_exposure);
    }

    #[test]
    fn applying_keeps_a_negative_as_it_is_read() {
        let preset = import(DEFAULT_GUI_STATE, &data_dir()).unwrap();
        let mut current = RuntimeParams::default();
        current.workflow.route = crate::params::ROUTE_CONVERT_PRINT.into();
        current.film_render.convert.scan_illuminant = "D50".into();
        current.film_render.convert.exposure_compensation_ev = -0.4;
        current.film_render.base.cyan = 1.1;
        current.film_render.base.yellow = 0.9;
        current.enlarger.m_filter_shift = 4.4;
        current.enlarger.y_filter_shift = -1.8;
        current.enlarger.print_exposure = 0.87;
        current.film_render.grain.active = !preset.params.film_render.grain.active;
        // A NEF read at As shot: the preset's Daylight would read it anew.
        current.io.raw_white_balance.mode = spektrafilm_io::RawWhiteBalanceMode::AsShot;
        assert_ne!(preset.params.io.raw_white_balance.mode, current.io.raw_white_balance.mode);
        let applied = apply(&preset, &current);
        assert_eq!(applied.io.raw_white_balance, current.io.raw_white_balance);
        assert_eq!(applied.io.lens_correction, current.io.lens_correction);
        assert_eq!(applied.io.input_interpretation, current.io.input_interpretation);
        assert!(applied.workflow.converts_film());
        assert_eq!(applied.film_render.convert.scan_illuminant, "D50");
        assert_eq!(applied.film_render.convert.exposure_compensation_ev, -0.4);
        assert_eq!((applied.film_render.base.cyan, applied.film_render.base.yellow), (1.1, 0.9));
        assert_eq!((applied.enlarger.m_filter_shift, applied.enlarger.y_filter_shift), (4.4, -1.8));
        assert_eq!(applied.enlarger.print_exposure, 0.87);
        assert!(!applied.io.scan_film);
        // The look is the preset's.
        assert_eq!(applied.film_render.grain.active, preset.params.film_render.grain.active);
    }

    fn prep_slider<'a>(prep: &'a mut PrepParams, key: &str) -> &'a mut f32 {
        match key {
            "highlights" => &mut prep.highlights,
            "shadows" => &mut prep.shadows,
            "contrast" => &mut prep.contrast,
            "lift" => &mut prep.lift,
            "gain" => &mut prep.gain,
            "color_boost" => &mut prep.color_boost,
            "saturation" => &mut prep.saturation,
            "midtone_detail" => &mut prep.midtone_detail,
            other => panic!("no slider {other}"),
        }
    }

    /// `params` saved as a preset and read back, with `include_prep` as a
    /// choice of everything.
    fn saved(params: &RuntimeParams, include_prep: bool) -> (String, Preset) {
        let selection = include_prep.then(|| Selection::everything(true));
        let text = export("kodak_portra_400", "kodak_portra_endura", params, selection.as_ref(), None, &data_dir()).unwrap();
        let preset = import(&text, &data_dir()).unwrap_or_else(|e| panic!("{e}"));
        (text, preset)
    }

    fn on(preset: &Preset, current: &RuntimeParams) -> RuntimeParams {
        apply_on(preset, "kodak_portra_400", "kodak_portra_endura", current, &data_dir()).unwrap().params
    }

    #[test]
    fn each_prep_slider_travels_and_the_exposure_stays() {
        let mut current = RuntimeParams::default();
        current.prep.exposure_ev = 0.65;
        for key in PREP_LOOK {
            *prep_slider(&mut current.prep, key) = -5.0;
        }
        for key in PREP_LOOK {
            let mut params = RuntimeParams::default();
            params.prep.exposure_ev = -1.5;
            *prep_slider(&mut params.prep, key) = 37.5;
            let (text, preset) = saved(&params, true);
            let file: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(file["prep"].as_object().unwrap().len(), PREP_LOOK.len(), "{key}");
            assert_eq!(file["prep"][key], 37.5, "{key}");
            // All eight replace the photograph's, zeros included.
            let expected = PrepParams { exposure_ev: 0.65, ..params.prep };
            assert_eq!(on(&preset, &current).prep, expected, "{key}");
        }
    }

    #[test]
    fn a_preset_s_prep_is_its_own_or_the_photograph_s() {
        let mut params = RuntimeParams::default();
        params.prep.contrast = 20.0;
        let mut current = RuntimeParams::default();
        current.prep = PrepParams { exposure_ev: -0.3, highlights: -40.0, contrast: 8.0, ..Default::default() };
        // Saved without the option, and an older or Python file: no `prep`.
        let (text, preset) = saved(&params, false);
        assert!(serde_json::from_str::<Value>(&text).unwrap().get("prep").is_none());
        assert_eq!(preset.prep, None);
        assert_eq!(on(&preset, &current).prep, current.prep);
        let legacy = import(DEFAULT_GUI_STATE, &data_dir()).unwrap();
        assert_eq!(on(&legacy, &current).prep, current.prep);
        // A missing slider reads as 0; the file's exposure is ignored.
        let sparse = import(r#"{"prep": {"gain": 12, "exposure_ev": "far too bright", "made_up": 1}}"#, &data_dir())
            .unwrap_or_else(|e| panic!("{e}"));
        let expected = PrepParams { exposure_ev: -0.3, gain: 12.0, ..Default::default() };
        assert_eq!(on(&sparse, &current).prep, expected);
        // A preset saved with every slider at 0 clears them.
        let (_, neutral) = saved(&RuntimeParams::default(), true);
        assert_eq!(on(&neutral, &current).prep, PrepParams { exposure_ev: -0.3, ..Default::default() });
    }

    #[test]
    fn a_negative_keeps_its_prep() {
        let mut params = RuntimeParams::default();
        params.prep.shadows = 30.0;
        params.settings.use_cat16 = false;
        let (_, preset) = saved(&params, true);
        let mut current = RuntimeParams::default();
        current.workflow.route = crate::params::ROUTE_CONVERT_PRINT.into();
        current.prep = PrepParams { exposure_ev: 0.2, contrast: 9.0, ..Default::default() };
        let applied = on(&preset, &current);
        assert_eq!(applied.prep, current.prep);
        assert!(!applied.settings.use_cat16);
    }

    #[test]
    fn cat16_travels_and_a_file_without_it_keeps_the_photograph_s() {
        for on in [true, false] {
            let mut params = RuntimeParams::default();
            params.settings.use_cat16 = on;
            let (text, preset) = saved(&params, false);
            let file: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(file["input_image"]["use_cat16"], on);
            let mut current = RuntimeParams::default();
            current.settings.use_cat16 = !on;
            assert_eq!(apply(&preset, &current).settings.use_cat16, on);
            // An older or Python file.
            let legacy = import(DEFAULT_GUI_STATE, &data_dir()).unwrap();
            assert_eq!(legacy.use_cat16, None);
            assert_eq!(apply(&legacy, &current).settings.use_cat16, !on);
        }
        // Python's dataclass form of the section.
        let nested = import(r#"{"input_image": {"settings": {"use_cat16": false}}}"#, &data_dir()).unwrap();
        assert_eq!(nested.use_cat16, Some(false));
    }

    #[test]
    fn a_negative_s_preset_leaves_its_measurements_behind() {
        let defaults = RuntimeParams::default();
        let mut negative = RuntimeParams::default();
        negative.workflow.route = crate::params::ROUTE_CONVERT_PRINT.into();
        negative.film_render.base.cyan = 1.1;
        negative.film_render.base.yellow = 0.9;
        negative.enlarger.m_filter_shift = 4.4;
        negative.enlarger.y_filter_shift = -1.8;
        negative.enlarger.print_exposure = 0.87;
        negative.io.raw_white_balance.mode = spektrafilm_io::RawWhiteBalanceMode::Daylight;
        assert_ne!(negative.io.raw_white_balance, defaults.io.raw_white_balance);
        negative.lab_scan.active = true;
        negative.lab_scan.scanner = crate::params::LabScannerModel::Frontier;
        negative.lab_scan.keys.d = 2.0;
        negative.lab_scan.contrast = 3.0;
        negative.lab_scan.auto = crate::params::LabAutoBalance::Color;
        negative.prep.shadows = 30.0;
        let (text, preset) = saved(&negative, true);
        assert!(serde_json::from_str::<Value>(&text).unwrap().get("prep").is_none());

        // An ordinary photograph gets the default balance.
        let applied = apply(&preset, &defaults);
        assert_eq!(applied.film_render.base, defaults.film_render.base);
        assert_eq!(applied.enlarger.m_filter_shift, defaults.enlarger.m_filter_shift);
        assert_eq!(applied.enlarger.y_filter_shift, defaults.enlarger.y_filter_shift);
        assert_eq!(applied.enlarger.print_exposure, defaults.enlarger.print_exposure);
        assert_eq!(applied.io.raw_white_balance, defaults.io.raw_white_balance);
        assert_eq!(applied.lab_scan.keys, defaults.lab_scan.keys);
        assert_eq!(applied.lab_scan.auto, defaults.lab_scan.auto);
        // The scanner and its look travel.
        assert!(applied.lab_scan.active);
        assert_eq!(applied.lab_scan.scanner, crate::params::LabScannerModel::Frontier);
        assert_eq!(applied.lab_scan.contrast, 3.0);

        // Another negative keeps its own, as before.
        let mut target = negative.clone();
        target.film_render.base.cyan = 1.2;
        target.enlarger.print_exposure = 1.3;
        let applied = apply(&preset, &target);
        assert_eq!(applied.film_render.base, target.film_render.base);
        assert_eq!(applied.enlarger.print_exposure, 1.3);
        assert_eq!(applied.enlarger.m_filter_shift, 4.4);
        assert_eq!(applied.io.raw_white_balance, target.io.raw_white_balance);
        assert_eq!(applied.lab_scan.keys.d, 2.0);
    }

    #[test]
    fn refused_prep_and_cat16_name_the_value() {
        for (text, reason) in [
            (r#"{"prep": 5}"#, "“prep”"),
            (r#"{"prep": null}"#, "“prep”"),
            (r#"{"prep": {"contrast": "hard"}}"#, "“prep.contrast” has a value of the wrong kind"),
            (r#"{"prep": {"lift": null}}"#, "“prep.lift” has a value of the wrong kind"),
            (r#"{"prep": {"gain": [1]}}"#, "“prep.gain”"),
            (r#"{"prep": {"shadows": NaN}}"#, "“prep.shadows” is NaN"),
            (r#"{"prep": {"saturation": Infinity}}"#, "“prep.saturation” is Infinity"),
            (r#"{"prep": {"contrast": 101}}"#, "“prep.contrast”: Invalid Prep contrast"),
            (r#"{"prep": {"highlights": -181}}"#, "“prep.highlights”"),
            (r#"{"prep": {"color_boost": 1e39}}"#, "“prep.color_boost”"),
            (r#"{"input_image": {"use_cat16": 1}}"#, "“input_image.use_cat16” must be true or false"),
            (r#"{"input_image": {"use_cat16": "false"}}"#, "input_image.use_cat16"),
            (r#"{"input_image": {"use_cat16": null}}"#, "input_image.use_cat16"),
        ] {
            let error = import(text, &data_dir()).map(|_| ()).unwrap_err();
            assert!(error.contains(reason), "{text}: {error}");
        }
        assert!(import(r#"{"prep": {"highlights": -180}}"#, &data_dir()).is_ok());
    }

    #[test]
    fn export_resolves_stock_values_and_reads_back() {
        let data = data_dir();
        let mut params = RuntimeParams::default();
        params.camera.exposure_compensation_ev = 0.7;
        params.io.input_gamut_compress.algorithm = "off".into();
        params.io.scan_film = true;
        params.film_render.dir_couplers.langmuir_receiver_k_rgb = [f64::INFINITY, 2.0, f64::INFINITY];
        params.film_render.halation.halation_strength = Some([0.1, 0.02, 0.0]);
        let text = export("kodak_portra_400", "kodak_portra_endura", &params, None, None, &data).unwrap();
        assert!(text.contains("Infinity,"), "{text}");
        assert!(text.contains("0.7,") || text.contains("0.7\n"), "{text}");
        let preset = import(&text, &data).unwrap();
        assert_eq!((preset.film.as_str(), preset.paper.as_str()), ("kodak_portra_400", "kodak_portra_endura"));
        let p = &preset.params;
        assert_eq!(p.camera.exposure_compensation_ev, 0.7);
        assert_eq!(p.io.input_gamut_compress.algorithm, "off");
        assert!(p.io.scan_film);
        assert_eq!(p.film_render.dir_couplers.langmuir_receiver_k_rgb, [f64::INFINITY, 2.0, f64::INFINITY]);
        assert_eq!(p.film_render.halation.halation_strength, Some([0.1, 0.02, 0.0]));
        // Unset values come back as Portra 400's presets.
        assert_eq!(p.film_render.dir_couplers.gamma_samelayer_rgb, Some([0.5159, 0.5934, 0.2829]));
        assert_eq!(p.film_render.halation.halation_first_sigma_um, Some([65.0; 3]));
        assert!(p.film_render.grain.rms_granularity.is_some());
    }

    #[test]
    fn colour_noise_reduction_travels_in_the_scanner_section() {
        let data = data_dir();
        let mut params = RuntimeParams::default();
        params.scanner.chroma_noise_reduction = 60.0;
        params.scanner.chroma_noise_radius_um = 45.0;
        let text = export("kodak_portra_400", "kodak_portra_endura", &params, None, None, &data).unwrap();
        let file: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(file["scanner"]["chroma_noise_reduction"], 60.0);
        let p = import(&text, &data).unwrap().params;
        assert_eq!((p.scanner.chroma_noise_reduction, p.scanner.chroma_noise_radius_um), (60.0, 45.0));
        // A Python file has none: off, at the default radius.
        let p = import(r#"{"scanner": {"lens_blur": 0.5}}"#, &data).unwrap().params;
        assert_eq!(p.scanner.chroma_noise_reduction, 0.0);
        assert_eq!(p.scanner.chroma_noise_radius_um, RuntimeParams::default().scanner.chroma_noise_radius_um);
        let error = import(r#"{"scanner": {"chroma_noise_reduction": "lots"}}"#, &data).unwrap_err();
        assert!(error.contains("scanner.chroma_noise_reduction"), "{error}");
    }

    #[test]
    fn lab_scan_travels_in_presets() {
        let data = data_dir();
        let mut params = RuntimeParams::default();
        params.lab_scan.active = true;
        params.lab_scan.scanner = crate::params::LabScannerModel::Frontier;
        params.lab_scan.keys.d = 2.0;
        params.lab_scan.hypertone = Some(40.0);
        let text = export("kodak_gold_200", "kodak_portra_endura", &params, None, None, &data).unwrap();
        let p = import(&text, &data).unwrap().params;
        assert!(p.lab_scan.active);
        assert_eq!(p.lab_scan.scanner, crate::params::LabScannerModel::Frontier);
        assert_eq!(p.lab_scan.keys.d, 2.0);
        assert_eq!(p.lab_scan.hypertone, Some(40.0));
        // A Python file has no lab_scan section -> stays off.
        let legacy = import(r#"{"scanner": {"lens_blur": 0.5}}"#, &data).unwrap().params;
        assert!(!legacy.lab_scan.active);
    }

    #[test]
    fn vignette_travels_in_presets() {
        let data = data_dir();
        let mut params = RuntimeParams::default();
        params.vignette = spektrafilm_io::vignette::VignetteParams {
            amount: -35.0,
            midpoint: 40.0,
            roundness: -20.0,
            feather: 65.0,
        };
        let text = export("kodak_gold_200", "kodak_portra_endura", &params, None, None, &data).unwrap();
        let file: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(file["vignette"]["amount"], -35.0);
        assert_eq!(file["vignette"]["midpoint"], 40.0);
        let imported = import(&text, &data).unwrap();
        assert_eq!(imported.params.vignette, params.vignette);

        // Applying a preset updates the photograph's vignette.
        let current = RuntimeParams::default();
        let applied = apply(&imported, &current);
        assert_eq!(applied.vignette, params.vignette);

        // Legacy presets without vignette default to off (0) and clear any existing vignette.
        let legacy = import(r#"{"scanner": {"lens_blur": 0.5}}"#, &data).unwrap();
        assert!(legacy.params.vignette.is_identity());
        assert!(apply(&legacy, &applied).vignette.is_identity());

        // Out-of-range vignette values are refused.
        let error = import(r#"{"vignette": {"amount": 200}}"#, &data).unwrap_err();
        assert!(error.contains("vignette.amount"), "{error}");
    }

    #[test]
    fn imported_development_times_are_the_listed_ones() {
        let text = r#"{"simulation": {"film_stock": "kodak_doublex", "print_paper": "kodak_2302"},
            "film_chemistry": {"development_time": 8.0}, "chemistry": {"development_time": null}}"#;
        let p = import(text, &data_dir()).unwrap().params;
        // Double-X lists 4, 5, 6.5, 9 and 12 minutes; 8 develops as 9.
        assert_eq!(p.film_render.development_time, Some(9.0));
        assert_eq!(p.print_render.development_time, None);
        let colour = r#"{"film_chemistry": {"development_time": 1.0}}"#;
        assert_eq!(import(colour, &data_dir()).unwrap().params.film_render.development_time, None);
    }

    #[test]
    fn export_writes_a_black_and_white_family_s_default_time() {
        let data = data_dir();
        let mut params = RuntimeParams::default();
        params.print_render.development_time = Some(7.0);
        let text = export("kodak_doublex", "kodak_2302", &params, None, None, &data).unwrap();
        let state: Value = serde_json::from_str(&text).unwrap();
        // Double-X develops for 4, 5, 6.5, 9 or 12 minutes; 2302 keeps its set time.
        assert_eq!(state["film_chemistry"]["development_time"], 6.5);
        assert_eq!(state["chemistry"]["development_time"], 7.0);
        let text = export("kodak_gold_200", "kodak_portra_endura", &params, None, None, &data).unwrap();
        let state: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(state["film_chemistry"]["development_time"], Value::Null);
    }

    fn except(entries: &[&str]) -> Option<Pick> {
        Some(Pick::Except(entries.iter().map(|e| e.to_string()).collect()))
    }

    fn only(entries: &[&str]) -> Option<Pick> {
        Some(Pick::Only(entries.iter().map(|e| e.to_string()).collect()))
    }

    /// `params` on `film` and `paper` saved with `selection`, and read back.
    fn chosen(film: &str, paper: &str, params: &RuntimeParams, selection: Selection) -> (Value, Preset) {
        let text = export(film, paper, params, Some(&selection), None, &data_dir()).unwrap_or_else(|e| panic!("{e}"));
        let preset = import(&text, &data_dir()).unwrap_or_else(|e| panic!("{e}"));
        (serde_json::from_str(&text).unwrap_or(Value::Null), preset)
    }

    fn applied(preset: &Preset, film: &str, paper: &str, current: &RuntimeParams) -> Applied {
        apply_on(preset, film, paper, current, &data_dir()).unwrap_or_else(|e| panic!("{e}"))
    }

    fn negative_photograph() -> RuntimeParams {
        let mut params = RuntimeParams::default();
        params.workflow.route = crate::params::ROUTE_CONVERT_PRINT.into();
        params.film_render.base.cyan = 1.1;
        params.enlarger.m_filter_shift = 4.4;
        params.enlarger.print_exposure = 0.87;
        params.io.raw_white_balance.mode = spektrafilm_io::RawWhiteBalanceMode::AsShot;
        params
    }

    #[test]
    fn an_unticked_setting_is_kept_and_everything_else_is_set() {
        let mut saved = RuntimeParams::default();
        saved.camera.exposure_compensation_ev = 1.0;
        saved.film_render.grain.amount = 1.5;
        saved.scanner.unsharp_mask = [0.9, 0.4];
        let selection = Selection {
            lab: except(&["film_render.grain.amount"]),
            scan: except(&["scanner.unsharp_mask.0"]),
            ..Default::default()
        };
        let (file, preset) = chosen("kodak_portra_400", "kodak_portra_endura", &saved, selection);
        // Left out: the default is written, not the photograph's.
        assert_eq!(file["grain"]["amount"], 1.0);
        assert_eq!(file["scanner"]["unsharp_mask"][0], 0.7);
        assert_eq!(file["simulation"]["film_stock"], "kodak_gold_200");
        assert_eq!(file["negs_includes"]["lab"], json!({"except": ["film_render.grain.amount"]}));
        assert!(file.get("prep").is_none());

        let mut current = RuntimeParams::default();
        current.film_render.grain.amount = 0.3;
        current.scanner.unsharp_mask = [1.7, 0.1];
        current.camera.lens_blur_um = 5.0;
        current.vignette.amount = -30.0;
        let got = applied(&preset, "kodak_ektar_100", "kodak_supra_endura", &current);
        assert_eq!((got.film.as_str(), got.paper.as_str()), ("kodak_ektar_100", "kodak_supra_endura"));
        assert_eq!(got.params.film_render.grain.amount, 0.3);
        assert_eq!(got.params.camera.exposure_compensation_ev, 1.0);
        assert_eq!(got.params.scanner.unsharp_mask, [1.7, 0.4]);
        // Everything else of a ticked group goes to the saved default.
        assert_eq!(got.params.camera.lens_blur_um, 0.0);
        // A group left out stays the photograph's.
        assert_eq!(got.params.vignette.amount, -30.0);
        assert_eq!(got.params.film_render.development_time, None);
    }

    #[test]
    fn a_single_setting_changes_only_that() {
        let mut saved = RuntimeParams::default();
        saved.camera.lens_blur_um = 7.0;
        saved.camera.exposure_compensation_ev = 2.0;
        let (_, preset) =
            chosen("kodak_portra_400", "kodak_portra_endura", &saved, Selection { lab: only(&["camera.lens_blur_um"]), ..Default::default() });
        let mut current = RuntimeParams::default();
        current.camera.exposure_compensation_ev = -0.5;
        current.enlarger.print_exposure = 1.2;
        current.io.scan_film = true;
        let got = applied(&preset, "kodak_ektar_100", "kodak_supra_endura", &current);
        let mut expected = current.clone();
        expected.camera.lens_blur_um = 7.0;
        assert_eq!(serde_json::to_value(&got.params).unwrap(), serde_json::to_value(&expected).unwrap());
        assert_eq!(taken(&preset, false), ["camera.lens_blur_um"]);
    }

    #[test]
    fn a_border_alone_changes_nothing_else() {
        let border = json!({"enabled": true, "style": "keyline", "width": 0.05});
        let text = export("kodak_portra_400", "kodak_portra_endura", &RuntimeParams::default(), Some(&Selection::default()), Some(&border), &data_dir())
            .unwrap();
        let preset = import(&text, &data_dir()).unwrap();
        let includes = preset.includes.as_ref().unwrap();
        assert_eq!(includes.selection, Selection::default());
        assert_eq!(includes.border.as_ref().unwrap()["style"], "keyline");
        assert_eq!(includes.border.as_ref().unwrap()["width"], 0.05);
        let mut current = RuntimeParams::default();
        current.camera.exposure_compensation_ev = -0.5;
        let got = applied(&preset, "kodak_doublex", "kodak_2302", &current);
        assert_eq!((got.film.as_str(), got.paper.as_str()), ("kodak_doublex", "kodak_2302"));
        assert_eq!(serde_json::to_value(&got.params).unwrap(), serde_json::to_value(&current).unwrap());
        assert!(taken(&preset, false).is_empty());
        // A border with no selection goes with everything.
        let text = export("kodak_portra_400", "kodak_portra_endura", &current, None, Some(&border), &data_dir()).unwrap();
        let includes = import(&text, &data_dir()).unwrap().includes.unwrap();
        assert_eq!(includes.selection, Selection::everything(false));
    }

    #[test]
    fn a_film_without_paper_keeps_the_paper_and_brings_its_presets() {
        let (file, preset) =
            chosen("fujifilm_velvia_100", "kodak_supra_endura", &RuntimeParams::default(), Selection { film: true, ..Default::default() });
        assert_eq!(file["simulation"]["film_stock"], "fujifilm_velvia_100");
        let mut current = RuntimeParams::default();
        current.film_render.grain.rms_granularity = Some([9.0; 3]);
        current.film_render.dir_couplers.gamma_samelayer_rgb = Some([0.1; 3]);
        current.print_render.development_time = None;
        current.camera.exposure_compensation_ev = 0.5;
        let got = applied(&preset, "kodak_portra_400", "kodak_portra_endura", &current);
        assert_eq!((got.film.as_str(), got.paper.as_str()), ("fujifilm_velvia_100", "kodak_portra_endura"));
        assert_eq!(got.params.film_render.grain.rms_granularity, None);
        assert_eq!(got.params.film_render.dir_couplers.gamma_samelayer_rgb, None);
        assert_eq!(got.params.camera.exposure_compensation_ev, 0.5);
        // A slide is shown as it is.
        assert!(got.params.io.scan_film);
        // The same film leaves the photograph's own values alone.
        let got = applied(&preset, "fujifilm_velvia_100", "kodak_portra_endura", &current);
        assert_eq!(got.params.film_render.grain.rms_granularity, Some([9.0; 3]));
        assert!(!got.params.io.scan_film);
    }

    #[test]
    fn lab_without_film_takes_the_target_film_s_defaults() {
        // Saved on Portra: the grain was left to the stock.
        let (file, preset) = chosen(
            "kodak_portra_400",
            "kodak_portra_endura",
            &RuntimeParams::default(),
            Selection { lab: except(&[]), ..Default::default() },
        );
        // Written out for Python, and noted.
        assert!(file["grain"]["rms_granularity"].is_array());
        let defaults = &file["negs_includes"]["stock_defaults"];
        assert!(defaults.as_array().unwrap().iter().any(|p| p == "film_render.grain.rms_granularity"), "{defaults}");
        let mut current = RuntimeParams::default();
        current.film_render.grain.rms_granularity = Some([9.0; 3]);
        current.film_render.development_time = Some(9.0);
        let got = applied(&preset, "kodak_doublex", "kodak_2302", &current);
        assert_eq!(got.film, "kodak_doublex");
        assert_eq!(got.params.film_render.grain.rms_granularity, None);
        assert_eq!(got.params.film_render.dir_couplers.gamma_samelayer_rgb, None);
        assert_eq!(got.params.film_render.development_time, None);

        // A development time set on one B&W film is the nearest the other has.
        let mut saved = RuntimeParams::default();
        saved.film_render.development_time = Some(14.0);
        saved.film_render.grain.rms_granularity = Some([8.0; 3]);
        let (_, preset) = chosen("ilford_hp5_plus", "kodak_2302", &saved, Selection { lab: except(&[]), ..Default::default() });
        let got = applied(&preset, "kodak_doublex", "kodak_2302", &current);
        assert_eq!(got.params.film_render.development_time, Some(12.0));
        assert_eq!(got.params.film_render.grain.rms_granularity, Some([8.0; 3]));
        // A film without a family takes none.
        let got = applied(&preset, "kodak_portra_400", "kodak_portra_endura", &current);
        assert_eq!(got.params.film_render.development_time, None);
    }

    /// Lab saved without the film from `saved` on Portra 400, applied to a
    /// fresh photograph on Ektachrome: each stock value it got.
    fn lab_on_ektachrome(saved: &RuntimeParams) -> Vec<(&'static str, Value)> {
        let (_, preset) = chosen("kodak_portra_400", "kodak_portra_endura", saved, Selection { lab: except(&[]), ..Default::default() });
        let got = applied(&preset, "kodak_ektachrome_100", "kodak_portra_endura", &RuntimeParams::default());
        let params = serde_json::to_value(&got.params).unwrap();
        FILM_STOCK_VALUES.iter().map(|path| (*path, get(&params, path).unwrap().clone())).collect()
    }

    /// Portra 400 with a whole preset of its own applied, which writes the
    /// film's values into the params as numbers.
    fn after_a_whole_preset() -> RuntimeParams {
        let text = export("kodak_portra_400", "kodak_portra_endura", &RuntimeParams::default(), None, None, &data_dir()).unwrap();
        let params = apply(&import(&text, &data_dir()).unwrap(), &RuntimeParams::default());
        assert!(params.film_render.grain.rms_granularity.is_some() && params.film_render.dir_couplers.gamma_samelayer_rgb.is_some());
        params
    }

    #[test]
    fn a_film_s_own_values_written_out_stay_with_the_film() {
        for (path, value) in lab_on_ektachrome(&after_a_whole_preset()) {
            assert!(value.is_null(), "{path}: {value}");
        }
    }

    #[test]
    fn a_changed_film_value_travels_and_the_film_s_own_do_not() {
        let mut saved = after_a_whole_preset();
        saved.film_render.dir_couplers.gamma_samelayer_rgb = Some([0.125; 3]);
        for (path, value) in lab_on_ektachrome(&saved) {
            if path == "film_render.dir_couplers.gamma_samelayer_rgb" {
                assert_eq!(value, json!([0.125, 0.125, 0.125]));
            } else {
                assert!(value.is_null(), "{path}: {value}");
            }
        }
    }

    #[test]
    fn a_preset_from_a_negative_holds_nothing_of_its_frame() {
        let mut saved = negative_photograph();
        saved.prep.contrast = 20.0;
        saved.enlarger.preflash_exposure = 0.2;
        let (file, preset) = chosen("kodak_portra_400", "kodak_portra_endura", &saved, Selection::everything(true));
        assert!(file.get("prep").is_none());
        assert_eq!(file["negs_includes"]["from_negative"], true);
        assert!(file["negs_includes"].get("prep").is_none());

        let mut current = RuntimeParams::default();
        current.film_render.base.cyan = 1.3;
        current.enlarger.print_exposure = 1.4;
        current.io.raw_white_balance.mode = spektrafilm_io::RawWhiteBalanceMode::Tungsten;
        current.prep.contrast = 5.0;
        let got = applied(&preset, "kodak_portra_400", "kodak_portra_endura", &current);
        assert_eq!(got.params.film_render.base.cyan, 1.3);
        assert_eq!(got.params.enlarger.print_exposure, 1.4);
        assert_eq!(got.params.io.raw_white_balance, current.io.raw_white_balance);
        assert_eq!(got.params.prep.contrast, 5.0);
        assert_eq!(got.params.enlarger.preflash_exposure, 0.2);
    }

    #[test]
    fn a_partial_preset_leaves_a_negative_as_it_is_read() {
        let mut saved = RuntimeParams::default();
        saved.prep.contrast = 20.0;
        saved.enlarger.print_exposure = 1.6;
        saved.camera.lens_blur_um = 3.0;
        let (_, preset) = chosen("kodak_ektar_100", "kodak_supra_endura", &saved, Selection::everything(true));
        let current = negative_photograph();
        let got = applied(&preset, "kodak_portra_400", "kodak_portra_endura", &current);
        assert_eq!((got.film.as_str(), got.paper.as_str()), ("kodak_portra_400", "kodak_supra_endura"));
        assert!(got.params.workflow.converts_film());
        assert_eq!(got.params.film_render.base.cyan, 1.1);
        assert_eq!(got.params.enlarger.print_exposure, 0.87);
        assert_eq!(got.params.io.raw_white_balance, current.io.raw_white_balance);
        assert_eq!(got.params.prep, current.prep);
        assert_eq!(got.params.camera.lens_blur_um, 3.0);
        let taken = taken(&preset, true);
        assert!(!taken.iter().any(|p| p.starts_with("prep.") || p.starts_with("film_render.base") || p == "enlarger.print_exposure"));
    }

    #[test]
    fn an_old_file_applies_as_before() {
        let preset = import(DEFAULT_GUI_STATE, &data_dir()).unwrap();
        assert_eq!(preset.includes, None);
        let mut current = RuntimeParams::default();
        current.camera.exposure_compensation_ev = 2.0;
        current.film_render.grain.rms_granularity = Some([9.0; 3]);
        current.prep.contrast = 8.0;
        for current in [current, negative_photograph()] {
            let got = applied(&preset, "kodak_ektar_100", "kodak_portra_endura", &current);
            assert_eq!((got.film.as_str(), got.paper.as_str()), ("kodak_gold_200", "kodak_supra_endura"));
            assert_eq!(serde_json::to_value(&got.params).unwrap(), serde_json::to_value(apply(&preset, &current)).unwrap());
        }
        // It takes every grouped value but the two it lacks: what a file can't
        // hold too, which applying it sets to the default.
        let grouped = preset_selection::grouped_paths().len();
        assert_eq!(taken(&preset, false).len(), grouped - 9);
        // Saved without a choice, no key: older files and these are alike.
        let text = export("kodak_portra_400", "kodak_portra_endura", &RuntimeParams::default(), None, None, &data_dir()).unwrap();
        assert!(!text.contains("negs_includes"));
    }

    #[test]
    fn a_malformed_marker_never_applies_more_than_it_says() {
        let mut current = RuntimeParams::default();
        current.camera.exposure_compensation_ev = 2.0;
        let with = |marker: &str| {
            format!(r#"{{"camera": {{"exposure_compensation_ev": 1.0}}, "negs_includes": {marker}}}"#)
        };
        for marker in ["{}", r#"{"lab": true, "film": "yes"}"#, r#"{"lab": {"except": [1]}}"#, r#"{"later": {"except": []}}"#,
            r#"{"lab": {"only": ["no.such.path", "prep.contrast"]}}"#, r#"{"border": {"enabled": true, "style": "gilt"}}"#]
        {
            let preset = import(&with(marker), &data_dir()).unwrap_or_else(|e| panic!("{marker}: {e}"));
            let got = applied(&preset, "kodak_ektar_100", "kodak_portra_endura", &current);
            assert_eq!((got.film.as_str(), got.paper.as_str()), ("kodak_ektar_100", "kodak_portra_endura"), "{marker}");
            assert_eq!(serde_json::to_value(&got.params).unwrap(), serde_json::to_value(&current).unwrap(), "{marker}");
            assert_eq!(preset.includes.unwrap().border, None, "{marker}");
        }
        for marker in ["true", "[]", "null", r#""all""#] {
            let error = import(&with(marker), &data_dir()).unwrap_err();
            assert!(error.contains("negs_includes"), "{marker}: {error}");
        }
    }

    /// Every lab scanner setting off its default, the scanner itself off.
    fn lab_settings_changed() -> RuntimeParams {
        let mut params = serde_json::to_value(RuntimeParams::default()).unwrap();
        params["lab_scan"] = json!({"active": false, "scanner": "noritsu", "auto": "color", "hypertone": 0.5,
            "keys": {"c": 1.0, "m": 2.0, "y": -1.0, "d": 0.5},
            "contrast": 1.0, "midtone_contrast": 2.0, "highlights": 1.0, "shadows": -1.0,
            "tuning": {"gamma": 1.5, "white": 0.9, "black": 0.01, "shoulder": 2.0, "toe": 2.0, "saturation": 1.5,
                "sat_damping": 0.75, "skin_protect": 0.25, "blue_protect": 0.25, "shadow_desat": 0.5,
                "highlight_desat": 0.5, "sat_in_film": false, "shadow_tint": [0.1, 0.0, -0.1],
                "midtone_tint": [-0.1, 0.0, 0.1], "highlight_tint": [0.1, -0.1, 0.0]}});
        serde_json::from_value(params).unwrap()
    }

    /// The vignette's shape off its default, at `amount`.
    fn shaped(mut params: RuntimeParams, amount: f32) -> RuntimeParams {
        let vignette = &mut params.vignette;
        (vignette.amount, vignette.midpoint, vignette.roundness, vignette.feather) = (amount, 10.0, 20.0, 30.0);
        params
    }

    /// The lab scanner's and vignette's paths (the paper's choice aside)
    /// whose value in the file of `params` on `film` is the default's though
    /// the photograph's differs, and those the file has as changed.
    fn lab_and_vignette(film: &str, params: &RuntimeParams, selection: Option<Selection>, border: Option<&Value>) -> (Vec<String>, Vec<String>) {
        let text = export(film, "kodak_portra_endura", params, selection.as_ref(), border, &data_dir()).unwrap();
        let file = serde_json::to_value(import(&text, &data_dir()).unwrap().params).unwrap();
        let photograph = serde_json::to_value(params).unwrap();
        let defaults = serde_json::to_value(RuntimeParams::default()).unwrap();
        let (mut at_default, mut saved) = (Vec::new(), Vec::new());
        for (path, _) in preset_selection::carried_paths() {
            if !(under(path, "lab_scan") || under(path, "vignette")) || ["lab_scan.active", "lab_scan.scanner"].contains(&path.as_str()) {
                continue;
            }
            let [of_file, of_photograph, default] = [&file, &photograph, &defaults].map(|v| get(v, path).unwrap());
            if of_file != default {
                assert_eq!(of_file, of_photograph, "{path}");
                saved.push(path.clone());
            } else if of_photograph != default {
                at_default.push(path.clone());
            }
        }
        (at_default, saved)
    }

    #[test]
    fn a_setting_without_effect_is_saved_at_its_default() {
        let everything = || Some(Selection::everything(false));
        let vignette_shape = ["vignette.midpoint", "vignette.roundness", "vignette.feather"];
        let lab: Vec<&str> = preset_selection::carried_paths()
            .iter()
            .map(|(path, _)| path.as_str())
            .filter(|path| under(path, "lab_scan") && !["lab_scan.active", "lab_scan.scanner"].contains(path))
            .collect();

        // The scanner off and no vignette: none of it is saved.
        let off = shaped(lab_settings_changed(), 0.0);
        let (at_default, saved) = lab_and_vignette("kodak_portra_400", &off, everything(), None);
        assert_eq!(saved, Vec::<String>::new());
        assert_eq!(at_default.len(), lab.len() + vignette_shape.len(), "every lab setting is changed here: {at_default:?}");
        // The scanner is chosen with the paper, whether or not it's on.
        let (_, preset) = chosen("kodak_portra_400", "kodak_portra_endura", &off, Selection::everything(false));
        assert_eq!(preset.params.lab_scan.scanner, crate::params::LabScannerModel::Noritsu);
        // Ticked alone, or with a border and no choice, the same.
        let ticked = Selection { scan: only(&["lab_scan.contrast"]), vignette: only(&["vignette.feather"]), ..Default::default() };
        assert_eq!(lab_and_vignette("kodak_portra_400", &off, Some(ticked), None).1, Vec::<String>::new());
        let border = json!({"enabled": true});
        assert_eq!(lab_and_vignette("kodak_portra_400", &off, None, Some(&border)).1, Vec::<String>::new());
        // Saved without a choice or border, everything is written as before.
        let (at_default, saved) = lab_and_vignette("kodak_portra_400", &off, None, None);
        assert_eq!((at_default.len(), saved.len()), (0, lab.len() + vignette_shape.len()));

        // With an effect, the same settings are saved.
        let mut on = shaped(lab_settings_changed(), -30.0);
        on.lab_scan.active = true;
        let (at_default, saved) = lab_and_vignette("kodak_portra_400", &on, everything(), None);
        assert_eq!(at_default, Vec::<String>::new());
        assert_eq!(saved.len(), lab.len() + 1 + vignette_shape.len());

        // On black and white the colour tunings do nothing. The photograph's
        // film decides, ticked or not.
        for film in [true, false] {
            let selection = Selection { film, ..Selection::everything(false) };
            let (mut at_default, saved) = lab_and_vignette("ilford_hp5_plus", &on, Some(selection), None);
            let mut color_only = preset_selection::LAB_TUNING_COLOR_ONLY.map(String::from).to_vec();
            color_only.sort();
            at_default.sort();
            assert_eq!(at_default, color_only);
            assert_eq!(saved.len(), lab.len() - color_only.len() + 1 + vignette_shape.len());
        }
    }

    /// What [`preset_selection::without_effect`] names really leaves the
    /// picture as it is.
    #[test]
    fn a_setting_without_effect_renders_the_same() {
        let render = |film: &str, params: &RuntimeParams| {
            let film = load_stock(&data_dir(), film, false).unwrap();
            let paper = load_stock(&data_dir(), "kodak_portra_endura", true).unwrap();
            let mut params = params.clone();
            params.camera.auto_exposure = false;
            params.film_render.grain.active = false;
            params.film_render.glare.active = false;
            params.print_render.glare.active = false;
            let ramp = (0..16 * 8 * 3).map(|i| spektrafilm_math::precision::from_f64(0.01 + 0.9 * f64::from(i) / 384.0)).collect();
            let image = spektrafilm_math::image::ImageBuf::from_data(16, 8, ramp);
            crate::pipeline::Pipeline::new_with_spectral(film, paper, params, &data_dir())
                .unwrap()
                .process(image, &spektrafilm_gpu::cpu_backend::CpuBackend)
                .data
        };
        // The lab scanner off.
        let mut off = lab_settings_changed();
        off.lab_scan.scanner = Default::default();
        assert_eq!(render("kodak_portra_400", &off), render("kodak_portra_400", &RuntimeParams::default()));

        // Each colour tuning, on black and white and on colour.
        let changed = serde_json::to_value(lab_settings_changed()).unwrap();
        let mut scanning = RuntimeParams::default();
        scanning.lab_scan.active = true;
        let bw = render("ilford_hp5_plus", &scanning);
        let looks = |params: &RuntimeParams, film: &str| {
            let kind = crate::lab_scan::look::FilmKind::of(&load_stock(&data_dir(), film, false).unwrap());
            crate::lab_scan::look::ScannerLook::resolve(&params.lab_scan, kind)
        };
        for path in preset_selection::LAB_TUNING_COLOR_ONLY {
            let mut params = serde_json::to_value(&scanning).unwrap();
            set(&mut params, path, get(&changed, path).unwrap().clone()).unwrap();
            let params: RuntimeParams = serde_json::from_value(params).unwrap();
            assert_eq!(render("ilford_hp5_plus", &params), bw, "{path}");
            assert_eq!(looks(&params, "ilford_hp5_plus"), looks(&scanning, "ilford_hp5_plus"), "{path}");
            assert_ne!(looks(&params, "kodak_portra_400"), looks(&scanning, "kodak_portra_400"), "{path}");
        }

        // A vignette of amount 0, whatever its shape.
        let shape = shaped(RuntimeParams::default(), 0.0).vignette;
        assert!(spektrafilm_io::vignette::PreparedVignette::new(&shape, 64, 48).is_none());
    }

    /// A value other than `value`, that the setting at `path` can hold.
    fn another(path: &str, value: &Value) -> Value {
        match value {
            Value::Bool(on) => json!(!on),
            Value::Number(n) => n.as_i64().map_or_else(|| json!(n.as_f64().unwrap() + 0.25), |n| json!(n + 1)),
            Value::String(_) => json!(match path {
                "io.raw_white_balance.mode" => "custom",
                "camera.auto_exposure_method" => "matrix",
                "camera.color_filter" => "hoya_y2",
                "camera.full_spectrum.source" => "full_spectrum_raw",
                "camera.full_spectrum.filter" => "ir_720",
                "camera.full_spectrum.receiver" => "aerochrome_1443",
                "camera.diffusion_filter.filter_family" | "enlarger.diffusion_filter.filter_family" => "cinebloom",
                "enlarger.illuminant" => "D65",
                "lab_scan.scanner" => "noritsu",
                "lab_scan.auto" => "color",
                "io.input_gamut_compress.algorithm" => "off",
                "io.input_gamut_compress.boundary" => "locus",
                "io.input_gamut_compress.center" => "reference",
                "io.output_gamut_compress.algorithm" => "aces_rgc",
                "settings.rgb_to_raw_method" => "mallett2019",
                _ => panic!("{path}: name another value"),
            }),
            // An array's elements, each another; a null one is an infinite knee.
            Value::Array(items) => items.iter().map(|v| if v.is_null() { json!(0.5) } else { another(path, v) }).collect(),
            Value::Null => match path {
                "lab_scan.tuning.sat_in_film" => json!(false),
                _ if path.ends_with("_tint") => json!([0.1, 0.0, -0.1]),
                _ if path.starts_with("lab_scan.") => json!(0.5),
                _ if path.ends_with("development_time") => json!(9.25),
                _ => panic!("{path}: name a value"),
            },
            Value::Object(_) => panic!("{path}: {value}"),
        }
    }

    /// The group table is what a file holds: changing one of its settings
    /// changes the file, and changing another a group takes in doesn't.
    #[test]
    fn the_group_table_is_what_a_file_holds() {
        // A photograph on which every setting acts, its stocks' values
        // written out.
        let whole = export("kodak_portra_400", "kodak_portra_endura", &RuntimeParams::default(), None, None, &data_dir()).unwrap();
        let mut base = serde_json::to_value(import(&whole, &data_dir()).unwrap().params).unwrap();
        base["lab_scan"]["active"] = true.into();
        base["vignette"]["amount"] = (-30.0).into();
        let save = |params: &Value| {
            let params: RuntimeParams = serde_json::from_value(params.clone()).unwrap();
            let everything = Selection::everything(true);
            export("kodak_portra_400", "kodak_portra_endura", &params, Some(&everything), None, &data_dir()).unwrap()
        };
        let plain = save(&base);
        for (path, group) in preset_selection::grouped_paths() {
            let mut params = base.clone();
            let value = another(path, get(&base, path).unwrap());
            set(&mut params, path, value).unwrap();
            let held = preset_selection::carried_paths().iter().any(|(p, g)| p == path && g == group);
            assert_eq!(save(&params) != plain, held, "{path}");
        }
    }

    /// Ticked alone, a setting that does nothing isn't part of the preset, so
    /// applying it leaves the other photograph's.
    #[test]
    fn a_setting_without_effect_ticked_alone_changes_nothing() {
        let mut current = shaped(lab_settings_changed(), -30.0);
        current.lab_scan.active = true;
        current.lab_scan.tuning.saturation = Some(1.25);
        current.camera.lens_blur_um = 3.0;
        let photograph = serde_json::to_value(&current).unwrap();
        let apply_to_it = |preset: &Preset| {
            serde_json::to_value(applied(preset, "kodak_ektar_100", "kodak_portra_endura", &current).params).unwrap()
        };
        let mut saved = shaped(lab_settings_changed(), 0.0);
        saved.camera.lens_blur_um = 5.0;

        // Nothing left: a file that applies nothing.
        let ticked = Selection {
            scan: only(&["lab_scan.contrast", "lab_scan.keys", "lab_scan.tuning.shadow_tint.0"]),
            vignette: only(&["vignette.feather", "vignette.midpoint"]),
            ..Default::default()
        };
        let (file, preset) = chosen("kodak_portra_400", "kodak_portra_endura", &saved, ticked);
        assert_eq!(file["negs_includes"], json!({"film": false, "paper": false}));
        assert_eq!(taken(&preset, false), Vec::<String>::new());
        assert_eq!(apply_to_it(&preset), photograph);

        // Beside one that acts, only that one is taken. An entry for the whole
        // vignette becomes its amount, which turns the other's off.
        let ticked = Selection {
            lab: only(&["camera.lens_blur_um"]),
            scan: only(&["lab_scan.contrast"]),
            vignette: only(&["vignette"]),
            ..Default::default()
        };
        let (file, preset) = chosen("kodak_portra_400", "kodak_portra_endura", &saved, ticked);
        assert_eq!(file["negs_includes"], json!({"film": false, "paper": false,
            "lab": {"only": ["camera.lens_blur_um"]}, "vignette": {"only": ["vignette.amount"]}}));
        let mut expected = photograph.clone();
        expected["camera"]["lens_blur_um"] = 5.0.into();
        expected["vignette"]["amount"] = 0.0.into();
        assert_eq!(apply_to_it(&preset), expected);

        // A black-and-white photograph's colour tunings likewise.
        saved.lab_scan.active = true;
        let ticked = Selection { scan: only(&["lab_scan.tuning.saturation", "lab_scan.contrast"]), ..Default::default() };
        let (file, preset) = chosen("ilford_hp5_plus", "ilford_mgrc_deluxe_grade2", &saved, ticked);
        assert_eq!(file["negs_includes"]["scan"], json!({"only": ["lab_scan.contrast"]}));
        assert_eq!(apply_to_it(&preset)["lab_scan"]["tuning"], photograph["lab_scan"]["tuning"]);
    }

    /// A vignette that does nothing is saved at amount 0, where a choice or a
    /// border says what the file includes.
    #[test]
    fn a_vignette_too_weak_to_render_is_saved_at_amount_0() {
        let amount = |params: &RuntimeParams, selection: Option<Selection>, border: Option<&Value>| {
            let text = export("kodak_portra_400", "kodak_portra_endura", params, selection.as_ref(), border, &data_dir()).unwrap();
            import(&text, &data_dir()).unwrap().params.vignette.amount
        };
        for weak in [5e-7_f32, -5e-7] {
            let params = shaped(RuntimeParams::default(), weak);
            assert_eq!(amount(&params, Some(Selection::everything(false)), None), 0.0);
            assert_eq!(amount(&params, None, Some(&json!({"enabled": true}))), 0.0);
            assert_eq!(amount(&params, None, None), weak);
        }
        let params = shaped(RuntimeParams::default(), 1e-6);
        assert_eq!(amount(&params, Some(Selection::everything(false)), None), 1e-6);
    }

    #[test]
    fn the_catalog_names_each_family_s_default_development_time() {
        let stocks = ["ilford_hp5_plus", "kodak_doublex", "kodak_2302", "kodak_portra_400"];
        let catalog = crate::catalog::catalog(&data_dir(), stocks.map(String::from)).unwrap();
        let default_of = |id: &str| {
            catalog["profiles"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap()["default_development_time"].clone()
        };
        assert_eq!(default_of("ilford_hp5_plus"), 6.5);
        assert_eq!(default_of("kodak_doublex"), 6.5);
        assert_eq!(default_of("kodak_2302"), 5.0);
        assert_eq!(default_of("kodak_portra_400"), Value::Null);
    }
}
