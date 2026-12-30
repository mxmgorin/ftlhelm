//! Inputs and commands the game takes: keys, Shift, mouse events, crew and weapon cycling,
//! weapon moves, and tabs.

use std::cell::Cell;
use std::ffi::{c_int, c_uint};

use super::api::api;
use super::mem::Obj;
use super::offsets::*;
use super::state;

thread_local! {
    /// How many holders want Shift down; outside the layer, as the game queries it mid-hook.
    static SHIFT_COUNT: Cell<i32> = const { Cell::new(0) };
}

pub fn shift_held() -> bool {
    SHIFT_COUNT.get() > 0
}

pub fn shift_count() -> i32 {
    SHIFT_COUNT.get()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseButton {
    Left,
    Right,
}

pub fn key_down(code: i32) {
    // SAFETY: the game's key handler on its CApp.
    unsafe { (api().key_down)(state::app_ptr(), code) }
}

pub fn key_up(code: i32) {
    // SAFETY: as for key_down.
    unsafe { (api().key_up)(state::app_ptr(), code) }
}

/// Types `c` into the text field the game edits.
pub fn type_char(c: char) {
    // SAFETY: the game's text handler on its CApp.
    unsafe { (api().text_input)(state::app_ptr(), c as c_int) }
}

/// Applies `event`, a CEvent::TextEvent, to the text field the game edits.
pub fn text_event(event: i32) {
    // SAFETY: as for type_char.
    unsafe { (api().text_event)(state::app_ptr(), event) }
}

/// Holds Shift down while any caller wants it, in the engine's key state and in the flag
/// CApp::OnLoop samples once a frame for the hotkeys.
/// A release with no caller holding it does nothing.
pub fn set_shift(on: bool) {
    let next = |n: i32| if on { n + 1 } else { (n - 1).max(0) };
    let old = SHIFT_COUNT.get();
    SHIFT_COUNT.set(next(old));
    let (was, now) = (old > 0, next(old) > 0);
    if let Some(app) = state::app() {
        app.set::<u8>(CAPP_SHIFT_HELD, now as u8);
    }
    if !was && now {
        key_down(KEY_LSHIFT);
    } else if was && !now {
        key_up(KEY_LSHIFT);
    }
}

/// Trades the weapons in slots `a` and `b` of a weapon control and rebinds its boxes.
pub fn move_weapon(control: Obj, a: usize, b: usize) {
    // SAFETY: the weapon control's SwapArmaments and CheckWeapons on itself.
    unsafe {
        (api().weapon_swap)(control.ptr(), a as c_uint, b as c_uint);
        (api().weapon_check)(control.ptr());
    }
}

/// Trades the drones in slots `a` and `b` of a drone control and rebinds its boxes.
pub fn move_drone(control: Obj, a: usize, b: usize) {
    // SAFETY: the drone control's SwapArmaments and CheckDrones on itself.
    unsafe {
        (api().drone_swap)(control.ptr(), a as c_uint, b as c_uint);
        (api().drone_check)(control.ptr());
    }
}

pub fn tap_key(code: i32, shift: bool) {
    if shift {
        set_shift(true);
    }
    key_down(code);
    key_up(code);
    if shift {
        set_shift(false);
    }
}

/// Empties the crew selection.
pub fn clear_crew_selection() {
    if let Some(gui) = state::gui() {
        // SAFETY: ClearSelectedCrew on the GUI's CrewControl.
        unsafe { (api().clear_crew)(gui.at(GUI_CREW_CONTROL).ptr()) };
    }
}

/// Drops `member`, a crew member of the crew control's, from the crew selection.
pub fn deselect_crew(member: Obj) {
    if let Some(gui) = state::gui() {
        // SAFETY: DeselectCrew on the GUI's CrewControl with one of its crew.
        unsafe { (api().deselect_crew)(gui.at(GUI_CREW_CONTROL).ptr(), member.ptr()) };
    }
}

/// Has `systems`, a SystemControl, rebuild its subsystem box at its position.
pub fn rebuild_subsystem_box(systems: Obj) {
    // SAFETY: SystemControl::UpdateSubSystemBox on a system control of the game.
    unsafe { (api().update_sub_box)(systems.ptr()) };
}

/// Drops the crew boxes of `crew`, a CrewControl; its next OnLoop builds them again.
pub fn clear_crew_boxes(crew: Obj) {
    // SAFETY: CrewControl::ClearCrewBoxes on a crew control of the game.
    unsafe { (api().clear_crew_boxes)(crew.ptr()) };
}

/// Toggles the game's pause, as its pause key does.
pub fn toggle_pause() {
    tap_key(KEY_SPACE, false);
}

/// A point in window pixels, as the game's mouse handlers take it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowPoint {
    pub x: i32,
    pub y: i32,
}

