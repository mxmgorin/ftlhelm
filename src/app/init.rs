//! Load-time setup: resolves the game from its executable, places the hooks and the engine
//! patches, and reads the layout.

use std::path::Path;

use super::hooks;
use super::layer::with_layer;
use crate::config::layout::DEFAULT_LAYOUT;
use crate::config::settings::layout_path;
use crate::game::api::{self, Api, SYMBOLS, api};
use crate::game::offsets::{build_by_id, install_layout};
use crate::game::patches::{accept_buttons_only_pads, redirect_step_cap};
use crate::game::sound;
use crate::sys::crash;
use crate::sys::elf::Exe;
use crate::sys::patch::mapped_executable;
use crate::sys::util::{line_buffer_stdout, log, now_s, open_log_file};

const DEBUG_ENV: &str = "FTLHELM_DEBUG";
const LOG_ENV: &str = "FTLHELM_LOG";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Git revision of the build.
const REV: &str = env!("FTLHELM_REV");

/// Runs at load: resolves the game, places the hooks and reads the files. Stays inactive in
/// a process that is not the game.
pub extern "C" fn init() {
    let debug = std::env::var_os(DEBUG_ENV).is_some();
    let Some(exe) = Exe::open() else {
        log!("cannot open the executable");
        return;
    };
    // One pass over the symbol table for the game's API and the sound recovery.
    let wanted: Vec<&str> = SYMBOLS.iter().chain(sound::SYMBOLS).copied().collect();
    let found = exe.symbols(&wanted);
    let (addrs, sound_addrs) = found.split_at(SYMBOLS.len());
    if addrs.iter().all(|&a| a == 0) {
        // Not the game but a launcher or a tool it runs: stay silent.
        if debug {
            log!("not FTL, inactive");
        }
        return;
    }
    if let Some(path) = std::env::var_os(LOG_ENV) {
        open_log_file(Path::new(&path));
    }
    log!("ftlhelm {VERSION} ({REV})");
    let missing: Vec<_> = SYMBOLS.iter().zip(addrs).filter(|&(_, &a)| a == 0).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        for name in missing {
            log!("symbol missing: {name}");
        }
        log!("unknown build, inactive");
        return;
    }
    let id = exe.build_id().unwrap_or_default();
    let Some(build) = build_by_id(&id) else {
        let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
        log!("build id {hex}: unknown build, inactive");
        return;
    };
    crash::log_panics();
    install_layout(&build.layout);
    // SAFETY: every symbol resolved in this FTL build, in SYMBOLS order.
    api::install(unsafe { Api::from_addresses(addrs) });
    let a = api();
    if !mapped_executable(a.onloop) {
        log!("game not mapped in this process, inactive");
        return;
    }
    line_buffer_stdout();
    // The engine drops joystick events while the X window lacks focus.
    // SAFETY: the engine's joystick switch.
    unsafe { (a.joy_enable_unfocused)(1) };
    let Some(placed) = hooks::place_all(a) else {
        log!("inactive");
        return;
    };
    let step_cap = redirect_step_cap(a.fps_loop);
    let pad_scan = accept_buttons_only_pads(a.scan_joystick);
    let sound_recovery = sound::install(&exe, sound_addrs);
    let mut parts = placed.parts;
    parts.extend([("step cap", step_cap.is_some()), ("pad scan", pad_scan), ("sound recovery", sound_recovery)]);
    let parts: Vec<String> =
        parts.iter().map(|(name, on)| format!("{name} {}", if *on { "on" } else { "off" })).collect();
    log!("active on {}: {}", build.name, parts.join(", "));
    with_layer(|l| {
        l.debug = debug;
        l.touch.hooked = placed.touch;
        l.actions.step_cap = step_cap;
        // SAFETY: the float redirect_step_cap placed, holding the game's cap.
        l.actions.step_cap_normal = step_cap.map_or(0.0, |c| unsafe { (c as *const f32).read() });
        l.files.path = layout_path();
        l.load_layout(DEFAULT_LAYOUT, "built-in default");
        l.poll_files(now_s());
        l.pad.load_sdl_map();
        l.cmd = crate::debug::commands::Commands::open();
    });
}
