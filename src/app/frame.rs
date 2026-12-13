//! The layer's frame: what it does once a frame, in order, before the game's own loop runs.

use crate::app::layer::Layer;
use crate::game::api::api;
use crate::game::{hotkey_screen, sound, state};
use crate::input::touch;
use crate::sys::crash;
use crate::sys::util::log;
use crate::ui::{shrink, text};

impl Layer {
    /// Runs the layer's frame at `t` seconds since load; returns whether the frame rate log
    /// times the game's loop after it.
    pub fn run_frame(&mut self, t: f64) -> bool {
        let frame = self.clock.tick(t);
        let fps_on = self.fps.frame(t, self.cfg.fps_log);
        if frame.count == 1 {
            log!("first OnLoop");
            sound::report();
            if self.touch.hooked {
                touch::report();
            }
            crash::install(api().onloop);
        }
        self.poll_files(t);
        self.update_hud();
        self.update_ipad_art();
        self.update_banner_art();
        if let Some(options) = state::open_options() {
            hotkey_screen::release_stray_waits(options);
        }
        text::keep_boxes_to(self.zoom.span);
        text::update(self.cfg.text_scale, state::app(), self.zoom.target);
        shrink::configure(self.cfg.frame_filter);
        self.run_queued_clicks();
        self.run_volley();
        self.sync_cursor();
        self.build_zones();
        if self.cfg.focus_first {
            self.focus_first_on_open();
            self.keep_focus();
        }
        self.update_beam();
        self.poll_commands();
        self.follow_text_input();
        self.apply_touch(t);
        let pad = self.poll_pad(frame.dt);
        self.apply_pad(pad, t, frame.dt);
        self.run_volley();
        self.update_zoom(frame.dt);
        if self.debug && frame.beat {
            log!(
                "{} frames, pad {}, cursor {},{}, depth {}",
                frame.count,
                self.pad.index.unwrap_or(-1),
                self.cursor.last_x,
                self.cursor.last_y,
                self.bind.depth()
            );
        }
        self.fps_count_layer(fps_on.then_some(t));
        fps_on
    }
}
