use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Dark,
    Light,
    System,
}
impl Mode {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }
}

pub(super) const COLORS: [(&str, &str); 7] = [
    ("--canvas", "editor.background"),
    ("--text", "editor.foreground"),
    ("--panel", "sideBar.background"),
    ("--raised", "input.background"),
    ("--border", "panel.border"),
    ("--accent", "button.background"),
    ("--muted", "descriptionForeground"),
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Appearance {
    pub mode: Mode,
    pub colors: BTreeMap<String, String>,
}

impl Appearance {
    pub(super) fn from_file(text: &str) -> Result<Self, &'static str> {
        if text.len() > 131_072 {
            return Err("Choose a theme up to 128 KiB.");
        }
        let mut theme = Self::default();
        if let Some(body) = text
            .trim()
            .strip_prefix(":root")
            .and_then(|v| v.trim().strip_prefix('{'))
            .and_then(|v| v.trim().strip_suffix('}'))
        {
            for declaration in body.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                let (name, color) = declaration
                    .split_once(':')
                    .ok_or("Use a CSS :root block with hexadecimal palette colors.")?;
                theme.insert(name.trim(), color.trim())?;
            }
        } else {
            let v: serde_json::Value = serde_json::from_str(text)
                .map_err(|_| "Choose a VS Code color-theme JSON file or a CSS :root palette.")?;
            if v["type"] == "light" {
                theme.mode = Mode::Light;
            }
            let entries = v["colors"]
                .as_object()
                .ok_or("Theme JSON needs a colors object.")?;
            for (css, key) in COLORS {
                if let Some(value) = entries.get(key) {
                    theme.insert(
                        css,
                        value
                            .as_str()
                            .ok_or("Colors must use hexadecimal notation.")?,
                    )?;
                }
            }
        }
        if theme.colors.is_empty() {
            return Err("The theme contains no supported workbench colors.");
        }
        Ok(theme)
    }

    fn insert(&mut self, name: &str, color: &str) -> Result<(), &'static str> {
        if !COLORS.iter().any(|(key, _)| *key == name) {
            return Err("Unknown palette variable.");
        }
        let valid = color.strip_prefix('#').is_some_and(|h| {
            matches!(h.len(), 3 | 4 | 6 | 8) && h.bytes().all(|b| b.is_ascii_hexdigit())
        });
        if !valid {
            return Err("Colors must use hexadecimal notation.");
        }
        self.colors.insert(name.into(), color.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_only_workbench_colors() {
        let theme=Appearance::from_file(r##"{"type":"light","colors":{"editor.background":"#f9f9f9","menu.background":"#123"}}"##).unwrap();
        assert_eq!(theme.mode, Mode::Light);
        assert_eq!(theme.colors.len(), 1);
        assert!(Appearance::from_file(":root { --text: url(https://example.org/color) }").is_err());
        assert!(Appearance::from_file(":root { --accent: #ab3344; }").is_ok());
    }
}
