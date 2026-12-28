//! The engine's joystick API and SIL's pad and input device tables. A `Pad` is made only for
//! a pad the engine reports connected.

use super::api::api;
use super::mem::Obj;
use super::offsets::{EVDEV_INFO_SIZE, SIL_TABLE_LEN, SILJOY_EVENT_DEV, SILJOY_SIZE};

/// The engine's full motor strength.
pub const FULL_STRENGTH: f32 = 1.0;

/// The pads the engine numbers, within SIL's table.
pub fn count() -> i32 {
    // SAFETY: the engine's pad count.
    unsafe { (api().joy_count)() }.clamp(0, SIL_TABLE_LEN as i32)
}

/// Lets the engine read pads while its window lacks focus.
pub fn enable_unfocused() {
    // SAFETY: the engine's joystick switch.
    unsafe { (api().joy_enable_unfocused)(1) };
}

/// A pad the engine reports connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pad(i32);

impl Pad {
    /// Pad `dev` while the engine reports it connected.
    pub fn connected(dev: i32) -> Option<Pad> {
        // SAFETY: the engine's query on an index below its count.
        let on = (0..count()).contains(&dev) && unsafe { (api().joy_connected)(dev) } != 0;
        on.then_some(Pad(dev))
    }

    /// Whether raw button `raw` is down; false for a negative one.
    pub fn button_down(self, raw: i32) -> bool {
        // SAFETY: the engine's button query on a connected pad.
        raw >= 0 && unsafe { (api().joy_button_state)(self.0, raw) } != 0
    }

    /// The engine's raw button behind SIL button `button`.
    pub fn button_mapping(self, button: i32) -> i32 {
        // SAFETY: the engine's button mapping on a connected pad.
        unsafe { (api().joy_button_mapping)(self.0, button) }
    }

    /// Stick `stick`, x then y.
    pub fn stick(self, stick: i32) -> [f32; 2] {
        let (mut x, mut y) = (0.0f32, 0.0f32);
        // SAFETY: the engine writes both axes of a stick of a connected pad.
        unsafe { (api().joy_read_stick)(self.0, stick, &mut x, &mut y) };
        [x, y]
    }

    pub fn stick_count(self) -> i32 {
        // SAFETY: the engine's stick count of a connected pad.
        unsafe { (api().joy_num_sticks)(self.0) }
    }

    /// The D-pad, x then y.
    pub fn dpad(self) -> [i32; 2] {
        let (mut x, mut y) = (0, 0);
        // SAFETY: the engine writes both D-pad axes of a connected pad.
        unsafe { (api().joy_read_dpad)(self.0, &mut x, &mut y) };
        [x, y]
    }

    /// Runs both motors at `strength` for `seconds`.
    pub fn rumble(self, strength: f32, seconds: f32) {
        // SAFETY: the engine's rumble on a connected pad.
        unsafe { (api().joy_rumble)(self.0, strength, strength, seconds) };
    }

    /// SIL's entry of the pad.
    pub fn entry(self) -> Option<Obj> {
        // SAFETY: SIL's pad table.
        unsafe { Obj::table_entry(api().sil_joysticks, self.0, SIL_TABLE_LEN, SILJOY_SIZE) }
    }

    /// SIL's entry of the pad's input device.
    pub fn device(self) -> Option<Obj> {
        let entry = self.entry()?;
        let dev = entry.i32(SILJOY_EVENT_DEV);
        // SAFETY: SIL's device table.
        unsafe { Obj::table_entry(api().sil_event_info, dev, SIL_TABLE_LEN, EVDEV_INFO_SIZE) }
    }
}
