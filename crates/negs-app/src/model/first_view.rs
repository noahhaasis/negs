//! A photograph never developed opens on a quick view of its look while its
//! own develop is on its way (ticket 61): matched and developed at screen
//! size from Apple RAW 8, in about 0.9 s where RAW 9 takes 2.7 (24 MP NEF,
//! M1 Pro).
//!
//! It only stands in for the photograph, as a kept develop of an older
//! engine does (`placeholder`): it's in no cache, thumbnail or export, and
//! the match solved for it isn't stored. What follows it is what happens
//! without one, from a decode of its own (which may run beside it).

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

/// How a first view is asked for: until it's `cancelled`, and with the
/// photograph itself decoded in the helper meanwhile (`whole_beside`), so its
/// own develop is hardly later than without one.
pub(super) struct Asked {
    pub cancelled: Arc<AtomicBool>,
    pub whole_beside: bool,
}

/// The one being made: its number and whether it's no longer wanted.
pub(super) struct FirstView {
    id: u64,
    cancelled: Arc<AtomicBool>,
}

/// The helper has no first view of this file, or couldn't make it.
#[derive(Clone, Copy, Debug)]
pub(super) struct NoFirstView;

impl std::fmt::Display for NoFirstView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("No first view")
    }
}

impl std::error::Error for NoFirstView {}

impl Model {
    /// Whether `path`, as it opens with nothing developed to show, gets one.
    pub(super) fn has_first_view(&self, path: &Path) -> bool {
        is_raw(path) && json::boolean(&self.catalog["capabilities"]["first_view"])
    }

    /// Nothing is decoded, matched or developed beside it.
    pub(super) fn making_first_view(&self) -> bool {
        self.first_view.is_some()
    }

    /// The photograph was edited or left: its first view stops at its next
    /// step, and there's no other.
    pub(super) fn drop_first_view(&mut self) {
        self.first_view_due = false;
        if let Some(view) = self.first_view.take() {
            view.cancelled.store(true, Ordering::Relaxed);
        }
    }

    /// Starts the first view the open photograph is due, before anything
    /// else of it is asked of the helper. It doesn't wait for a develop
    /// ahead, which may be this photograph's own: that one ends it
    /// (`show_exact_screen`). Its end renders (`first_view_made`).
    pub(super) fn start_first_view(&mut self) {
        if !self.first_view_due || !self.ready || self.closing {
            return;
        }
        let (Some(source), Some(engine)) = (self.source.clone(), self.engine.clone()) else { return };
        self.first_view_due = false;
        if self.image.is_some()
            || self.shows_exact_screen()
            || !self.as_opened
            || self.matching_brightness
            || self.cropping()
            || self.comparison().is_some()
        {
            return;
        }
        self.first_view_count += 1;
        let id = self.first_view_count;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.first_view = Some(FirstView { id, cancelled: cancelled.clone() });
        let generation = self.source_generation;
        // Two decodes take more memory, and a third at once (one ahead) more
        // time than it saves.
        let whole_beside = host::develop_ahead().ahead > 1 && !self.developing_ahead();
        let (state, needs_match) = (self.state.clone(), self.brightness_match_pending());
        let (solving, space) = (self.solving(), self.preview_space().to_string());
        crate::trace::event("first_view_start", || json!({"generation": generation}));
        let started = Instant::now();
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            let asked = Asked { cancelled, whole_beside };
            let made = (|| {
                let state = match batch::solve_match(&engine, &source, &state, needs_match, &solving, generation, "first-view", Some(&asked)) {
                    Ok((matched, _)) => matched,
                    Err(error) if error.is::<NoFirstView>() || error.is::<engine::Superseded>() => return Err(error),
                    // Unmatched, as it would open.
                    Err(_) => state,
                };
                let buffer = spektrafilm_io::frame_buffer::FrameBuffer::new(engine.directory(), "first-view.rgba");
                ahead::develop_screen(&engine, &source, &state, &space, generation, buffer, &asked.cancelled, true)
            })();
            crate::trace::event("first_view_done", || json!({
                "generation": generation, "ms": engine::elapsed_ms(started), "error": made.as_ref().err().map(|e| format!("{e:#}")),
            }));
            let screen = made.ok().map(|develop| develop.screen());
            host::post(move |model: &mut Model| model.first_view_made(id, screen));
        });
    }

    fn first_view_made(&mut self, id: u64, screen: Option<ahead::Screen>) {
        if self.first_view.as_ref().is_none_or(|view| view.id != id) {
            return;
        }
        self.first_view = None;
        if self.closing {
            return;
        }
        if let Some(screen) = screen
            && self.image.is_none()
            && !self.shows_exact_screen()
        {
            crate::trace::event("first_view_shown", || json!({"generation": self.source_generation}));
            self.show_placeholder(screen.picture, screen.size, self.source_generation);
            self.first_view_shown = true;
        }
        self.schedule_render();
    }
}
