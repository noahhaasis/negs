//! Human-readable camera recipe cards (Markdown & JSON) plus starter recipes.

use serde_json::Value;

/// Bundled starter camera recipe JSON documents.
pub const STARTER_RECIPES: &[(&str, &str)] = &[
    ("acros-red", r#"{
  "schema": 2,
  "id": "b90e6f42-8c17-4d55-a3e0-2f7c91d4b6aa",
  "name": "ACROS + R",
  "author": "Camera recipe starter pack",
  "camera": "X-S10",
  "notes": "Red filter deepens skies. Tint slightly cool for a night look.",
  "settings": {
    "filmSimulation": "ACROS",
    "monochromeFilter": "R",
    "monochromaticColor": -4,
    "highlightTone": 3.0,
    "shadowTone": 2.0,
    "color": null,
    "sharpness": 1,
    "noiseReduction": -4,
    "clarity": 2,
    "grainEffect": { "roughness": "Strong", "size": "Large" },
    "colorChrome": "Off",
    "colorChromeFXBlue": "Off",
    "whiteBalance": { "mode": "Kelvin", "kelvin": 6300, "shiftR": -1, "shiftB": 2 },
    "dynamicRange": "DR100",
    "dRangePriority": "Off"
  },
  "shooting": { "isoMin": 160, "isoMax": 12800, "exposureCompensation": [-0.33, 0.0, 0.33] },
  "provenance": { "source": "authored", "referenceHash": "", "residualDeltaE": 0.0 }
}"#),
    ("kodachrome-64", r#"{
  "schema": 2,
  "id": "3a5d9c11-74e2-4b08-8f31-1d6a2b90c7e5",
  "name": "Kodachrome 64",
  "author": "Camera recipe starter pack",
  "camera": "X-S10",
  "notes": "Hard contrast, restrained reds. Expose for the highlights.",
  "settings": {
    "filmSimulation": "Classic Chrome",
    "monochromeFilter": null,
    "monochromaticColor": null,
    "highlightTone": 1.0,
    "shadowTone": -1.0,
    "color": 1,
    "sharpness": 0,
    "noiseReduction": -2,
    "clarity": 1,
    "grainEffect": { "roughness": "Off", "size": "Small" },
    "colorChrome": "Weak",
    "colorChromeFXBlue": "Weak",
    "whiteBalance": { "mode": "Daylight", "shiftR": 0, "shiftB": 0 },
    "dynamicRange": "DR200",
    "dRangePriority": "Off"
  },
  "shooting": { "isoMin": 400, "isoMax": 3200, "exposureCompensation": [0.0, -0.33] },
  "provenance": { "source": "authored", "referenceHash": "", "residualDeltaE": 0.0 }
}"#),
    ("verita-200d", r#"{
  "schema": 2,
  "id": "7c1f4e2a-0b93-4f6d-9a21-5e8c3d7b1a04",
  "name": "Verita 200D",
  "author": "Camera recipe starter pack",
  "camera": "X-S10",
  "notes": "Kodak cine negative. Daylight only; the greens go muddy under tungsten.",
  "settings": {
    "filmSimulation": "Eterna",
    "monochromeFilter": null,
    "monochromaticColor": null,
    "highlightTone": 2.0,
    "shadowTone": 3.0,
    "color": 4,
    "sharpness": -1,
    "noiseReduction": -4,
    "clarity": 0,
    "grainEffect": { "roughness": "Weak", "size": "Small" },
    "colorChrome": "Strong",
    "colorChromeFXBlue": "Off",
    "whiteBalance": { "mode": "Kelvin", "kelvin": 5500, "shiftR": 2, "shiftB": -4 },
    "dynamicRange": "DR100",
    "dRangePriority": "Off"
  },
  "shooting": { "isoMin": 160, "isoMax": 6400, "exposureCompensation": [0.33, 0.67] },
  "provenance": { "source": "authored", "referenceHash": "", "residualDeltaE": 0.0 }
}"#),
];

/// Format any camera recipe JSON document as a concise printable Markdown card.
pub fn format_markdown_card(recipe_json: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(recipe_json).map_err(|e| format!("invalid recipe JSON: {e}"))?;
    let name = v.get("name").and_then(Value::as_str).unwrap_or("Untitled Recipe");
    let camera = v.get("camera").and_then(Value::as_str).unwrap_or("Camera");
    let notes = v.get("notes").and_then(Value::as_str).unwrap_or("");
    let s = v.get("settings").and_then(Value::as_object);
    let mut out = format!("# {name}\n\n- **Camera:** {camera}\n");
    if let Some(map) = s {
        for (k, val) in map {
            if !val.is_null() {
                out.push_str(&format!("- **{k}:** {val}\n"));
            }
        }
    }
    if !notes.is_empty() {
        out.push_str(&format!("\n> {notes}\n"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_starter_recipes_parse_and_format() {
        assert_eq!(STARTER_RECIPES.len(), 3);
        for (slug, raw) in STARTER_RECIPES {
            let md = format_markdown_card(raw).unwrap();
            assert!(md.starts_with("# "), "{slug} missing title");
            assert!(md.contains("filmSimulation"), "{slug} missing filmSimulation");
        }
    }
}
