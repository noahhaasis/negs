//! Fujifilm camera recipe schema and validation.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Slot {
    C1,
    C2,
    C3,
    C4,
    C5,
    C6,
    C7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DrPriority {
    Off,
    Weak,
    Strong,
    Auto,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recipe {
    pub slot: Slot,
    pub film_simulation: String,
    /// -2..=+4 on the 13-step camera tone scale.
    pub highlight_tone: i8,
    pub shadow_tone: i8,
    pub color: i8,
    pub sharpness: i8,
    pub noise_reduction: i8,
    pub dr_priority: Option<DrPriority>,
    pub color_chrome_effect: Option<String>,
    pub color_chrome_fx_blue: Option<String>,
    pub grain_effect_roughness: Option<String>,
    pub grain_effect_size: Option<String>,
    pub clarity: i8,
    pub white_balance_kelvin: Option<u32>,
    pub white_balance_fine_tune_red: i8,
    pub white_balance_fine_tune_blue: i8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValidationError {
    OutOfRange {
        field: &'static str,
        value: i8,
        min: i8,
        max: i8,
    },
    DrPriorityConflict,
}

impl std::fmt::Display for ValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ValidationError::OutOfRange { field, value, min, max } => {
                write!(f, "{field} value {value} out of range {min}..={max}")
            }
            ValidationError::DrPriorityConflict => {
                write!(f, "dRangePriority is mutually exclusive with manual highlight/shadow tone")
            }
        }
    }
}

impl std::error::Error for ValidationError {}

/// Enforce camera recipe parameter ranges and DR-priority / manual-tone mutual exclusion.
pub fn validate(recipe: &Recipe) -> Result<(), ValidationError> {
    let check = |field: &'static str, value: i8, min: i8, max: i8| {
        if value < min || value > max {
            Err(ValidationError::OutOfRange {
                field,
                value,
                min,
                max,
            })
        } else {
            Ok(())
        }
    };

    check("highlight_tone", recipe.highlight_tone, -2, 4)?;
    check("shadow_tone", recipe.shadow_tone, -2, 4)?;
    check("color", recipe.color, -4, 4)?;
    check("sharpness", recipe.sharpness, -4, 4)?;
    check("noise_reduction", recipe.noise_reduction, -4, 4)?;
    check("clarity", recipe.clarity, -5, 5)?;

    if recipe.dr_priority.is_some() && (recipe.highlight_tone != 0 || recipe.shadow_tone != 0) {
        return Err(ValidationError::DrPriorityConflict);
    }

    Ok(())
}
