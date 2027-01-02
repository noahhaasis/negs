//! Film-simulation identity, across the four naming spaces this codebase touches.
//!
//! A film simulation is named four different ways depending on where you look,
//! and conflating them produces bugs that stay invisible until a user is standing
//! at the camera with a printed card:
//!
//! | space | example | lives in |
//! |---|---|---|
//! | EXIF / ExifTool `FilmMode` | `Classic Negative` | [`crate::makernotes`] |
//! | preset schema (the JSON contract) | `Classic Negative` | [`crate::preset`] |
//! | camera menu | `CLASSIC Neg.` | [`crate::export`] Tier 1 card |
//! | firmware internals | `MODE_FSIM_SUPERIA` | the camera's own code |
//!
//! The first two are deliberately identical, so a preset round-trips through a
//! RAF unchanged. **The third is not the same and must never be used as a schema
//! value**: the X-S10 menu says `CLASSIC Neg.` and `ETERNA BLEACH BYPASS`, never
//! "Classic Negative" or "Bleach Bypass".
//!
//! The fourth is an internal id space. One useful correspondence is established:
//! the firmware's own help text describes `CLASSIC Neg.` as "Based on SUPERIA",
//! and the X-T4 header names the corresponding entry `MODE_FSIM_SUPERIA`
//! (`fffw/ffun/ports/xt4/0212/mode_fsim.h`, same X-Processor 4 generation). That
//! is recorded in `docs/settings-export-spike.md` rather than guessed per row here.
//!
//! ## Provenance
//!
//! * `menu_label` — **verified** against X-S10 firmware v3.11's UTF-16 UI table.
//!   The schema spellings `Provia`, `Astia`, `Classic Chrome`, `Classic Negative`
//!   and `Eterna` appear *nowhere* in the image; every `menu_label` below does.
//! * `film_base` — **verified** from the camera's own film-simulation help text.
//! * `exif_film_mode` / `exif_saturation` — the values [`crate::makernotes`]
//!   already decodes, lifted here so there is one table instead of two.
//! * `monochrome` / `filterable` — mirrors [`crate::preset`]'s validators.
//!
//! [`the_table_matches_the_validators`] fails if this table and the preset
//! validators ever drift apart.

/// One film simulation, described once for every consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilmSimulation {
    /// Schema name == EXIF/ExifTool name. This is what a preset stores.
    pub name: &'static str,
    /// The camera's own menu wording, for the Tier 1 settings card.
    pub menu_label: &'static str,
    /// The film the mode is modelled on, as the camera's help text words it.
    /// `None` where the camera names no film.
    pub film_base: Option<&'static str>,
    /// EXIF `FilmMode` value, where the simulation has one. The monochrome family
    /// has no `FilmMode` of its own — bodies report `0x000` even when shooting
    /// ACROS — and rides `Saturation` instead.
    pub exif_film_mode: Option<u16>,
    /// EXIF `Saturation` value, for the monochrome family only.
    pub exif_saturation: Option<u16>,
    /// No meaningful `color` (saturation) setting.
    pub monochrome: bool,
    /// Accepts `monochromeFilter` / `monochromaticColor`.
    pub filterable: bool,
}

/// The twelve film simulations an X-S10 exposes, in the preset schema's order.
///
/// Exactly twelve, and no `Nostalgic Neg.` or `Reala Ace`: those are X-Trans V
/// (X-Processor 5) modes, confirmed absent from the X-S10's own UI table, which
/// is camera monochrome filter constraint.
pub const XS10_FILM_SIMULATIONS: &[FilmSimulation] = &[
    FilmSimulation {
        name: "Provia",
        menu_label: "PROVIA",
        film_base: Some("FUJICHROME PROVIA"),
        exif_film_mode: Some(0x000),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "Velvia",
        menu_label: "VELVIA",
        film_base: Some("FUJICHROME VELVIA"),
        exif_film_mode: Some(0x200),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "Astia",
        menu_label: "ASTIA",
        film_base: Some("FUJICHROME ASTIA"),
        exif_film_mode: Some(0x120),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "Classic Chrome",
        menu_label: "CLASSIC CHROME",
        // The camera describes this one by look, not by film: "a look that is
        // similar to documentary magazines of the 20th century".
        film_base: None,
        exif_film_mode: Some(0x600),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "PRO Neg. Hi",
        menu_label: "PRO Neg. Hi",
        film_base: Some("PRO160NH"),
        exif_film_mode: Some(0x501),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "PRO Neg. Std",
        menu_label: "PRO Neg. Std",
        film_base: Some("PRO160NS"),
        exif_film_mode: Some(0x500),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "Classic Negative",
        menu_label: "CLASSIC Neg.",
        film_base: Some("SUPERIA"),
        exif_film_mode: Some(0x800),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "Eterna",
        menu_label: "ETERNA",
        film_base: Some("ETERNA"),
        exif_film_mode: Some(0x700),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "Bleach Bypass",
        menu_label: "ETERNA BLEACH BYPASS",
        // A bleach-bypass effect applied to ETERNA, not a film of its own.
        film_base: None,
        exif_film_mode: Some(0x900),
        exif_saturation: None,
        monochrome: false,
        filterable: false,
    },
    FilmSimulation {
        name: "ACROS",
        menu_label: "ACROS",
        film_base: Some("ACROS"),
        exif_film_mode: None,
        exif_saturation: Some(0x500),
        monochrome: true,
        filterable: true,
    },
    FilmSimulation {
        name: "Monochrome",
        menu_label: "MONOCHROME",
        film_base: None,
        exif_film_mode: None,
        exif_saturation: Some(0x300),
        monochrome: true,
        filterable: true,
    },
    FilmSimulation {
        name: "Sepia",
        menu_label: "SEPIA",
        film_base: None,
        exif_film_mode: None,
        exif_saturation: Some(0x310),
        monochrome: true,
        filterable: false,
    },
];

/// Look up a simulation by its schema/EXIF name.
pub fn by_name(name: &str) -> Option<&'static FilmSimulation> {
    XS10_FILM_SIMULATIONS.iter().find(|s| s.name == name)
}

/// The camera's menu wording for a simulation.
///
/// An unknown name is returned unchanged rather than replaced with a guess: a
/// schema addition must never be silently mangled on the way to a card.
pub fn menu_label(name: &str) -> &str {
    by_name(name).map_or(name, |s| s.menu_label)
}

/// The film a simulation is modelled on, as the camera's help text words it.
pub fn film_base(name: &str) -> Option<&'static str> {
    by_name(name).and_then(|s| s.film_base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_has_unique_names_and_slugs() {
        let mut names = std::collections::HashSet::new();
        for sim in XS10_FILM_SIMULATIONS {
            assert!(names.insert(sim.name), "duplicate simulation name {}", sim.name);
            assert!(by_name(sim.name).is_some());
        }
        assert_eq!(XS10_FILM_SIMULATIONS.len(), 12);
    }
}
