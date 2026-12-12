#![allow(non_snake_case)]
mod dialog;
mod state;
mod targets;
pub use dialog::SwitchAgent;
pub use state::use_conversation;
mod status;
pub use status::Transition;

pub const STYLE: &str = include_str!("switch.css");
