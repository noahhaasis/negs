//! The stock catalog the apps build their pickers and parameter defaults
//! from: each profile's kind and pairing, the per-stock preset values an edit
//! shows while it leaves them unset (null), each film's lab scanner looks,
//! the engine's defaults and the paths where null is a value. The native helper answers `catalog` with it,
//! and the browser build generates `web/catalog.json` from it.
use crate::lab_scan::look::{FilmKind, ScannerLook};
use crate::params::{LabScannerModel, RuntimeParams};
use crate::{preset_selection, presets, profile};
use serde_json::{Value, json};
use std::path::Path;

/// The catalog of `stocks` (profile names under `data/profiles`), sorted by
/// display name.
pub fn catalog(data: &Path, stocks: impl IntoIterator<Item = String>) -> Result<Value, profile::ProfileError> {
    // The camera colour filters in the apps' order, with their curves for
    // each B&W film's filter factors below.
    let invalid = profile::ProfileError::Validation;
    let mut filters = Vec::new();
    for key in crate::color_filters::APP_ORDER {
        let spec = crate::color_filters::COLOR_FILTER_LIBRARY.iter().find(|spec| spec.key == key).expect("APP_ORDER names library keys");
        let curve = crate::color_filters::transmittance(data, key).map_err(invalid)?.expect("a library key has a curve");
        filters.push((spec, curve));
    }
    let mut profiles = Vec::new();
    for stock in stocks {
        let p = profile::load_profile_by_name(data, &stock)?;
        // The stock's grain preset, resolved: the apps show it while the
        // edit leaves a value unset (null).
        let grain = crate::grain::grain_settings(&p, &Default::default());
        // Likewise the DIR gammas and halation baseline the stock's presets
        // give an edit that leaves them unset.
        let mut resolved = RuntimeParams::default();
        crate::pipeline::apply_film_specific_params(&p, &mut resolved);
        let dir = &resolved.film_render.dir_couplers;
        let halation = &resolved.film_render.halation;
        // How many stops each filter takes on a B&W camera film, for the
        // Color Filter hint. Colour films get none: the filters are for B&W.
        // A film the glass leaves blind (a blue-sensitive stock behind red)
        // has no factor for it rather than no catalog.
        let is_camera_film = !(p.info.support == "paper" || p.info.stage == "printing");
        let mut stops = serde_json::Map::new();
        if p.is_bw() && is_camera_film {
            for (spec, curve) in &filters {
                if let Ok(value) = crate::color_filters::factor_stops(&p, curve) {
                    stops.insert(spec.key.into(), json!((value * 10.0).round() / 10.0));
                }
            }
        }
        let mut entry = json!({
            "color_filter_stops": stops,
            "id": stock, "name": p.info.name.as_ref().unwrap_or(&stock),
            "paper": p.info.support == "paper" || p.info.stage == "printing",
            // A motion-picture print film (film printed onto, as Kodak 2383 and
            // the Eterna-CP prints), for the pickers' Motion Picture Print group.
            "cine_print": p.info.support == "film" && p.info.stage == "printing",
            "positive": p.is_positive(), "bw": p.is_bw(),
            "target_print": p.info.target_print, "development_times": p.data.development_time,
            // The one of them it renders at while the edit leaves the time unset.
            "default_development_time": presets::default_development_time(&p),
            // Where the profile comes from, for Settings' Fotufilm films choice.
            "fotufilm": p.metadata.version.starts_with("fotufilm-port"),
            "manufacturer_data": p.metadata.manufacturer_data,
            // Prepared by Negs itself from datasheets (tools/film_profiles), for
            // Settings' Show Negs-built films, off by default.
            "negs_built": p.metadata.version.starts_with("negs-"),
            "grain": {
                "rms_granularity": grain.rms_granularity, "density_min": grain.density_min,
                "uniformity": grain.uniformity, "particle_scale_sublayers": grain.particle_scale_sublayers,
            },
            "dir_couplers": {
                "gamma_samelayer_rgb": dir.gamma_samelayer(), "gamma_interlayer_r_to_gb": dir.gamma_r_to_gb(),
                "gamma_interlayer_g_to_rb": dir.gamma_g_to_rb(), "gamma_interlayer_b_to_rg": dir.gamma_b_to_rg(),
            },
            "halation": {
                "halation_strength": halation.strength(), "halation_first_sigma_um": halation.first_sigma_um(),
            },
        });
        // What each lab scanner gives this film where an edit leaves
        // `lab_scan.hypertone` and `lab_scan.tuning.*` unset.
        if is_camera_film {
            entry["lab_scan"] = lab_scan_looks(&p);
        }
        profiles.push(entry);
    }
    profiles.sort_by_key(|p| p["name"].as_str().unwrap_or_default().to_lowercase());
    let color_filters: Vec<Value> = filters
        .iter()
        .map(|(spec, curve)| {
            let [r, g, b] = crate::color_filters::glass_srgb(curve);
            json!({"key": spec.key, "name": spec.colour, "glass": spec.glass, "colour": format!("#{r:02x}{g:02x}{b:02x}")})
        })
        .collect();
    Ok(json!({"profiles": profiles, "color_filters": color_filters, "defaults": RuntimeParams::default(),
              "nullable_paths": RuntimeParams::nullable_paths(),
              // What a preset leaves as it is, on a scene and on a scanned
              // negative: its thumbnail changes with these.
              "preset_kept": presets::KEPT, "preset_kept_negative": presets::KEPT_NEGATIVE,
              // The groups a preset's settings are chosen by, and the
              // settings chosen together (`preset_selection`).
              "preset_groups": preset_selection::group_table(), "preset_joined": preset_selection::JOINED,
              // What a preset saved from a negative doesn't hold.
              "preset_not_from_negative": presets::FRAME}))
}

