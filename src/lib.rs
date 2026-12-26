//! ftlhelm: a gamepad layer for the Linux build of FTL, preloaded into the game process
//! natively or under box64.
//!
//! The game's SIL engine polls joysticks every frame, but nothing in the game reads them.
//! The library resolves the joystick API and the game's entry points from the executable's
//! symbol table, hooks the game loop, and drives the game through its own mouse and key
//! handlers. The game binary on disk is never changed.
//!
//! Modules: `sys` resolves symbols, patches code and reports crashes; `game` reads and drives
//! the game's objects; `config` reads the layout and its settings. These three are layers, each
//! reaching only those before it, as `layers` checks. `input` reads the pad and touch, resolves
//! bindings, moves the cursor and acts for the player; `ui` draws over the game and lays out its
//! HUD; `debug` serves the FIFO test channel; `app` holds the layer, places the hooks and runs the
//! per-frame entry. These four reach any module and add their methods to the layer.
//!
//! State lives in one `Layer`, borrowed by one hook at a time. What the game reaches while
//! a hook holds it (hit-tested buttons, the Shift count, the CApp pointer) lives apart, so
//! no two borrows overlap. Every hook runs on the game's main thread, so both are
//! thread-local there, never dropped, as the game may run hooks while it exits. Load runs
//! before the game's main and keeps what it finds process-wide; the first hook sets up the
//! layer from it on its own thread. Only the sound recovery, on the playback thread, and the
//! crash report, in a signal handler, keep state process-wide besides.
//!
//! Positions are in the game's logical screen and pass through its transform into window
//! pixels for the mouse handlers. Key codes are SDL1 keysyms. Modes (aiming, crew
//! selection, open screens) are read from the game each frame, never tracked.

#![cfg_attr(test, allow(dead_code))]

mod app;
mod config;
mod debug;
mod game;
mod input;
#[cfg(test)]
mod layers;
mod sys;
mod ui;

/// Runs at load, before the game's main.
#[cfg(not(test))]
#[used]
#[unsafe(link_section = ".init_array")]
static INIT: extern "C" fn() = app::init::init;
