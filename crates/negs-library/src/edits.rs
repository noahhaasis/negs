//! A photograph's edits as the app holds them, and as a sidecar stores
//! them: the film and paper always, everything else as what differs from
//! the defaults table (`PhotoSidecar.encodeEdits`/`decodeEdits`,
//! `EditGroup`, `EditorModel.userEdits`, `newPhotoState`, `restoredState`).
//!
//! The engine's parameters stay JSON: the crate never needs their meaning,
//! only the defaults they are measured from (`EditDefaults`).

use crate::json::Json;
use crate::sidecar::{DefaultsTable, Problem};
use std::collections::{BTreeMap, BTreeSet};

/// Prep › Match camera brightness, on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrightnessMatch {
    /// The solved exposure, once solved. `params.prep.exposure_ev` holds the
    /// total the engine sees: this plus the user's own exposure.
    pub ev: Option<f64>,
    /// The solve held exposure back for the highlights.
    pub highlight_limited: bool,
    /// `ev` was solved for these very edits, so opening the photograph
    /// doesn't solve it again. The app clears it when an edit the match
    /// depends on changes (macOS compares `matchInputs`).
    pub solved: bool,
}

/// A scanned negative printed as a frame of a darkroom roll.
#[derive(Clone, Debug, PartialEq)]
pub struct Roll {
    pub id: String,
    pub magenta: f64,
    pub yellow: f64,
    pub paper: Option<String>,
}

/// An external developer plugin chosen instead of the built-in film pipeline.
#[derive(Clone, Debug, PartialEq)]
pub struct Developer {
    pub plugin: String,
    pub profile: String,
    pub params: Json,
}

/// Everything a photograph shows: `EditState` without the preview limit,
/// which is a preference. `crop` and `border` are the defaults table's
/// shapes, whole; `params` is the engine's parameters, whole.
#[derive(Clone, Debug, PartialEq)]
pub struct EditState {
    pub film: String,
    pub paper: String,
    pub params: Json,
    pub crop: Json,
    pub border: Json,
    pub brightness_match: Option<BrightnessMatch>,
    pub roll: Option<Roll>,
    /// Retouch › Heal: each repair's path, size and source, in the order
    /// they were made (`docs/heal.md`). Each photograph's own: never copied,
    /// pasted or in a preset.
    pub repairs: Vec<Json>,
    /// Retouch › Dodge & Burn: parts of the print given less light or more,
    /// in the order they were made (`docs/sidecar-format.md`). Each
    /// photograph's own and never in a preset; copied only when Copy Edits
    /// Choosing… is asked to.
    pub dodge_burn: Vec<Json>,
    /// Without a film, as Settings › New photographs › Film: None opens a
    /// photograph: it shows the camera's own picture, and `film` and `paper`
    /// only hold a place. Never stored: a photograph is edited by choosing
    /// its film, and one without a film has no edits.
    pub undeveloped: bool,
    /// Optional external developer plugin overriding the built-in film pipeline.
    pub developer: Option<Developer>,
}

impl EditState {
    /// The defaults table as it stands: what an edit is measured from.
    pub fn from_table(table: &DefaultsTable) -> EditState {
        EditState {
            film: table.film.clone(),
            paper: table.paper.clone(),
            params: table.params.clone(),
            crop: table.crop.clone(),
            border: table.border.clone(),
            brightness_match: None,
            roll: None,
            repairs: Vec::new(),
            dodge_burn: Vec::new(),
            undeveloped: false,
            developer: None,
        }
    }

    /// No parameters at all (Swift's `EditState()`): what a new photograph
    /// follows when nothing came before it.
    pub fn empty() -> EditState {
        EditState {
            film: "kodak_gold_200".into(),
            paper: "kodak_portra_endura".into(),
            params: Json::object(),
            crop: Json::object(),
            border: Json::object(),
            brightness_match: None,
            roll: None,
            repairs: Vec::new(),
            dodge_burn: Vec::new(),
            undeveloped: false,
            developer: None,
        }
    }

    /// The user's own edits: without the brightness match's solved
    /// exposure, which isn't one (`EditorModel.userEdits`).
    pub fn user_edits(&self) -> EditState {
        let mut edits = self.clone();
        if let Some(found) = &edits.brightness_match {
            let offset = edits.params.at("prep.exposure_ev").as_f64().unwrap_or(0.0) - found.ev.unwrap_or(0.0);
            edits.params.set_at("prep.exposure_ev", Json::Number((offset * 1e9).round() / 1e9));
            edits.brightness_match = Some(BrightnessMatch::default());
        }
        edits
    }
}

/// A photograph's edits as read from its sidecar.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedEdits {
    /// The defaults table with the stored changes laid over it, before the
    /// engine's own defaults fill in what the table lacks (`restored`).
    pub state: EditState,
    /// The stored brightness match was solved for these edits.
    pub match_solved: bool,
}

const CROP_ASPECTS: [&str; 9] = ["original", "freeform", "square", "16:9", "3:2", "4:3", "5:4", "7:5", "custom"];
const BORDER_STYLES: [&str; 4] = ["white", "film", "keyline", "35mm"];
/// `CropSettings.maxAngle`.
pub const MAX_CROP_ANGLE: f64 = 45.0;

fn finite(value: &Json) -> Option<f64> {
    value.as_f64().filter(|v| v.is_finite())
}

/// A point or size as `CGPoint`/`CGSize` decode it: the first two numbers.
fn pair(value: &Json) -> Option<[f64; 2]> {
    let items = value.as_array()?;
    Some([items.first()?.as_f64()?, items.get(1)?.as_f64()?])
}

