//! Text placed by its baseline. GPUI centres a line's ascent and descent in
//! its line box, and knows no baselines: `items_center` lines up the boxes'
//! middles and `items_baseline` their feet. Newsreader's metrics put its
//! baseline 0.24 em under that middle and the system font's 0.38 em, so a
//! centred serif value stands over the label beside it, and serif words sit
//! high in their buttons. The nudges here are how far down to move such text
//! (`relative().top(…)`), from the fonts' own metrics, so that they hold for
//! every theme and platform.

use gpui::{Font, TextSystem, Window, px};

use crate::theme_gpui::{GpuiTheme, scale};

/// How far under the middle of its line box text in `font` has its baseline.
pub fn baseline_drop(text: &TextSystem, font: &Font, size: f32) -> f32 {
    let id = text.resolve_font(font);
    // Some platforms give the descent below the baseline as negative.
    let (ascent, descent) = (f32::from(text.ascent(id, px(size))), f32::from(text.descent(id, px(size))).abs());
    (ascent - descent) / 2.0
}

/// Puts capitals and figures in the middle of the line box.
pub fn caps_nudge(text: &TextSystem, font: &Font, size: f32) -> f32 {
    caps_drop(text, font, size) - baseline_drop(text, font, size)
}

/// The baseline, under the middle, that centres capitals and figures there.
pub fn caps_drop(text: &TextSystem, font: &Font, size: f32) -> f32 {
    f32::from(text.cap_height(text.resolve_font(font), px(size))) / 2.0
}

/// The middle of the device pixel that `drop` under the middle of a line
/// `height` tall falls in. GPUI snaps every box to a device pixel and floors
/// the glyphs to one, so text aimed at a pixel's edge can land on either side
/// of it; aimed at its middle it lands in it.
pub fn snap_drop(window: &Window, height: f32, drop: f32) -> f32 {
    snap(window.scale_factor(), height, drop)
}

fn snap(scale: f32, height: f32, drop: f32) -> f32 {
    (((height / 2.0 + drop) * scale).floor() + 0.5) / scale - height / 2.0
}

/// How far under the middle of a row `height` tall its label (the UI font at
/// `size` in GPUI's own line height, centred) has its baseline on screen,
/// for [`baseline_drop`]s to be taken from.
pub fn label_drop(window: &Window, label: &Font, size: f32, height: f32) -> f32 {
    let scale = window.scale_factor();
    let drop = baseline_drop(window.text_system(), label, size);
    snap(scale, height, drop + snapped_by(scale, height, size * LINE_HEIGHT))
}

/// GPUI's default line height, in ems.
const LINE_HEIGHT: f32 = 1.618_034;

/// How far snapping to a device pixel moves a box `line` tall, centred in `height`.
fn snapped_by(scale: f32, height: f32, line: f32) -> f32 {
    let top = (height - line) / 2.0 * scale;
    (top.round() - top) / scale
}

/// Puts text centred in a row `height` tall on the baseline of the row's
/// label (the UI font at `scale::ROW_LABEL`).
pub fn row_nudge(window: &Window, theme: &GpuiTheme, height: f32, font: &Font, size: f32) -> f32 {
    label_drop(window, &theme.ui_font(gpui::FontWeight::NORMAL), scale::ROW_LABEL, height) - baseline_drop(window.text_system(), font, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The device pixel a baseline is drawn in, as GPUI gets there: the
    /// centred box snapped, then the glyphs floored.
    fn pixel(scale: f32, height: f32, line: f32, drop: f32, nudge: f32) -> f32 {
        let top = (((height - line) / 2.0 + nudge) * scale).round();
        (top + (line / 2.0 + drop) * scale).floor()
    }

    #[test]
    fn a_value_lands_on_its_labels_pixel_at_every_scale() {
        // San Francisco 12 beside Newsreader 14.5 (and Plain's 13.775) in an 18 px line.
        let (label, line) = (4.535, 12.0 * LINE_HEIGHT);
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            for height in [20.0, 26.0, 29.0, 33.0] {
                let target = snap(scale, height, label + snapped_by(scale, height, line));
                for value in [3.4075, 5.206] {
                    assert_eq!(
                        pixel(scale, height, 18.0, value, target - value),
                        pixel(scale, height, line, label, 0.0),
                        "{scale}x, {height} tall"
                    );
                }
            }
        }
    }
}
