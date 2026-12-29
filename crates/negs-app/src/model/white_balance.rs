//! Prep's white balance picker: a click on something grey in a RAW sets
//! White balance to Custom, with the temperature and tint that develop that
//! spot grey.

use super::*;
use crate::negative::Pick;

impl Model {
    /// The picker is for a RAW developed as a scene. A negative's colour is
    /// balanced in its print, with Pick neutral.
    fn can_pick_white_balance(&self) -> bool {
        self.is_raw && self.source.is_some() && !self.is_negative()
    }

    /// The picker's button: the canvas takes the next click as something
    /// grey. Pressed again, the picker is put down.
    pub fn toggle_white_balance_pick(&mut self) {
        if self.negative.pick == Some(Pick::WhiteBalance) {
            self.cancel_negative_pick();
        } else if self.can_pick_white_balance() {
            self.end_tray(true);
            self.negative.pick = Some(Pick::WhiteBalance);
            self.mark(dirty::CANVAS | dirty::INSPECTOR | dirty::STATUS);
        }
    }

    /// The picker's averaging area, in pixels: Photoshop's eyedropper sizes.
    pub fn white_balance_pick_size(&self) -> u32 {
        self.prefs.white_balance_pick_size
    }

    /// The picker's averaging area, kept with the other preferences.
    pub fn set_white_balance_pick_size(&mut self, size: u32) {
        if [1, 3, 5, 11, 31, 51, 101].contains(&size) {
            self.prefs.white_balance_pick_size = size;
            self.prefs.save();
        }
    }

    /// The picker's size menu: the picker taken in hand, if it can be.
    pub fn activate_white_balance_pick(&mut self) {
        if self.negative.pick != Some(Pick::WhiteBalance) && self.can_pick_white_balance() {
            self.end_tray(true);
            self.negative.pick = Some(Pick::WhiteBalance);
            self.mark(dirty::CANVAS | dirty::INSPECTOR | dirty::STATUS);
        }
    }

    /// The picker's click at `point`, fractions of the whole photograph: the
    /// balance the helper reads there, as one undo step.
    pub(super) fn pick_white_balance(&mut self, point: [f64; 2]) {
        let (Some(engine), Some(source)) = (self.engine.clone(), self.source.clone()) else { return };
        let generation = self.source_generation;
        let asked = self.state.value("io.raw_white_balance").clone();
        let command = json!({"command": "white_balance_pick", "input": source, "source_generation": generation, "params": self.state.params, "point": point, "size": self.prefs.white_balance_pick_size});
        // The wait's words, until the render of the picked balance says its
        // own. A pick that changes nothing renders nothing: the words from
        // before come back.
        const READING: &str = "Reading the white balance…";
        let before = std::mem::replace(&mut self.status, READING.into());
        self.mark(dirty::STATUS);
        engine.request(command, engine::timeout_for("white_balance_pick"), move |result| {
            host::post(move |model: &mut Model| {
                if model.status == READING {
                    model.status = before;
                    model.mark(dirty::STATUS);
                }
                // An answer for another photograph, or for a balance changed
                // since, is dropped.
                if generation != model.source_generation || model.closing || *model.state.value("io.raw_white_balance") != asked {
                    return;
                }
                match result {
                    Ok((_, reply)) => model.set_picked_white_balance(json::number(&reply["temperature"]), json::number(&reply["tint"])),
                    Err(error) => model.report(&error),
                }
            });
        });
    }

    /// Custom, at the picked temperature and tint as their sliders hold them.
    fn set_picked_white_balance(&mut self, temperature: f64, tint: f64) {
        let mut next = self.state.clone();
        json::set(&mut next.params, "io.raw_white_balance.mode", "custom".into());
        for (slider, value) in [(state::WB_TEMPERATURE, temperature), (state::WB_TINT, tint)] {
            let state::Adjustment::Slider { path, low, high, step, .. } = slider else { continue };
            json::set(&mut next.params, path, json::num(state::snap(value, low, high, step)));
        }
        self.apply(next, "Pick White Balance");
    }
}