fn pair_json([a, b]: [f64; 2]) -> Json {
    Json::Array(vec![Json::Number(a), Json::Number(b)])
}

/// The crop as `CropSettings` decodes it and encodes it again: every field
/// there and of its type, others dropped. `name`, the saved ratio a custom
/// crop was drawn with, may be missing.
fn decode_crop(crop: &Json) -> Option<Json> {
    let rect = crop.get("rect").as_array()?;
    let (origin, size) = (pair(rect.first()?)?, pair(rect.get(1)?)?);
    let aspect = crop.get("aspect").as_str()?;
    if !CROP_ASPECTS.contains(&aspect) {
        return None;
    }
    let custom = pair(crop.get("custom"))?;
    let angle = crop.get("angle").as_f64()?;
    let mut out = Json::from_pairs([
        ("rect", Json::Array(vec![pair_json(origin), pair_json(size)])),
        ("aspect", Json::string(aspect)),
        ("custom", pair_json(custom)),
        ("angle", Json::Number(angle)),
    ]);
    if let (Some(name), "custom", Json::Object(fields)) = (crop.get("name").as_str(), aspect, &mut out) {
        fields.insert("name".into(), Json::string(name));
    }
    Some(out)
}

/// A `#rrggbb` colour in lower case, as `BorderColor` writes it.
fn decode_color(value: &Json) -> Option<Json> {
    let text = value.as_str()?;
    let hex = text.strip_prefix('#').unwrap_or(text);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(Json::String(format!("#{}", hex.to_ascii_lowercase())))
}

/// The border as `BorderSettings` decodes it: a field that's there must be
/// of its type; a missing one takes `defaults`' value.
fn decode_border(border: &Json, defaults: &Json) -> Option<Json> {
    let mut out = BTreeMap::new();
    for key in ["enabled", "export", "instagram"] {
        let value = border.as_object().and_then(|o| o.get(key)).unwrap_or(defaults.get(key));
        out.insert(key.to_string(), Json::Bool(value.as_bool()?));
    }
    for key in ["width", "filmWidth", "line"] {
        let value = border.as_object().and_then(|o| o.get(key)).unwrap_or(defaults.get(key));
        out.insert(key.to_string(), Json::Number(value.as_f64()?));
    }
    let style = border.as_object().and_then(|o| o.get("style")).unwrap_or(defaults.get("style"));
    if !BORDER_STYLES.contains(&style.as_str()?) {
        return None;
    }
    out.insert("style".into(), style.clone());
    for key in ["color", "lineColor"] {
        let value = border.as_object().and_then(|o| o.get(key)).unwrap_or(defaults.get(key));
        out.insert(key.to_string(), decode_color(value)?);
    }
    Some(Json::Object(out))
}

/// A repair the engine can make (`Repair::validate` in `spektrafilm-core`,
/// the same limits): what else it holds is kept as found.
fn is_repair(repair: &Json) -> bool {
    let within = |p: [f64; 2], low: f64, high: f64| p.iter().all(|v| (low..=high).contains(v));
    let points = repair.get("points").as_array().is_some_and(|points| {
        (1..=2000).contains(&points.len()) && points.iter().all(|p| pair(p).is_some_and(|p| within(p, -0.5, 1.5)))
    });
    points
        && finite(repair.get("radius")).is_some_and(|r| r > 0.0 && r <= 0.1)
        && pair(repair.get("source")).is_some_and(|s| within(s, -1.0, 1.0))
}

/// An adjustment as Negs makes them: its strength and its shape. The engine
/// checks the rest.
fn is_adjustment(adjustment: &Json) -> bool {
    finite(adjustment.get("stops")).is_some_and(|s| (-2.0..=2.0).contains(&s))
        && adjustment.get("shape").get("kind").as_str().is_some_and(|k| !k.is_empty())
}

/// Values a saved edit can't have: a crop outside the photograph, a
/// rotation that isn't a quarter turn, a flip that isn't yes or no
/// (`EditState.validate`).
pub fn validate(state: &EditState) -> bool {
    let rect = state.crop.get("rect");
    let (Some([x, y]), Some([w, h])) = (pair(rect.at("0")), pair(rect.at("1"))) else { return false };
    let Some([cw, ch]) = pair(state.crop.get("custom")) else { return false };
    let Some(angle) = finite(state.crop.get("angle")) else { return false };
    let all_finite = [x, y, w, h, cw, ch].iter().all(|v| v.is_finite());
    let rotate = state.params.at("io.rotate_cw").as_f64().unwrap_or(0.0);
    let flip = state.params.at("io.flip");
    all_finite
        && x >= 0.0
        && y >= 0.0
        && w > 0.0
        && h > 0.0
        && x + w <= 1.000001
        && y + h <= 1.000001
        && angle.abs() <= MAX_CROP_ANGLE
        && cw > 0.0
        && ch > 0.0
        && state.params.as_object().is_some()
        && (0.0..=3.0).contains(&rotate)
        && rotate.round() == rotate
        && (flip.is_null() || flip.as_bool().is_some())
}

