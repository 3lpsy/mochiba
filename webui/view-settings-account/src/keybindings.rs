//! Configurable keyboard shortcuts table with live key recording and conflict resolution.

use dioxus::prelude::*;
use gatehouse_wire::ActorId;
use mochiba_webui_command_palette::{
    CommandCategory, CommandId, CommandRegistry, KeyChord, Keybindings,
};

use crate::keybindings_row::KeybindingRow;

#[component]
pub fn KeybindingsSettings(actor: ActorId) -> Element {
    let mut keys = try_use_context::<Signal<Keybindings>>()
        .unwrap_or_else(|| use_signal(move || Keybindings::load(actor)));
    let mut filter = use_signal(String::new);
    let mut recording = use_signal(|| None::<CommandId>);
    let mut conflict = use_signal(|| None::<(CommandId, KeyChord, CommandId)>);
    let mut error = use_signal(String::new);

    let query = filter().trim().to_ascii_lowercase();
    let snapshot = keys();
    let existing_conflicts = snapshot.conflicts();
    let has_custom = CommandRegistry::all()
        .iter()
        .any(|spec| snapshot.is_custom(spec.id));

    rsx! {
        section { class: "keybindings-settings", aria_label: "Keybindings",
            div { class: "keybindings-header",
                div {
                    h2 { "Keybindings" }
                    p { class: "muted", "Click a shortcut to record a new chord. Press Escape to cancel or Backspace to unbind." }
                }
                button {
                    r#type: "button",
                    disabled: !has_custom,
                    onclick: move |_| {
                        let mut next = keys();
                        next.reset_defaults();
                        next.save(actor);
                        keys.set(next);
                        recording.set(None);
                        conflict.set(None);
                        error.set(String::new());
                    },
                    "Reset all to defaults"
                }
            }
            div { class: "keybindings-search",
                input {
                    r#type: "search",
                    placeholder: "Filter commands or shortcuts",
                    aria_label: "Filter keybindings",
                    value: filter(),
                    oninput: move |event| filter.set(event.value()),
                }
            }
            if !error().is_empty() {
                p { class: "error", role: "alert", "{error}" }
            }
            if !existing_conflicts.is_empty() {
                div { class: "keybindings-conflict", role: "alert",
                    for (first_id, second_id, dup_chord) in existing_conflicts {
                        span {
                            strong { "{dup_chord.label()}" }
                            " is bound to both \"{CommandRegistry::find(first_id).label}\" and \"{CommandRegistry::find(second_id).label}\"."
                        }
                    }
                }
            }
            if let Some((target_id, chord, other_id)) = conflict() {
                {
                    let target_label = CommandRegistry::find(target_id).label;
                    let other_label = CommandRegistry::find(other_id).label;
                    let chord_label = chord.label();
                    rsx! {
                        div { class: "keybindings-conflict", role: "alert",
                            span {
                                strong { "{chord_label}" }
                                " is already bound to \"{other_label}\". Replace it for \"{target_label}\"?"
                            }
                            div { class: "keybindings-conflict-actions",
                                button {
                                    r#type: "button",
                                    class: "primary",
                                    onclick: move |_| {
                                        let mut next = keys();
                                        match next.assign_replacing_conflicts(target_id, chord.clone()) {
                                            Ok(_) => {
                                                next.save(actor);
                                                keys.set(next);
                                                conflict.set(None);
                                                error.set(String::new());
                                            }
                                            Err(err) => error.set(err),
                                        }
                                    },
                                    "Replace existing"
                                }
                                button {
                                    r#type: "button",
                                    onclick: move |_| conflict.set(None),
                                    "Cancel"
                                }
                            }
                        }
                    }
                }
            }
            for category in CommandCategory::ALL {
                {
                    let rows: Vec<_> = CommandRegistry::all()
                        .into_iter()
                        .filter(|spec| spec.category == category)
                        .filter(|spec| {
                            if query.is_empty() {
                                return true;
                            }
                            let label_hit = spec.label.to_ascii_lowercase().contains(&query);
                            let kw_hit = spec
                                .keywords
                                .iter()
                                .any(|kw| kw.to_ascii_lowercase().contains(&query));
                            let chord_hit = snapshot
                                .chord(spec.id)
                                .is_some_and(|c| c.label().to_ascii_lowercase().contains(&query));
                            label_hit || kw_hit || chord_hit
                        })
                        .collect();
                    rsx! {
                        if !rows.is_empty() {
                            div { class: "keybindings-group", key: "{category.label()}",
                                h3 { "{category.label()}" }
                                div { class: "keybindings-table", role: "list",
                                    for spec in rows {
                                        KeybindingRow {
                                            key: "{spec.label}",
                                            actor,
                                            spec,
                                            keys,
                                            recording,
                                            conflict,
                                            error,
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
