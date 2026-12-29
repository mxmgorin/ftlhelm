#![deny(unsafe_code)]

pub mod badge;
mod brand;
// Renderer adapter: calls the game directly.
#[allow(unsafe_code)]
pub mod draw;
mod glyph;
pub mod help;
pub mod hud;
pub mod ipad_art;
pub mod keyboard;
pub mod overlay;
mod plates;
// Callbacks of the engine's shader generator: calls the game directly.
#[allow(unsafe_code)]
pub mod shrink;
pub mod text;
pub mod wheel;
pub mod zoom;