/// Moves the game's mouse to `at`, by `(dx, dy)` since the last move, with buttons held.
pub fn mouse_move(at: WindowPoint, (dx, dy): (i32, i32), left: bool, right: bool) {
    // SAFETY: the game's mouse handler on its CApp.
    unsafe { (api().mouse_move)(state::app_ptr(), at.x, at.y, dx, dy, left, false, right) }
}

pub fn mouse_button(button: MouseButton, down: bool, at: WindowPoint) {
    let a = api();
    let f = match (button, down) {
        (MouseButton::Left, true) => a.lbutton_down,
        (MouseButton::Left, false) => a.lbutton_up,
        (MouseButton::Right, true) => a.rbutton_down,
        (MouseButton::Right, false) => a.rbutton_up,
    };
    // SAFETY: the game's mouse handler on its CApp.
    unsafe { f(state::app_ptr(), at.x, at.y) }
}

/// Selects the living crew member after the first selected one, wrapping.
pub fn select_next_crew() {
    let crew: Vec<(usize, Obj)> = state::boxed_crew().into_iter().filter(|&(i, _)| i < CREW_HOTKEYS).collect();
    let count = crew.len();
    if count == 0 {
        return;
    }
    let start = crew.iter().position(|&(_, m)| state::crew_is_selected(m));
    for n in 1..=count {
        let (i, m) = crew[(start.unwrap_or(count - 1) + n) % count];
        if !state::crew_dead(m) {
            tap_key(KEY_F1 + i as i32, false);
            return;
        }
    }
}

/// Sets off the lockdowns of the selected charged crystals, else of the only charged crystal.
pub fn lockdown() {
    let state::Lockdown::Ready(crystals) = state::lockdown() else {
        return;
    };
    for crystal in crystals {
        // SAFETY: ActivatePower on a living crystal of the player's crew.
        unsafe { (api().crystal_lockdown)(crystal.ptr()) };
    }
}

/// Arms the first powered weapon without a target, or the first powered one when all hold
/// one; with a weapon armed, the next powered one after it, wrapping.
pub fn arm_next() {
    let Some(control) = state::weapon_control() else {
        return;
    };
    let slots = WEAPON_SLOTS as usize;
    let powered = |i: usize| state::armament_item(control, i).filter(|w| w.flag(WEAPON_POWERED));
    let pick = match state::armed_slot(control) {
        Some(armed) => (1..=slots).map(|n| (armed + n) % slots).find(|&i| powered(i).is_some()),
        None => (0..slots)
            .find(|&i| powered(i).is_some_and(|w| !state::weapon_aimed(w)))
            .or_else(|| (0..slots).find(|&i| powered(i).is_some())),
    };
    if let Some(i) = pick {
        tap_key(weapon_key(i), false);
    }
}

/// The key that selects the weapon in `slot`.
pub fn weapon_key(slot: usize) -> i32 {
    KEY_FIRST_WEAPON + slot as i32
}

/// Selects the weapon in `slot`, which clears its target; returns whether it is armed after.
pub fn select_weapon(control: Obj, slot: usize) -> bool {
    tap_key(weapon_key(slot), false);
    state::armed_slot(control) == Some(slot)
}

