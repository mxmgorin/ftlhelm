//! FTL's iPad art for two sets of images the PC game shares with it, larger and drawn for
//! touch: the map's beacon icons and the crew station buttons, each set on its own switch.
//!
//! A hook on ResourceControl::GetImageId hands the game the iPad twin of an image while its
//! set is on; the layer's own lookups bypass it. The game builds both sets once at start, so
//! the layer rebuilds them when a switch changes: the star map's beacon primitives, centred
//! for the image's size, and the two station buttons, whose backgrounds the crew control then
//! draws anew.

use std::cell::Cell;
use std::ffi::CStr;

use crate::app::layer::Layer;
use crate::game::api::Rect;
use crate::game::mem::Obj;
use crate::game::offsets::*;
use crate::game::resources::{self, init_button, replace_image_primitive};
use crate::game::state;
use crate::game::string::GameString;
use crate::sys::util::log;

/// Where the iPad twins sit, before the PC image's path.
const IPAD_DIR: &str = "ipad/";
/// The beacon icons: each image and the StarMap primitive the game builds from it.
const BEACONS: [(&str, usize); 4] = [
    ("map/map_icon_diamond_yellow.png", STARMAP_UNEXPLORED),
    ("map/map_icon_diamond_blue.png", STARMAP_EXPLORED),
    ("map/map_icon_triangle_red.png", STARMAP_WARNING),
    ("map/map_icon_triangle_yellow.png", STARMAP_YELLOW_WARNING),
];
/// Every station button image, each state's and the background's, starts with this.
const STATION_PREFIX: &str = "statusUI/button_station_";
/// The station buttons: each one's field and image name, which Button::OnInit ends with a
/// state's suffix.
const STATION_BUTTONS: [(usize, &str); 2] =
    [(CREW_SAVE_STATIONS, "statusUI/button_station_assign"), (CREW_RETURN_STATIONS, "statusUI/button_station_return")];
/// The state the game sizes a station button by.
const BUTTON_ON_SUFFIX: &str = "_on.png";

/// A set of images swapped as one.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Set {
    Beacons,
    Stations,
}

thread_local! {
    /// Each set's switch as the hook reads it, in Set order.
    static ON: Cell<[bool; 2]> = const { Cell::new([false; 2]) };
    static HOOKED: Cell<bool> = const { Cell::new(false) };
    /// Set while the layer looks up images of its own.
    static BYPASS: Cell<bool> = const { Cell::new(false) };
}

/// Records whether the GetImageId hook is in; without it nothing is swapped or rebuilt.
pub fn set_hooked(on: bool) {
    HOOKED.set(on);
}

/// Runs `f` with the game's own images: no swap applies to lookups inside it.
pub fn own_lookup<R>(f: impl FnOnce() -> R) -> R {
    BYPASS.set(true);
    let r = f();
    BYPASS.set(false);
    r
}

/// The set image `name` belongs to.
fn set_of(name: &[u8]) -> Option<Set> {
    if BEACONS.iter().any(|(beacon, _)| beacon.as_bytes() == name) {
        Some(Set::Beacons)
    } else {
        name.starts_with(STATION_PREFIX.as_bytes()).then_some(Set::Stations)
    }
}

/// The image the game gets in place of `name`: its iPad twin while its set is on.
pub fn swapped(name: &CStr) -> Option<String> {
    if BYPASS.get() {
        return None;
    }
    let set = set_of(name.to_bytes())?;
    ON.get()[set as usize].then(|| format!("{IPAD_DIR}{}", name.to_string_lossy()))
}

/// The size of image `name` as the game has it, swaps applied; None when it has none.
fn image_size(name: &GameString) -> Option<(i32, i32)> {
    resources::texture(name).map(|t| t.size())
}

/// Builds the star map's beacon primitives again, each centred on its beacon.
fn rebuild_beacons(map: Obj) {
    for (image, field) in BEACONS {
        let name = GameString::new(image);
        let Some((w, h)) = image_size(&name) else {
            continue;
        };
        replace_image_primitive(map, field, &name, -w / 2, -h / 2);
    }
}

