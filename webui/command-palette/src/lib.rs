//! Command palette, typed command registry, focus-aware keybinding table, and global shortcut listener.
#![allow(non_snake_case)]

mod chord;
mod component;
mod dialog;
mod focus;
mod registry;
mod shortcuts;
mod specs;
#[cfg(test)]
mod tests;

pub use chord::KeyChord;
pub use component::CommandPalette;
pub use focus::FocusContext;
pub use registry::{Action, CommandCategory, CommandId, CommandRegistry, CommandSpec};
pub use shortcuts::Keybindings;
