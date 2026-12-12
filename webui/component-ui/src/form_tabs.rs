use dioxus::prelude::*;

/// Keyboard-navigable horizontal tab bar shared by multi-section forms.
#[component]
pub fn FormTabs(
    id: &'static str,
    label: &'static str,
    tabs: Vec<(String, String)>,
    selected: String,
    #[props(default = false)] disabled: bool,
    onchange: EventHandler<String>,
) -> Element {
    let keyboard_tabs = tabs.clone();
    let keyboard_selected = selected.clone();
    rsx! {
        div {
            class: "full profile-tabs",
            role: "tablist",
            aria_label: label,
            onkeydown: move |event: KeyboardEvent| {
                if disabled || keyboard_tabs.is_empty() {
                    return;
                }
                let index = keyboard_tabs
                    .iter()
                    .position(|(value, _)| *value == keyboard_selected)
                    .unwrap_or(0);
                let next = match event.key() {
                    Key::ArrowRight => Some((index + 1) % keyboard_tabs.len()),
                    Key::ArrowLeft => Some((index + keyboard_tabs.len() - 1) % keyboard_tabs.len()),
                    Key::Home => Some(0),
                    Key::End => Some(keyboard_tabs.len() - 1),
                    _ => None,
                };
                if let Some(next) = next {
                    event.prevent_default();
                    onchange.call(keyboard_tabs[next].0.clone());
                    let element =
                        serde_json::to_string(&format!("{id}-tab-{next}")).unwrap_or_default();
                    document::eval(&format!("document.getElementById({element})?.focus()"));
                }
            },
            for (index, (value, label)) in tabs.into_iter().enumerate() {
                button {
                    r#type: "button",
                    id: "{id}-tab-{index}",
                    role: "tab",
                    tabindex: if selected == value { 0 } else { -1 },
                    aria_selected: selected == value,
                    class: if selected == value { "active" } else { "" },
                    disabled,
                    onclick: move |_| onchange.call(value.clone()),
                    "{label}"
                }
            }
        }
    }
}