/// The stored form of `state`: the film and paper always, and only what
/// differs from `table` otherwise (`PhotoSidecar.encodeEdits`).
pub fn encode_edits(state: &EditState, match_solved: bool, table: &DefaultsTable) -> Json {
    let mut edits = BTreeMap::from([("film".to_string(), Json::string(&state.film)), ("paper".to_string(), Json::string(&state.paper))]);
    if let Some(params) = state.params.changes_from(&table.params) {
        edits.insert("params".into(), params);
    }
    if let Some(crop) = state.crop.changes_from(&table.crop) {
        edits.insert("crop".into(), crop);
    }
    if let Some(border) = state.border.changes_from(&table.border) {
        edits.insert("border".into(), border);
    }
    if let Some(found) = &state.brightness_match {
        let mut stored = BTreeMap::from([("highlightLimited".to_string(), Json::Bool(found.highlight_limited))]);
        if let Some(ev) = found.ev {
            stored.insert("ev".into(), Json::Number(ev));
            if !match_solved {
                stored.insert("solved".into(), Json::Bool(false));
            }
        }
        edits.insert("brightnessMatch".into(), Json::Object(stored));
    }
    if let Some(roll) = &state.roll {
        let mut stored = BTreeMap::from([
            ("id".to_string(), Json::string(&roll.id)),
            ("magenta".to_string(), Json::Number(roll.magenta)),
            ("yellow".to_string(), Json::Number(roll.yellow)),
        ]);
        if let Some(paper) = &roll.paper {
            stored.insert("paper".into(), Json::string(paper));
        }
        edits.insert("roll".into(), Json::Object(stored));
    }
    if !state.repairs.is_empty() {
        edits.insert("repairs".into(), Json::Array(state.repairs.clone()));
    }
    if !state.dodge_burn.is_empty() {
        edits.insert("dodgeBurn".into(), Json::Array(state.dodge_burn.clone()));
    }
    if let Some(dev) = &state.developer {
        let mut stored = BTreeMap::from([
            ("plugin".to_string(), Json::string(&dev.plugin)),
            ("profile".to_string(), Json::string(&dev.profile)),
        ]);
        if dev.params.as_object().is_some_and(|o| !o.is_empty()) {
            stored.insert("params".into(), dev.params.clone());
        }
        edits.insert("developer".into(), Json::Object(stored));
    }
    Json::Object(edits)
}

/// Stored edits laid over `table` and checked (`PhotoSidecar.decodeEdits`).
pub fn decode_edits(edits: &Json, table: &DefaultsTable) -> Result<SavedEdits, Problem> {
    let unreadable = |reason: &str| Problem::Unreadable(reason.to_string());
    let Some(fields) = edits.as_object() else { return Err(unreadable("edits that aren’t an object")) };
    let name = |key: &str, fallback: &str| -> Result<String, Problem> {
        match fields.get(key) {
            None => Ok(fallback.to_string()),
            Some(Json::String(text)) if !text.is_empty() => Ok(text.clone()),
            Some(_) => Err(Problem::Unreadable(format!("{key} isn’t a name"))),
        }
    };
    let empty = Json::object();
    let film = name("film", &table.film)?;
    let paper = name("paper", &table.paper)?;
    let params = table.params.overlaid(fields.get("params").unwrap_or(&empty));
    let crop = decode_crop(&table.crop.overlaid(fields.get("crop").unwrap_or(&empty))).ok_or_else(|| unreadable("crop"))?;
    let border = decode_border(&table.border.overlaid(fields.get("border").unwrap_or(&empty)), &table.border).ok_or_else(|| unreadable("border"))?;
    let mut solved = false;
    let mut brightness_match = None;
    if let Some(stored) = fields.get("brightnessMatch") {
        let Json::Object(found) = stored else { return Err(unreadable("brightness match")) };
        let mut ev = None;
        if let Some(value) = found.get("ev") {
            match value {
                Json::Number(n) if n.is_finite() && (-3.0..=3.0).contains(n) => ev = Some(*n),
                _ => return Err(unreadable("brightness match")),
            }
        }
        solved = ev.is_some() && found.get("solved") != Some(&Json::Bool(false));
        brightness_match = Some(BrightnessMatch { ev, highlight_limited: found.get("highlightLimited").and_then(Json::as_bool).unwrap_or(false), solved });
    }
    let mut roll = None;
    if let Some(stored) = fields.get("roll") {
        let id = stored.get("id").as_str().filter(|s| !s.is_empty()).ok_or_else(|| unreadable("roll"))?;
        let magenta = finite(stored.get("magenta")).ok_or_else(|| unreadable("roll"))?;
        let yellow = finite(stored.get("yellow")).ok_or_else(|| unreadable("roll"))?;
        let paper = match stored.get("paper") {
            Json::Null => None,
            Json::String(name) if !name.is_empty() => Some(name.clone()),
            _ => return Err(unreadable("roll")),
        };
        roll = Some(Roll { id: id.to_string(), magenta, yellow, paper });
    }
    let repairs = match fields.get("repairs") {
        None => Vec::new(),
        Some(Json::Array(items)) if items.iter().all(is_repair) => items.clone(),
        Some(_) => return Err(unreadable("repairs")),
    };
    let dodge_burn = match fields.get("dodgeBurn") {
        None => Vec::new(),
        Some(Json::Array(items)) if items.iter().all(is_adjustment) => items.clone(),
        Some(_) => return Err(unreadable("dodging and burning")),
    };
    let mut developer = None;
    if let Some(stored) = fields.get("developer") {
        let Json::Object(obj) = stored else { return Err(unreadable("developer")) };
        let plugin = obj.get("plugin").and_then(Json::as_str).filter(|s| !s.is_empty()).ok_or_else(|| unreadable("developer"))?;
        // The first preview build could autosave an empty profile while
        // loading. Keep the edit readable until its catalog supplies a default.
        let profile = obj.get("profile").and_then(Json::as_str).ok_or_else(|| unreadable("developer"))?;
        let params = match obj.get("params") {
            None => Json::object(),
            Some(p @ Json::Object(_)) => p.clone(),
            Some(_) => return Err(unreadable("developer")),
        };
        developer = Some(Developer { plugin: plugin.to_string(), profile: profile.to_string(), params });
    }
    let state = EditState { film, paper, params, crop, border, brightness_match, roll, repairs, dodge_burn, undeveloped: false, developer };
    if !validate(&state) {
        return Err(unreadable("edits out of range"));
    }
    Ok(SavedEdits { state, match_solved: solved })
}