/// Each scanner's own values for `film`, under the names the edit's settings
/// have: `hypertone`, and the rest under `lab_scan.tuning`.
fn lab_scan_looks(film: &profile::Profile) -> Value {
    let kind = FilmKind::of(film);
    // The looks are decimal constants; this only rounds away float noise.
    let round = |v: f64| (v * 1e6).round() / 1e6;
    let looks = LabScannerModel::ALL.map(|model| {
        let look = ScannerLook::base(model, kind);
        (model.id().to_string(), json!({
            "hypertone": round(look.hypertone), "gamma": round(look.gamma),
            "shoulder": round(look.p_s), "toe": round(look.p_t),
            "saturation": round(look.subtractive_sat), "sat_damping": round(look.sat_damping),
            "skin_protect": round(look.skin_protect), "blue_protect": round(look.blue_protect),
            "shadow_desat": round(look.shadow_desat), "highlight_desat": round(look.highlight_desat),
            "white": round(look.white), "black": round(look.black),
        }))
    });
    Value::Object(looks.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn films_carry_each_lab_scanner_s_own_values_and_papers_none() {
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data");
        let films = [
            ("kodak_portra_400", FilmKind::ColorNegative),
            ("ilford_hp5_plus", FilmKind::BlackAndWhite { positive: false }),
            ("fujifilm_velvia_50", FilmKind::Slide),
        ];
        let stocks = films.iter().map(|(id, _)| *id).chain(["kodak_portra_endura"]);
        let catalog = catalog(&data, stocks.map(String::from)).unwrap();
        let entry = |id: &str| catalog["profiles"].as_array().unwrap().iter().find(|p| p["id"] == id).unwrap();
        for (id, kind) in films {
            let looks = entry(id)["lab_scan"].as_object().unwrap();
            assert_eq!(looks.len(), LabScannerModel::ALL.len(), "{id}");
            for model in LabScannerModel::ALL {
                let look = ScannerLook::base(model, kind);
                let got = &looks[model.id()];
                assert_eq!(got.as_object().unwrap().len(), 12, "{id} {model:?}");
                for (key, value) in [
                    ("hypertone", look.hypertone), ("gamma", look.gamma), ("shoulder", look.p_s),
                    ("toe", look.p_t), ("saturation", look.subtractive_sat), ("sat_damping", look.sat_damping),
                    ("skin_protect", look.skin_protect), ("blue_protect", look.blue_protect),
                    ("shadow_desat", look.shadow_desat), ("highlight_desat", look.highlight_desat),
                    ("white", look.white), ("black", look.black),
                ] {
                    assert!((got[key].as_f64().unwrap() - value).abs() < 1e-6, "{id} {model:?} {key}");
                }
            }
        }
        assert!(entry("kodak_portra_endura").get("lab_scan").is_none());
    }
}