/// Initialises the station buttons again, sized by their images as the game sizes them, and
/// has their backgrounds drawn anew.
fn rebuild_station_buttons(crew: Obj) {
    for (field, image) in STATION_BUTTONS {
        let Some((w, h)) = image_size(&GameString::new(&format!("{image}{BUTTON_ON_SUFFIX}"))) else {
            continue;
        };
        init_button(crew.at(field), &GameString::new(image), Rect { x: 0, y: 0, w, h });
    }
    crew.set(CREW_STATIONS_LAST_Y, i32::MIN);
}

/// The sets as the layer last built them: iPad or not, the beacons with the star map they
/// went to; None before it built them.
#[derive(Default)]
pub struct IpadArt {
    beacons: Option<(bool, usize)>,
    stations: Option<bool>,
}

impl Layer {
    /// Swaps each set to the iPad's or back as its switch says, rebuilding what the game
    /// built from it.
    pub fn update_ipad_art(&mut self) {
        if !HOOKED.get() {
            return;
        }
        let (beacons, stations) = (self.cfg.ipad_beacons, self.cfg.ipad_station_buttons);
        ON.set([beacons, stations]);
        if let Some(map) = state::star_map().filter(|m| self.ipad_art.beacons != Some((beacons, m.addr()))) {
            rebuild_beacons(map);
            self.ipad_art.beacons = Some((beacons, map.addr()));
            log!("ipad beacons {}", beacons as i32);
        }
        if let Some(gui) = state::gui().filter(|_| self.ipad_art.stations != Some(stations)) {
            rebuild_station_buttons(gui.at(GUI_CREW_CONTROL));
            self.ipad_art.stations = Some(stations);
            log!("ipad station buttons {}", stations as i32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::settings::Settings;
    use crate::game::fake::{self, Call, with_game};

    #[test]
    fn a_set_swaps_only_while_on_and_never_for_the_layer() {
        with_game(|_| {
            let name = c"map/map_icon_triangle_red.png";
            assert_eq!(swapped(name), None);
            ON.set([true, false]);
            assert_eq!(swapped(name).as_deref(), Some("ipad/map/map_icon_triangle_red.png"));
            assert_eq!(own_lookup(|| swapped(name)), None);
            assert_eq!(swapped(c"map/map_icon_diamond_shadow.png"), None);
            assert_eq!(set_of(b"statusUI/button_station_base.png"), Some(Set::Stations));
            assert_eq!(set_of(b"statusUI/top_hull.png"), None);
        });
    }

    #[test]
    fn a_switch_rebuilds_its_set_once() {
        with_game(|g| {
            let map = g.arena.alloc(STARMAP_YELLOW_WARNING + size_of::<usize>());
            g.gui.set(GUI_STAR_MAP, map.addr());
            set_hooked(true);
            let cfg = Settings { ipad_beacons: true, ipad_station_buttons: true, ..Default::default() };
            let mut l = Layer { cfg, ..Default::default() };
            l.update_ipad_art();
            let (w, h) = fake::TEXTURE_SIZE;
            let calls = fake::calls();
            let built = calls.iter().filter(|c| **c == Call::CreatePrimitive(-w / 2, -h / 2)).count();
            assert_eq!(built, BEACONS.len());
            let crew = g.gui.at(GUI_CREW_CONTROL);
            for (field, _) in STATION_BUTTONS {
                assert!(calls.contains(&Call::ButtonInit(crew.at(field).addr(), w, h)));
            }
            assert_eq!(crew.i32(CREW_STATIONS_LAST_Y), i32::MIN);
            l.update_ipad_art();
            assert!(fake::calls().is_empty());
            l.cfg.ipad_beacons = false;
            l.update_ipad_art();
            let calls = fake::calls();
            assert_eq!(calls.iter().filter(|c| matches!(c, Call::DestroyPrimitive(_))).count(), BEACONS.len());
            assert!(!calls.iter().any(|c| matches!(c, Call::ButtonInit(..))));
        });
    }
}