/// The parts of a photograph's edits Copy Edits… offers, and how a
/// parameter path falls into them (`EditGroup`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EditGroup {
    FilmAndPaper,
    Prep,
    Lab,
    Border,
    Output,
    CropAndRotation,
    File,
    /// Retouch's dodging and burning: never in a plain Copy Edits.
    DodgeBurn,
}

impl EditGroup {
    pub const ALL: [EditGroup; 8] = [
        EditGroup::FilmAndPaper,
        EditGroup::Prep,
        EditGroup::Lab,
        EditGroup::Border,
        EditGroup::Output,
        EditGroup::CropAndRotation,
        EditGroup::File,
        EditGroup::DodgeBurn,
    ];

    /// What a plain Copy Edits copies: crop and rotation, and how the file
    /// was read, belong to each photograph.
    pub fn standard() -> BTreeSet<EditGroup> {
        BTreeSet::from([EditGroup::FilmAndPaper, EditGroup::Prep, EditGroup::Lab, EditGroup::Border, EditGroup::Output])
    }

    /// The tick box's words in Copy Edits….
    pub fn title(self) -> &'static str {
        match self {
            EditGroup::FilmAndPaper => "Film and paper",
            EditGroup::Prep => "Prep (white balance, exposure, Match camera brightness)",
            EditGroup::Lab => "Lab",
            EditGroup::Border => "Border",
            EditGroup::Output => "Image size and output",
            EditGroup::CropAndRotation => "Crop, rotation and flip",
            EditGroup::File => "Lens correction and input interpretation",
            EditGroup::DodgeBurn => "Dodging and burning",
        }
    }

    /// The name macOS saves the choice under (`copyEditGroups`).
    pub fn key(self) -> &'static str {
        match self {
            EditGroup::FilmAndPaper => "filmAndPaper",
            EditGroup::Prep => "prep",
            EditGroup::Lab => "lab",
            EditGroup::Border => "border",
            EditGroup::Output => "output",
            EditGroup::CropAndRotation => "cropAndRotation",
            EditGroup::File => "file",
            EditGroup::DodgeBurn => "dodgeBurn",
        }
    }

    pub fn from_key(key: &str) -> Option<EditGroup> {
        EditGroup::ALL.into_iter().find(|g| g.key() == key)
    }

    /// The group of a parameter: `io` keys one by one (any not listed is the
    /// file's own), `prep` is Prep, reading a negative goes with the film,
    /// and every other section is Lab.
    pub fn of(section: &str, key: &str) -> EditGroup {
        match section {
            "io" => match key {
                "scan_film" => EditGroup::FilmAndPaper,
                "raw_white_balance" => EditGroup::Prep,
                "output_gamut_compress" | "input_gamut_compress" => EditGroup::Lab,
                "photo_long_side_px" | "upscale_factor" | "output_color_space" | "output_cctf_encoding" => EditGroup::Output,
                "rotate_cw" | "flip" | "crop" | "crop_center" | "crop_size" => EditGroup::CropAndRotation,
                _ => EditGroup::File,
            },
            "prep" => EditGroup::Prep,
            "workflow" => EditGroup::FilmAndPaper,
            "lab_scan" => match key {
                "active" | "scanner" => EditGroup::FilmAndPaper,
                _ => EditGroup::Lab,
            },
            _ => EditGroup::Lab,
        }
    }

    /// `target` with `groups` taken from `source`. Rating and flag aren't
    /// edits and stay (`EditGroup.merge`).
    pub fn merge(groups: &BTreeSet<EditGroup>, source: &EditState, target: &EditState) -> EditState {
        let mut merged = target.clone();
        if groups.contains(&EditGroup::FilmAndPaper) {
            merged.film = source.film.clone();
            merged.paper = source.paper.clone();
            merged.roll = source.roll.clone();
            merged.undeveloped = source.undeveloped;
            merged.developer = source.developer.clone();
        }
        if groups.contains(&EditGroup::Border) {
            merged.border = source.border.clone();
        }
        if groups.contains(&EditGroup::CropAndRotation) {
            merged.crop = source.crop.clone();
        }
        if groups.contains(&EditGroup::DodgeBurn) {
            merged.dodge_burn = source.dodge_burn.clone();
        }
        // Match camera brightness on or off goes with Prep; the match itself
        // is solved again for the photograph it lands on.
        if groups.contains(&EditGroup::Prep) {
            merged.brightness_match = source.brightness_match.as_ref().map(|_| BrightnessMatch::default());
        }
        let Some(sections) = source.params.as_object() else { return merged };
        for (section, values) in sections {
            match values {
                Json::Object(keys) if section == "io" || section == "prep" || section == "lab_scan" => {
                    for (key, value) in keys {
                        if groups.contains(&EditGroup::of(section, key)) {
                            merged.params.set_at(&format!("{section}.{key}"), value.clone());
                        }
                    }
                }
                _ => {
                    if groups.contains(&EditGroup::of(section, "")) {
                        merged.params.set_at(section, values.clone());
                    }
                }
            }
        }
        merged
    }
}

pub const IMAGE_SIZE_PATH: &str = "io.photo_long_side_px";
pub const IMAGE_SIZE_FACTOR_PATH: &str = "io.upscale_factor";
pub const LENS_PATH: &str = "io.lens_correction";
pub const LENS_CORRECTION_PATH: &str = "io.lens_correction.enabled";
/// Whether lens corrections may come from the lens database.
pub const LENS_DATABASE_PATH: &str = "io.lens_correction.database";

