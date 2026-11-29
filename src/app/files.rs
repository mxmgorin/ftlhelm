//! The layer's side of the layout file: the settings as the layer holds them, their save, and
//! the reload of a changed file.

use crate::app::layer::Layer;
use crate::config::layout::Layout;
use crate::config::settings::Values;
use crate::sys::util::log;
use crate::ui::overlay::{LAYOUT_NOTICE_S, LAYOUT_UPDATED_NOTICE, Notice};

impl Layer {
    /// The settings as the layer holds them, the zoom at its level, as the layout file writes
    /// them.
    pub fn tuned(&self) -> Values {
        let mut cfg = self.cfg.clone();
        cfg.zoom = self.zoom.level;
        cfg.values()
    }

    /// Writes the settings that differ from what the layout file holds into its [config]
    /// section.
    pub fn save_tuned(&mut self) {
        let now = self.tuned();
        self.files.save(now);
    }

    /// Re-reads the layout when its mtime changes, at most once per poll interval.
    pub fn poll_files(&mut self, t: f64) {
        let Some(reload) = self.files.poll(t) else {
            return;
        };
        if reload.upgraded {
            self.notice = Some(Notice::for_seconds(LAYOUT_UPDATED_NOTICE, LAYOUT_NOTICE_S));
        }
        self.load_layout(&reload.text, &reload.origin);
        self.files.mark_written(self.tuned());
    }

    /// Replaces the layout and the settings with those parsed from `text`, closing any wheel,
    /// dropping pushed states and pending presses, and setting the zoom level.
    pub fn load_layout(&mut self, text: &str, origin: &str) {
        let (layout, cfg) = Layout::parse(text);
        self.close_wheel();
        log!("layout: {} states, {} wheels from {origin}", layout.states.len(), layout.wheels.len());
        self.cfg = cfg;
        log!("config:{}", self.cfg.describe());
        self.zoom.level = self.cfg.zoom;
        self.layout = layout;
        self.bind.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::settings::PREVIOUS_LAYOUT_EXT;
    use crate::game::fake::with_game;

    #[test]
    fn an_old_layout_file_loads_upgraded_with_a_notice() {
        with_game(|_| {
            let path = std::env::temp_dir().join(format!("ftlhelm-test-reload-{}.ini", std::process::id()));
            std::fs::write(&path, "[config]\nzoom = 2\n").expect("a writable temp dir");
            let mut l = Layer::default();
            l.files.path = Some(path.clone());
            l.poll_files(0.0);
            assert!(l.notice.is_some());
            assert_eq!(l.cfg.zoom, 2.0, "the old file's settings carry over");
            assert!(!l.layout.wheels.is_empty(), "the default's wheels load");
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(path.with_extension(PREVIOUS_LAYOUT_EXT));
        });
    }
}