/// Steps the open ship or store screen's tab, wrapping; each page of the store's buy tab
/// counts as a tab.
pub fn tab_step(dir: i32) {
    let Some(tabbed) = state::open_tabbed() else {
        return;
    };
    let store = state::open_store();
    let pages = |tab: u32| match store {
        Some(s) if tab == STORE_BUY_TAB as u32 => state::store_pages(s),
        _ => 1,
    };
    let tabs = tabbed.at(TABBED_BUTTONS).ptr_count() as u32;
    let screens: Vec<(u32, u32)> = (0..tabs).flat_map(|t| (0..pages(t)).map(move |p| (t, p))).collect();
    let current = tabbed.get::<u32>(TABBED_CURRENT);
    let page = match store {
        Some(s) if pages(current) > 1 => s.flag(STORE_SHOW_PAGE2) as u32,
        _ => 0,
    };
    let Some(at) = screens.iter().position(|&s| s == (current, page)) else {
        return;
    };
    let (tab, page) = screens[(at as i32 + dir).rem_euclid(screens.len() as i32) as usize];
    if tab != current {
        // SAFETY: SetTab on the open TabbedWindow with an index below its tab count.
        unsafe { (api().set_tab)(tabbed.ptr(), tab) }
    }
    if pages(tab) > 1 {
        // The screen passes keys to its current tab's window.
        tap_key(KEY_STORE_FIRST_PAGE + page as i32, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::fake::{Call, Game, calls, keys_down, with_game};
    use std::mem::size_of;

    #[test]
    fn a_stray_shift_release_leaves_the_next_hold_working() {
        with_game(|_| {
            set_shift(false);
            assert_eq!((shift_count(), calls()), (0, vec![]));
            set_shift(true);
            set_shift(true);
            set_shift(false);
            assert_eq!(calls(), [Call::KeyDown(KEY_LSHIFT)], "held while one holder is left");
            set_shift(false);
            assert_eq!((shift_count(), calls()), (0, vec![Call::KeyUp(KEY_LSHIFT)]));
        });
    }

    #[test]
    fn the_next_weapon_is_the_first_without_a_target_or_the_one_after_the_armed() {
        with_game(|g| {
            let (aimed, unpowered, free) =
                (Some((true, false, true)), Some((false, false, false)), Some((true, false, false)));
            let control = g.weapons(&[aimed, unpowered, free, aimed]);
            arm_next();
            assert_eq!(keys_down(), [weapon_key(2)]);
            arm_next();
            assert_eq!(keys_down(), [weapon_key(3)], "the next after the armed one");
            g.aim(control, 2);
            g.aim(control, 3);
            arm_next();
            assert_eq!(keys_down(), [weapon_key(0)], "all hold a target");
        });
    }

    #[test]
    fn the_next_crew_member_is_the_next_living_one_by_hotkey_wrapping() {
        with_game(|g| {
            let crew = [
                g.crew("Ann", "human", PLAYER_SHIP_ID, false),
                g.crew("Bo", "human", PLAYER_SHIP_ID, true),
                g.crew("Cy", "human", PLAYER_SHIP_ID, false),
            ];
            g.crew_boxes(&crew);
            g.select_crew(&[crew[0]]);
            select_next_crew();
            assert_eq!(keys_down(), [KEY_F1 + 2], "past the dead");
            g.select_crew(&[crew[2]]);
            select_next_crew();
            assert_eq!(keys_down(), [KEY_F1], "round to the first");
        });
    }

    /// Opens the tabbed screen at `off` in the GUI with `tabs` tabs; returns it.
    fn open_tabbed(g: &mut Game, off: usize, tabs: usize) -> Obj {
        let screens = g.gui.at(off);
        screens.set(FOCUS_OPEN, 1u8);
        let buttons: Vec<_> = (0..tabs).map(|_| Some(g.arena.alloc(size_of::<usize>()))).collect();
        g.arena.ptr_vector(screens, TABBED_BUTTONS, &buttons);
        screens
    }

    #[test]
    fn the_store_tabs_step_through_the_buy_pages() {
        with_game(|g| {
            let screens = open_tabbed(g, layout().gui_store_screens, 2);
            let store = g.arena.alloc(STORE_SHOW_PAGE2 + 1);
            store.set(STORE_SECTION_COUNT, (STORE_PAGE_SECTIONS + 1) as i32);
            g.arena.ptr_vector(screens, TABBED_WINDOWS, &[Some(store)]);
            let (buy, sell) = (STORE_BUY_TAB as u32, STORE_SELL_TAB as u32);
            let set_tab = |tab| Call::SetTab(screens.addr(), tab);
            let page = |p| [Call::KeyDown(KEY_STORE_FIRST_PAGE + p), Call::KeyUp(KEY_STORE_FIRST_PAGE + p)];
            let step = |tab: u32, page2: bool, dir| {
                screens.set(TABBED_CURRENT, tab);
                store.set(STORE_SHOW_PAGE2, page2);
                tab_step(dir);
                calls()
            };
            assert_eq!(step(buy, false, 1), page(1), "page 1 to page 2");
            assert_eq!(step(buy, true, 1), [set_tab(sell)], "page 2 to sell");
            assert_eq!(step(sell, true, 1), [&[set_tab(buy)][..], &page(0)].concat(), "sell wraps to page 1");
            assert_eq!(step(sell, false, -1), [&[set_tab(buy)][..], &page(1)].concat(), "sell back to page 2");
            assert_eq!(step(buy, false, -1), [set_tab(sell)], "page 1 wraps back to sell");
            store.set(STORE_SECTION_COUNT, STORE_PAGE_SECTIONS as i32);
            assert_eq!(step(buy, false, 1), [set_tab(sell)], "a single page");
        });
    }

    #[test]
    fn the_ship_screens_step_their_tabs_wrapping() {
        with_game(|g| {
            let screens = open_tabbed(g, layout().gui_ship_screens, 3);
            tab_step(-1);
            assert_eq!(calls(), [Call::SetTab(screens.addr(), 2)]);
        });
    }
}