/// What working out a photograph's edits needs from the engine's catalog
/// and the app's settings. Plain data: the front end fills it from the
/// catalog once it has arrived (`for_table` stands in until then).
#[derive(Clone, Debug, PartialEq)]
pub struct EditDefaults {
    /// The catalog's `defaults`, with `io.lens_correction` on, as the app
    /// sets it for new edits.
    pub params: Json,
    /// The catalog's `nullable_paths`.
    pub nullable: Vec<String>,
    /// A new photograph's crop and border: the newest table's.
    pub crop: Json,
    pub border: Json,
    /// The catalog's films, and whether each is a positive (slide film,
    /// scanned directly). Empty while the catalog isn't known.
    pub films: BTreeMap<String, bool>,
    /// The catalog's papers.
    pub papers: BTreeSet<String>,
    /// The table a film or paper this version lacks falls back to.
    pub table_film: String,
    pub table_paper: String,
    /// Settings › New photographs.
    pub new_photo_film: String,
    pub new_photo_paper: String,
    /// Its film is None: a new photograph has none until one is chosen.
    pub without_film: bool,
    /// Settings › Match camera brightness for new photographs.
    pub match_new_photos: bool,
    /// The lenses picked by hand, which a new photograph made with one
    /// starts with.
    pub lenses: RememberedLenses,
}

/// The lenses picked by hand, by the name their files give the one they were
/// made with.
#[derive(Clone, Debug, Default)]
pub struct RememberedLenses {
    /// What `io.lens_correction` starts with, key by key.
    pub by_name: BTreeMap<String, Json>,
    /// Reads the name; without it nothing is remembered.
    pub names: Option<LensNames>,
}

/// How the library learns the lens a photograph was made with: this crate
/// reads no RAW files itself.
#[derive(Clone, Copy, Debug)]
pub struct LensNames {
    /// Reads it now, a few ms the first time.
    pub read: fn(&std::path::Path) -> Option<String>,
    /// What an earlier read found; None before one.
    pub known: fn(&std::path::Path) -> Option<Option<String>>,
}

impl PartialEq for RememberedLenses {
    fn eq(&self, other: &Self) -> bool {
        self.by_name == other.by_name && self.names.is_some() == other.names.is_some()
    }
}

impl RememberedLenses {
    pub fn is_empty(&self) -> bool {
        self.by_name.is_empty() || self.names.is_none()
    }

    /// The one for `photo`, whose file is read unless there is nothing to find.
    pub fn of(&self, photo: &std::path::Path) -> Option<&Json> {
        let names = self.names.filter(|_| !self.by_name.is_empty())?;
        self.by_name.get(&(names.read)(photo)?)
    }

    /// Puts one into a photograph's params.
    pub fn put(lens: &Json, params: &mut Json) {
        for (key, value) in lens.as_object().into_iter().flatten() {
            params.set_at(&format!("{LENS_PATH}.{key}"), value.clone());
        }
    }
}

impl EditDefaults {
    /// The defaults of `table` (the newest), with no catalog: films and
    /// papers aren't checked.
    pub fn for_table(table: &DefaultsTable) -> EditDefaults {
        EditDefaults {
            params: table.params.clone(),
            nullable: Vec::new(),
            crop: table.crop.clone(),
            border: table.border.clone(),
            films: BTreeMap::new(),
            papers: BTreeSet::new(),
            table_film: table.film.clone(),
            table_paper: table.paper.clone(),
            new_photo_film: table.film.clone(),
            new_photo_paper: table.paper.clone(),
            without_film: false,
            match_new_photos: false,
            lenses: RememberedLenses::default(),
        }
    }

    /// The state a photograph without saved edits opens with: the
    /// defaults, with the film and paper of Settings › New photographs.
    /// Image Size and the output colour follow `previous`, as a workflow's
    /// choices; its Prep, Lab, border, crop, rotation and how its file was
    /// read do not (`EditorModel.newPhotoState`).
    pub fn new_photo_state(&self, previous: &EditState) -> EditState {
        let mut next = previous.clone();
        let retained: Vec<(&str, Json)> = [IMAGE_SIZE_PATH, "io.output_color_space", "io.output_cctf_encoding"]
            .into_iter()
            .map(|path| (path, previous.params.at(path).clone()))
            .collect();
        next.film = self.new_photo_film.clone();
        next.paper = self.new_photo_paper.clone();
        next.params = self.params.clone();
        for (path, value) in retained {
            if !value.is_null() {
                next.params.set_at(path, value);
            }
        }
        next.params.set_at("io.scan_film", Json::Bool(self.films.get(&next.film).copied().unwrap_or(false)));
        next.border = self.border.clone();
        next.params.set_at("io.rotate_cw", Json::Number(0.0));
        next.params.set_at("io.flip", Json::Bool(false));
        let interpretation = self.params.at("io.input_interpretation").clone();
        if !interpretation.is_null() {
            next.params.set_at("io.input_interpretation", interpretation);
        }
        next.params.set_at(LENS_PATH, self.params.at(LENS_PATH).clone());
        next.crop = self.crop.clone();
        next.brightness_match = if self.match_new_photos { Some(BrightnessMatch::default()) } else { None };
        next.roll = None;
        next.repairs = Vec::new();
        next.dodge_burn = Vec::new();
        next.undeveloped = self.without_film;
        next.developer = None;
        next
    }

