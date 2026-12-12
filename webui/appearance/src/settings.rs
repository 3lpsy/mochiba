use crate::{
    browser,
    theme::{Appearance, Mode},
};
use dioxus::prelude::*;

#[component]
pub fn AppearanceSettings() -> Element {
    let mut theme = use_signal(browser::load);
    let mut notice = use_signal(String::new);
    use_effect(move || browser::save(&theme.read()));
    let imported = !theme.read().colors.is_empty();
    rsx! {
        style { {include_str!("style.css")} }
        section { class: "appearance-settings", aria_labelledby: "appearance-title",
            h2 { id: "appearance-title", "Appearance" }
            p { class: "appearance-intro", "These settings apply to this browser." }
            fieldset { class: "scheme-picker",
                legend { "Color scheme" }
                div { class: "scheme-options",
                    for (mode, label) in [(Mode::Dark, "Dark"), (Mode::Light, "Light"), (Mode::System, "System")] {
                        label { class: "scheme-option", key: "{mode.key()}",
                            span { class: "scheme-preview", aria_hidden: "true",
                                if mode != Mode::Dark { MiniWorkbench { dark: false, split: false } }
                                if mode != Mode::Light { MiniWorkbench { dark: true, split: mode == Mode::System } }
                            }
                            span { class: "scheme-caption",
                                input {
                                    r#type: "radio", name: "color-scheme", value: mode.key(),
                                    checked: theme.read().mode == mode,
                                    onchange: move |_| theme.write().mode = mode,
                                }
                                "{label}"
                            }
                        }
                    }
                }
            }
            section { class: "theme-palette", aria_labelledby: "theme-palette-title",
                h3 { id: "theme-palette-title", "Theme colors" }
                p { class: "palette-status", if imported { "Imported palette" } else { "Built-in palette" } }
                ul { class: "palette-swatches",
                    for (color, label) in [
                        ("canvas", "Canvas"), ("panel", "Panel"), ("raised", "Input"),
                        ("border", "Border"), ("text", "Text"), ("muted", "Muted"), ("accent", "Accent")
                    ] {
                        li { key: "{color}", span { class: "swatch {color}", aria_hidden: "true" } "{label}" }
                    }
                }
                div { class: "theme-import",
                    div {
                        h4 { "Custom theme" }
                        p { id: "theme-format", "VS Code theme JSON or a CSS palette, up to 128 KiB." }
                    }
                    div { class: "theme-actions",
                        label { class: "theme-upload",
                            input {
                                r#type: "file", aria_label: "Import theme", aria_describedby: "theme-format",
                                accept: ".json,.css,application/json,text/css",
                                onchange: move |event| {
                                    let Some(file) = event.files().into_iter().next() else { return };
                                    if file.size() > 131_072 {
                                        notice.set("Choose a theme up to 128 KiB.".into());
                                        return;
                                    }
                                    spawn(async move {
                                        match file.read_string().await.ok().map(|text| Appearance::from_file(&text)) {
                                            Some(Ok(import)) => {
                                                theme.set(import);
                                                notice.set("Theme applied.".into());
                                            }
                                            Some(Err(message)) => notice.set(message.into()),
                                            None => notice.set("Could not read the theme file.".into()),
                                        }
                                    });
                                },
                            }
                            svg { view_box: "0 0 24 24", width: "16", height: "16", fill: "none",
                                stroke: "currentColor", stroke_width: "1.6", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
                                path { d: "M12 15V3m-4 4 4-4 4 4M4 15v4a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-4" }
                            }
                            "Import theme"
                        }
                        if imported {
                            button {
                                r#type: "button", onclick: move |_| {
                                    theme.write().colors.clear();
                                    notice.set("Default colors restored.".into());
                                }, "Reset imported colors"
                            }
                        }
                    }
                }
                if !notice().is_empty() { p { role: "status", "{notice}" } }
            }
        }
    }
}

#[component]
fn MiniWorkbench(dark: bool, split: bool) -> Element {
    rsx! {
        span { class: "mini-workbench", "data-dark": dark.to_string(), "data-split": split.to_string(),
            span { class: "mini-bar" }
            span { class: "mini-sidebar", i {} i {} i {} }
            span { class: "mini-thread",
                span { class: "mini-question" }
                span { class: "mini-answer", i {} i {} }
                span { class: "mini-compose" }
            }
        }
    }
}
