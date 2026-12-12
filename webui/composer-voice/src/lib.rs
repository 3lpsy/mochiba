#![allow(non_snake_case)]

mod audio;
mod capture;
mod control;
mod conversation;
mod dialog;
mod voices;

pub use control::{STYLE, VoiceControl};
pub use conversation::{VoiceConversationBar, VoiceConversationTrigger, VoiceSubmitRequest};