    /// [`Self::new_photo_state`] of `photo`, with the lens picked for the one
    /// it was made with.
    pub fn new_state_of(&self, photo: &std::path::Path, previous: &EditState) -> EditState {
        let mut next = self.new_photo_state(previous);
        if let Some(lens) = self.lenses.of(photo) {
            RememberedLenses::put(lens, &mut next.params);
        }
        next
    }

    /// A photograph without edits, not following any other (`plainState`).
    pub fn plain_state(&self) -> EditState {
        self.new_photo_state(&EditState::empty())
    }

    /// `photo` without edits.
    pub fn plain_state_of(&self, photo: &std::path::Path) -> EditState {
        self.new_state_of(photo, &EditState::empty())
    }

    /// Saved edits under the engine's current defaults
    /// (`EditorModel.restoredState`).
    pub fn restored(&self, saved: &EditState) -> EditState {
        let mut restored = saved.clone();
        restored.params = self.params.restoring(&saved.params, &self.nullable);
        // Older edits may carry the old working-resolution factor.
        let factor = self.params.at(IMAGE_SIZE_FACTOR_PATH);
        if !factor.is_null() {
            restored.params.set_at(IMAGE_SIZE_FACTOR_PATH, factor.clone());
        }
        // Edits from before the lens database were developed without it.
        if saved.params.at(LENS_DATABASE_PATH).is_null() && !self.params.at(LENS_DATABASE_PATH).is_null() {
            restored.params.set_at(LENS_DATABASE_PATH, Json::Bool(false));
        }
        // The inspector no longer edits Post tone or colour.
        let post = self.params.get("post");
        if !post.is_null() {
            restored.params.set_at("post", post.clone());
        }
        // Replaced upsamplers switch to their current successors.
        if let Some(method) = restored.params.at("settings.rgb_to_raw_method").as_str() {
            let replacement = match method {
                "arctic2026alpha02" => Some("arctic2026beta04"),
                "athanor2026beta1" | "athanor2026beta2" | "athanor2026beta2_1" => Some("athanor2027"),
                _ => None,
            };
            if let Some(next) = replacement {
                restored.params.set_at("settings.rgb_to_raw_method", Json::string(next));
            }
        }
        restored
    }

    /// After pasting `groups` from a photograph without edits: `pasted` has
    /// none either when everything else is as a photograph without edits
    /// has it. The film and paper must be among `groups`, since a film kept
    /// in a sidecar is an edit, whichever it is (`holdsNoEdits`). While new
    /// photographs have no film, any film is one.
    pub fn holds_no_edits(&self, photo: &std::path::Path, pasted: &EditState, groups: &BTreeSet<EditGroup>) -> bool {
        if self.without_film || !groups.contains(&EditGroup::FilmAndPaper) {
            return false;
        }
        pasted.user_edits() == EditGroup::merge(groups, pasted, &self.plain_state_of(photo)).user_edits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> DefaultsTable {
        let json = Json::parse(
            br##"{"defaultsVersion": 1, "film": "kodak_gold_200", "paper": "kodak_portra_endura",
            "params": {"prep": {"exposure_ev": 0, "highlights": 0, "shadows": 0}, "io": {"rotate_cw": 0, "photo_long_side_px": 0, "scan_film": false, "lens_correction": {"enabled": true}}, "enlarger": {"print_exposure": 1}},
            "crop": {"angle": 0, "aspect": "original", "custom": [5, 4], "rect": [[0, 0], [1, 1]]},
            "border": {"color": "#ffffff", "enabled": false, "export": true, "filmWidth": 0, "instagram": false, "line": 0.004, "lineColor": "#000000", "style": "white", "width": 0.03}}"##,
        )
        .unwrap();
        DefaultsTable::from_json(&json, 1).unwrap()
    }

