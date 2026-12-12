//! Normalized keyboard shortcut chord parsing, matching, and display formatting.

use dioxus::prelude::ModifiersInteraction;
use serde::{Deserialize, Serialize};

/// Canonical normalized keyboard shortcut chord.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct KeyChord {
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: String,
}

impl KeyChord {
    pub fn new(primary: bool, shift: bool, alt: bool, key: &str) -> Self {
        Self {
            primary,
            shift,
            alt,
            key: normalize_key_name(key),
        }
    }

    pub(crate) fn primary(key: &str, shift: bool) -> Self {
        Self::new(true, shift, false, key)
    }

    /// Returns a canonically normalized copy of this chord (lowercased/trimmed trigger key).
    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.key = normalize_key_name(&self.key);
        self
    }

    /// Returns true when the chord has a modifier and a valid non-reserved trigger key.
    pub fn is_valid(&self) -> bool {
        let key = normalize_key_name(&self.key);
        if !(self.primary || self.alt) || key.is_empty() {
            return false;
        }
        !matches!(
            key.as_str(),
            "shift"
                | "control"
                | "meta"
                | "alt"
                | "tab"
                | "escape"
                | "capslock"
                | "unidentified"
                | "dead"
        )
    }

    /// Formats a dense human-readable shortcut label for badges and settings tables.
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.primary {
            parts.push("Ctrl/⌘");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        let key_display = match self.key.as_str() {
            " " => "Space".to_owned(),
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphabetic() => k.to_ascii_uppercase(),
            other => other.to_owned(),
        };
        if parts.is_empty() {
            key_display
        } else {
            format!("{} {key_display}", parts.join(" "))
        }
    }

    /// Matches a browser `KeyboardEvent`, normalizing shifted digits and punctuation via `code()`.
    pub fn is_match(&self, event: &web_sys::KeyboardEvent) -> bool {
        if !self.is_valid() {
            return false;
        }
        let has_primary = event.ctrl_key() != event.meta_key();
        if has_primary != self.primary
            || event.shift_key() != self.shift
            || event.alt_key() != self.alt
        {
            return false;
        }
        normalize_from_code_and_key(&event.code(), &event.key()) == self.key
    }

    /// Captures a `KeyChord` from a Dioxus `KeyboardEvent` without requiring `web-sys` in callers.
    pub fn from_dioxus_event(event: &dioxus::events::KeyboardEvent) -> Option<Self> {
        let mods = event.modifiers();
        let primary = mods.ctrl() != mods.meta();
        let shift = mods.shift();
        let alt = mods.alt();
        let code_str = event.code().to_string();
        let key_str = event.key().to_string();
        let key = normalize_from_code_and_key(&code_str, &key_str);
        let chord = Self {
            primary,
            shift,
            alt,
            key,
        };
        chord.is_valid().then_some(chord)
    }
}

pub(crate) fn normalize_from_code_and_key(code: &str, key: &str) -> String {
    match code {
        "Digit0" => "0".into(),
        "Digit1" => "1".into(),
        "Digit2" => "2".into(),
        "Digit3" => "3".into(),
        "Digit4" => "4".into(),
        "Digit5" => "5".into(),
        "Digit6" => "6".into(),
        "Digit7" => "7".into(),
        "Digit8" => "8".into(),
        "Digit9" => "9".into(),
        "Backquote" => "`".into(),
        "Period" => ".".into(),
        "Comma" => ",".into(),
        "Slash" => "/".into(),
        "Backslash" => "\\".into(),
        "BracketLeft" => "[".into(),
        "BracketRight" => "]".into(),
        "Minus" => "-".into(),
        "Equal" => "=".into(),
        "Space" => " ".into(),
        other if other.starts_with("Key") && other.len() == 4 => other[3..].to_ascii_lowercase(),
        _ => normalize_key_name(key),
    }
}

fn normalize_key_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == " " || trimmed.eq_ignore_ascii_case("space") {
        return " ".into();
    }
    trimmed.to_ascii_lowercase()
}
