//! A photograph without a film (Settings › New photographs › Film: None):
//! the camera's own picture shows, and nothing of it is decoded or
//! developed until a film is chosen or its films are looked at.

use super::*;

/// What stands for the film's name before there is one.
pub const NO_FILM: &str = "No film";

impl Model {
    /// The canvas shows the camera's picture because there's no film.
    pub fn shows_camera_picture(&self) -> bool {
        self.state.undeveloped && self.image.is_none() && self.placeholder.is_some()
    }

    /// The film was taken back (Undo, Reset): the develop goes, and the
    /// camera's picture shows again.
    pub(super) fn drop_develop(&mut self) {
        self.cancel_brightness_match();
        self.drop_held("no film");
        self.hold_original(false);
        self.image = None;
        self.shown_frame = None;
        self.kept = None;
        self.stand_in = None;
        self.placeholder = None;
        self.placeholder_exact = false;
        self.first_view_shown = false;
        self.late_placeholder = None;
        self.develop_hold = None;
        // The develop kept under these edits isn't this photograph's any more.
        self.screen_key = None;
        self.original_cache = None;
        self.showing_cached_preview = false;
        self.showing_interactive_frame = false;
        self.render_failed = false;
        self.develop_error = None;
        self.size_error = None;
        self.preview_scale = 1.0;
        self.status.clear();
        self.hide_activity();
        if self.film_histogram.take().is_some() {
            self.mark(dirty::TONE_GRAPH);
        }
        match self.camera_picture.clone() {
            Some((picture, size)) => {
                self.placeholder_size = size;
                self.placeholder = Some(picture);
                self.update_histogram();
            }
            None => {
                self.update_histogram();
                self.load_camera_picture(PIXELS);
            }
        }
        self.mark(dirty::CANVAS | dirty::STATUS | dirty::CHROME | dirty::STRUCTURE | dirty::COMPARE);
    }

    /// Its first film: it develops as an opened photograph does, on a quick
    /// first view unless the helper has decoded it for its films already.
    pub(super) fn first_film(&mut self) {
        self.mark(dirty::STRUCTURE | dirty::LAYOUT);
        let Some(source) = self.source.clone().filter(|_| self.image.is_none()) else { return };
        self.as_opened = true;
        self.develop_tag = true;
        self.first_view_due = self.has_first_view(&source) && self.decoded != Some(self.source_generation);
        self.schedule_tone_curve();
    }

    /// The brightness its films are shown at is known, or can't be.
    pub(super) fn matched_for_films(&self) -> bool {
        let failed = self.match_decode_failed == Some((self.revision, self.source_generation));
        !self.matching_brightness && (failed || !self.brightness_match_pending())
    }

    pub(super) fn load_camera_picture(&self, pixels: u32) {
        let (Some(source), generation) = (self.source.clone(), self.source_generation) else { return };
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            let Some((picture, size)) = crate::thumbnail::camera_picture(&source, pixels) else { return };
            host::post(move |model: &mut Model| {
                if model.state.undeveloped {
                    model.show_placeholder(picture, size, generation);
                }
            });
        });
    }

    /// Looked at larger than fits: the camera's whole picture replaces the
    /// one read for the window.
    pub(super) fn sharpen_camera_picture(&mut self) {
        if !self.shows_camera_picture() || self.sharpened == Some(self.source_generation) {
            return;
        }
        let Some(shown) = &self.placeholder else { return };
        if f64::from(shown.width.max(shown.height)) + 1.0 >= self.placeholder_size.width.max(self.placeholder_size.height) {
            return;
        }
        self.sharpened = Some(self.source_generation);
        self.load_camera_picture(crate::picture::MAX_PREVIEW);
    }
}

/// The long side the camera's picture is read at for the window.
pub(super) const PIXELS: u32 = 2048;