    #[test]
    fn repairs_are_stored_as_found_and_only_when_there_are_some() {
        let table = table();
        let stored = Json::parse(
            br#"{"film": "kodak_gold_200", "paper": "kodak_portra_endura", "repairs": [
                {"points": [[0.435, 0.102]], "radius": 0.006, "source": [0.03, 0.001], "lens": true, "later": {"opacity": 0.5}},
                {"points": [[-0.01, 0.2], [0.3, 1.02]], "radius": 0.1, "source": [-0.03, 0]}]}"#,
        )
        .unwrap();
        let state = decode_edits(&stored, &table).unwrap().state;
        assert_eq!(state.repairs.len(), 2);
        // A newer version's key survives.
        assert_eq!(encode_edits(&state, false, &table), stored);
        // None left: no key, as a photograph never retouched.
        let none = EditState { repairs: vec![], ..state };
        assert_eq!(encode_edits(&none, false, &table), Json::parse(br#"{"film": "kodak_gold_200", "paper": "kodak_portra_endura"}"#).unwrap());
        // What the engine would refuse isn't read as something else.
        for bad in [
            r#"{}"#,
            r#"[{"points": [], "radius": 0.01, "source": [0, 0]}]"#,
            r#"[{"points": [[0.5, 0.5]], "radius": 0, "source": [0, 0]}]"#,
            r#"[{"points": [[0.5, 0.5]], "radius": 0.2, "source": [0, 0]}]"#,
            r#"[{"points": [[0.5, 2]], "radius": 0.01, "source": [0, 0]}]"#,
            r#"[{"points": [[0.5, 0.5]], "radius": 0.01}]"#,
        ] {
            let stored = format!(r#"{{"film": "kodak_gold_200", "paper": "kodak_portra_endura", "repairs": {bad}}}"#);
            assert!(decode_edits(&Json::parse(stored.as_bytes()).unwrap(), &table).is_err(), "{bad}");
        }
    }

    #[test]
    fn dodging_and_burning_is_stored_as_found_and_copied_only_when_asked() {
        let table = table();
        let stored = Json::parse(
            br#"{"film": "kodak_gold_200", "paper": "kodak_portra_endura", "dodgeBurn": [
                {"stops": 0.7, "on": true, "acts": "print", "shape": {"kind": "gradient", "full": [0.5, 0.1], "none": [0.5, 0.4]}, "later": 1},
                {"stops": -0.5, "on": false, "acts": "print", "shape": {"kind": "brush", "strokes": []}}]}"#,
        )
        .unwrap();
        let state = decode_edits(&stored, &table).unwrap().state;
        assert_eq!(state.dodge_burn.len(), 2);
        assert_eq!(encode_edits(&state, false, &table), stored);
        let none = EditState { dodge_burn: vec![], ..state.clone() };
        assert_eq!(encode_edits(&none, false, &table), Json::parse(br#"{"film": "kodak_gold_200", "paper": "kodak_portra_endura"}"#).unwrap());
        for bad in [r#"{}"#, r#"[{"stops": 3, "shape": {"kind": "brush"}}]"#, r#"[{"stops": 1}]"#] {
            let stored = format!(r#"{{"film": "kodak_gold_200", "paper": "kodak_portra_endura", "dodgeBurn": {bad}}}"#);
            assert!(decode_edits(&Json::parse(stored.as_bytes()).unwrap(), &table).is_err(), "{bad}");
        }
        // A plain Copy Edits leaves them; ticking the box takes them along.
        assert!(!EditGroup::standard().contains(&EditGroup::DodgeBurn));
        let target = EditState::from_table(&table);
        assert!(EditGroup::merge(&EditGroup::ALL.into_iter().filter(|g| *g != EditGroup::DodgeBurn).collect(), &state, &target).dodge_burn.is_empty());
        assert_eq!(EditGroup::merge(&BTreeSet::from([EditGroup::DodgeBurn]), &state, &target).dodge_burn, state.dodge_burn);
    }

    #[test]
    fn developer_edits_preserve_legacy_defaults_and_reject_malformed_data() {
        let table = table();
        let mut state = EditState::from_table(&table);
        for id in ["", "custom:amber"] {
            state.developer = Some(Developer {
                plugin: "mock".into(), profile: id.into(), params: Json::parse(br#"{"ev":1.5}"#).unwrap(),
            });
            let mut stored = encode_edits(&state, false, &table);
            assert_eq!(decode_edits(&stored, &table).unwrap().state, state);
            stored.set_at("developer.profile", Json::Bool(false));
            assert!(decode_edits(&stored, &table).is_err());
        }
    }

    #[test]
    fn edits_round_trip_through_the_stored_form() {
        let table = table();
        let mut state = EditState::from_table(&table);
        state.film = "kodak_portra_400".into();
        state.params.set_at("prep.highlights", Json::Number(-40.0));
        state.crop.set_at("rect", Json::parse(b"[[0.1, 0.05], [0.8, 0.9]]").unwrap());
        state.border.set_at("enabled", Json::Bool(true));
        state.brightness_match = Some(BrightnessMatch { ev: Some(0.45), highlight_limited: false, solved: true });
        let stored = encode_edits(&state, true, &table);
        assert_eq!(
            stored,
            Json::parse(br#"{"film": "kodak_portra_400", "paper": "kodak_portra_endura", "params": {"prep": {"highlights": -40}},
                "crop": {"rect": [[0.1, 0.05], [0.8, 0.9]]}, "border": {"enabled": true}, "brightnessMatch": {"ev": 0.45, "highlightLimited": false}}"#)
            .unwrap()
        );
        let back = decode_edits(&stored, &table).unwrap();
        assert_eq!(back.state, state);
        assert!(back.match_solved);
        let stale = encode_edits(&state, false, &table);
        assert_eq!(stale.at("brightnessMatch.solved"), &Json::Bool(false));
        assert!(!decode_edits(&stale, &table).unwrap().match_solved);
        // A new photograph's edits store only the film and paper.
        let plain = EditState::from_table(&table);
        assert_eq!(encode_edits(&plain, false, &table), Json::parse(br#"{"film": "kodak_gold_200", "paper": "kodak_portra_endura"}"#).unwrap());
    }

    #[test]
    fn a_custom_crop_keeps_its_saved_ratios_name() {
        let table = table();
        let stored = Json::parse(br#"{"film": "kodak_gold_200", "paper": "kodak_portra_endura", "crop": {"aspect": "custom", "custom": [69.5, 56], "name": "RB67"}}"#).unwrap();
        let read = decode_edits(&stored, &table).unwrap();
        assert_eq!(read.state.crop.get("name").as_str(), Some("RB67"));
        assert_eq!(encode_edits(&read.state, false, &table), stored);
        // Dropped, it isn't kept as a newer version's.
        let known = table.known(None);
        let known: Vec<&Json> = known["crop"].iter().collect();
        assert_eq!(stored.get("crop").unknown_to(&known), None);
        // Not a name: the crop still reads.
        let odd = decode_edits(&Json::parse(br#"{"crop": {"aspect": "custom", "name": 3}}"#).unwrap(), &table).unwrap();
        assert!(odd.state.crop.get("name").is_null());
    }

    #[test]
    fn edits_out_of_range_are_refused() {
        let table = table();
        for bad in [
            &br#"{"crop": {"rect": [[0.5, 0], [0.9, 1]]}}"#[..],
            br#"{"params": {"io": {"rotate_cw": 1.5}}}"#,
            br#"{"params": {"io": {"rotate_cw": 4}}}"#,
            br#"{"params": {"io": {"flip": 1}}}"#,
            br#"{"film": 3}"#,
            br#"{"film": ""}"#,
            br#"{"crop": {"aspect": "2:1"}}"#,
            br#"{"crop": {"angle": 46}}"#,
            br#"{"border": {"color": "white"}}"#,
            br#"{"border": {"style": "gold"}}"#,
            br#"{"brightnessMatch": {"ev": 4}}"#,
            br#"{"brightnessMatch": true}"#,
            br#"{"roll": {"id": "", "magenta": 1, "yellow": 1}}"#,
            br#"{"roll": {"id": "r", "magenta": 1, "yellow": 1, "paper": 3}}"#,
        ] {
            assert!(decode_edits(&Json::parse(bad).unwrap(), &table).is_err(), "{}", String::from_utf8_lossy(bad));
        }
        assert!(decode_edits(&Json::parse(br##"{"border": {"color": "#F4EFE6"}}"##).unwrap(), &table).is_ok());
        let roll = decode_edits(&Json::parse(br#"{"roll": {"id": "r", "magenta": 10, "yellow": 20, "paper": null}}"#).unwrap(), &table).unwrap();
        assert_eq!(roll.state.roll, Some(Roll { id: "r".into(), magenta: 10.0, yellow: 20.0, paper: None }));
    }

    #[test]
    fn groups_take_their_parameters() {
        let table = table();
        let mut source = EditState::from_table(&table);
        source.film = "kodak_portra_400".into();
        source.params.set_at("prep.highlights", Json::Number(-40.0));
        source.params.set_at("io.rotate_cw", Json::Number(1.0));
        source.params.set_at("io.photo_long_side_px", Json::Number(4000.0));
        source.params.set_at("enlarger.print_exposure", Json::Number(1.5));
        source.crop.set_at("angle", Json::Number(3.0));
        let target = EditState::from_table(&table);
        let merged = EditGroup::merge(&EditGroup::standard(), &source, &target);
        assert_eq!(merged.film, "kodak_portra_400");
        assert_eq!(merged.params.at("prep.highlights"), &Json::Number(-40.0));
        assert_eq!(merged.params.at("io.photo_long_side_px"), &Json::Number(4000.0));
        assert_eq!(merged.params.at("enlarger.print_exposure"), &Json::Number(1.5));
        assert_eq!(merged.params.at("io.rotate_cw"), &Json::Number(0.0), "rotation belongs to each photograph");
        assert_eq!(merged.crop, target.crop);
        let all: BTreeSet<EditGroup> = EditGroup::ALL.into_iter().collect();
        let merged = EditGroup::merge(&all, &source, &target);
        assert_eq!(merged.params.at("io.rotate_cw"), &Json::Number(1.0));
        assert_eq!(merged.crop, source.crop);
        assert_eq!(EditGroup::of("io", "lens_correction"), EditGroup::File);
        assert_eq!(EditGroup::of("workflow", ""), EditGroup::FilmAndPaper);
        assert_eq!(EditGroup::of("film_render", ""), EditGroup::Lab);
    }

    #[test]
    fn user_edits_leave_out_the_solved_match() {
        let table = table();
        let mut state = EditState::from_table(&table);
        state.params.set_at("prep.exposure_ev", Json::Number(0.65));
        state.brightness_match = Some(BrightnessMatch { ev: Some(0.45), highlight_limited: true, solved: true });
        let user = state.user_edits();
        assert_eq!(user.params.at("prep.exposure_ev"), &Json::Number(0.2));
        assert_eq!(user.brightness_match, Some(BrightnessMatch::default()));
    }

    #[test]
    fn a_new_photograph_follows_the_previous_ones_output_only() {
        let table = table();
        let mut defaults = EditDefaults::for_table(&table);
        defaults.new_photo_film = "fujifilm_provia_100f".into();
        defaults.films.insert("fujifilm_provia_100f".into(), true);
        let mut previous = EditState::from_table(&table);
        previous.params.set_at("io.photo_long_side_px", Json::Number(2000.0));
        previous.params.set_at("prep.highlights", Json::Number(-40.0));
        previous.params.set_at("io.rotate_cw", Json::Number(2.0));
        let next = defaults.new_photo_state(&previous);
        assert_eq!(next.film, "fujifilm_provia_100f");
        assert_eq!(next.params.at("io.scan_film"), &Json::Bool(true));
        assert_eq!(next.params.at("io.photo_long_side_px"), &Json::Number(2000.0));
        assert_eq!(next.params.at("prep.highlights"), &Json::Number(0.0));
        assert_eq!(next.params.at("io.rotate_cw"), &Json::Number(0.0));
        assert_eq!(next.params.at("io.flip"), &Json::Bool(false));
        assert_eq!(next.brightness_match, None);
    }

    #[test]
    fn restored_sidecars_upgrade_replaced_upsamplers() {
        let mut table = table();
        table.params.set_at("settings.rgb_to_raw_method", Json::string("hanatos2025"));
        let defaults = EditDefaults::for_table(&table);
        for old in ["athanor2026beta1", "athanor2026beta2", "athanor2026beta2_1"] {
            let mut saved = EditState::from_table(&table);
            saved.params.set_at("settings.rgb_to_raw_method", Json::string(old));
            let restored = defaults.restored(&saved);
            assert_eq!(restored.params.at("settings.rgb_to_raw_method"), &Json::string("athanor2027"));
        }
        let mut saved = EditState::from_table(&table);
        saved.params.set_at("settings.rgb_to_raw_method", Json::string("arctic2026alpha02"));
        assert_eq!(
            defaults.restored(&saved).params.at("settings.rgb_to_raw_method"),
            &Json::string("arctic2026beta04")
        );
    }
}
