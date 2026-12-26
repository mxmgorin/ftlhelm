//! The layer's state, and the one borrow of it a hook holds at a time on the game's thread.

use std::cell::RefCell;

use super::init;
use crate::config::layout::Layout;
use crate::config::settings::{FileWatch, Settings};
use crate::debug::commands::Commands;
use crate::debug::fps::FpsLog;
use crate::input::assist::Actions;
use crate::input::bindings::Bindings;
use crate::input::cursor::{Cursor, FirstFocus};
use crate::input::pad::PadState;
use crate::input::touch::Touch;
use crate::input::zones::Zones;
use crate::sys::util::FrameClock;
use crate::ui::badge::{BadgeLine, BannerArt};
use crate::ui::draw::{Images, WHEEL_FONT};
use crate::ui::help::Help;
use crate::ui::hud::Hud;
use crate::ui::ipad_art::IpadArt;
use crate::ui::keyboard::Keyboard;
use crate::ui::overlay::Notice;
use crate::ui::wheel::WheelUi;
use crate::ui::zoom::Zoom;

/// Everything the hooks share; each module adds its methods.
pub struct Layer {
    pub debug: bool,
    pub clock: FrameClock,
    pub cfg: Settings,
    pub files: FileWatch,
    pub layout: Layout,
    pub bind: Bindings,
    pub cursor: Cursor,
    pub focus: FirstFocus,
    pub zones: Zones,
    pub actions: Actions,
    pub pad: PadState,
    pub touch: Touch,
    pub wheel: WheelUi,
    pub zoom: Zoom,
    pub hud: Hud,
    pub ipad_art: IpadArt,
    pub images: Images,
    pub banner_art: BannerArt,
    pub badge: BadgeLine,
    /// The font of the wheel's text.
    pub plate_font: i32,
    pub help: Help,
    pub keyboard: Keyboard,
    pub notice: Option<Notice>,
    pub cmd: Commands,
    pub fps: FpsLog,
}

impl Default for Layer {
    fn default() -> Self {
        Layer {
            debug: false,
            clock: FrameClock::default(),
            cfg: Settings::default(),
            files: FileWatch::default(),
            layout: Layout::default(),
            bind: Bindings::default(),
            cursor: Cursor::default(),
            focus: FirstFocus::default(),
            zones: Zones::default(),
            actions: Actions::default(),
            pad: PadState::default(),
            touch: Touch::default(),
            wheel: WheelUi::default(),
            zoom: Zoom::default(),
            hud: Hud::default(),
            ipad_art: IpadArt::default(),
            images: Images::default(),
            banner_art: BannerArt::default(),
            badge: BadgeLine::default(),
            plate_font: WHEEL_FONT,
            help: Help::default(),
            keyboard: Keyboard::default(),
            notice: None,
            cmd: Commands::default(),
            fps: FpsLog::default(),
        }
    }
}

thread_local! {
    /// The layer, made and set up on first use and never dropped, as the game may run hooks
    /// while it exits.
    static LAYER: RefCell<Option<&'static mut Layer>> = const { RefCell::new(None) };
}

/// Runs `f` on the layer; None when another hook up the stack holds it, so a call the game
/// makes back into a hook skips the layer.
pub fn with_layer<R>(f: impl FnOnce(&mut Layer) -> R) -> Option<R> {
    LAYER.with(|cell| {
        let mut slot = cell.try_borrow_mut().ok()?;
        let layer = slot.get_or_insert_with(|| {
            let layer = Box::leak(Box::<Layer>::default());
            init::set_up(layer);
            layer
        });
        Some(f(layer))
    })
}
