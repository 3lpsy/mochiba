//! Single command row with live shortcut recorder and conflict-checked per-row reset.

use dioxus::prelude::*;
use gatehouse_wire::ActorId;
use mochiba_webui_command_palette::{
    CommandId, CommandRegistry, CommandSpec, KeyChord, Keybindings,
};

fn handle_recorder_keydown(
    event: &KeyboardEvent,
    actor: ActorId,
    id: CommandId,
    mut keys: Signal<Keybindings>,
    mut recording: Signal<Option<CommandId>>,
    mut conflict: Signal<Option<(CommandId, KeyChord, CommandId)>>,
    mut error: Signal<String>,
) {
    if recording() != Some(id) {
        return;
    }
    if matches!(
        event.key(),
        Key::Control | Key::Shift | Key::Alt | Key::Meta | Key::CapsLock
    ) {
        return;
    }
    event.prevent_default();
    event.stop_propagation();
    match event.key() {
        Key::Escape => {
            recording.set(None);
            error.set(String::new());
            return;
        }
        Key::Backspace | Key::Delete if event.modifiers().is_empty() => {
            let mut next = keys();
            let _ = next.set_binding(id, None);
            next.save(actor);
            keys.set(next);
            recording.set(None);
            conflict.set(None);
            error.set(String::new());
            return;
        }
        _ => {}
    }
    let Some(chord) = KeyChord::from_dioxus_event(event) else {
        error.set("Use Ctrl/⌘ or Alt with a key.".into());
        return;
    };
    error.set(String::new());
    let mut next = keys();
    if let Some(other) = next.find_conflict(id, &chord) {
        recording.set(None);
        conflict.set(Some((id, chord, other)));
        return;
    }
    if let Err(err) = next.set_binding(id, Some(chord)) {
        error.set(err);
    } else {
        next.save(actor);
        keys.set(next);
        recording.set(None);
    }
}

#[component]
pub(crate) fn KeybindingRow(
    actor: ActorId,
    spec: CommandSpec,
    mut keys: Signal<Keybindings>,
    mut recording: Signal<Option<CommandId>>,
    mut conflict: Signal<Option<(CommandId, KeyChord, CommandId)>>,
    mut error: Signal<String>,
) -> Element {
    let id = spec.id;
    let snapshot = keys();
    let is_rec = recording() == Some(id);
    let is_custom = snapshot.is_custom(id);
    let bound_label = snapshot
        .chord(id)
        .map_or_else(|| "Unbound".to_owned(), KeyChord::label);

    rsx! {
        div { class: "keybinding-row", role: "listitem",
            div { class: "keybinding-meta",
                span { class: "keybinding-label", "{spec.label}" }
                if !spec.is_terminal_safe {
                    span { class: "keybinding-note", "Inactive on Ctrl in terminal" }
                }
            }
            div { class: "keybinding-controls",
                button {
                    r#type: "button",
                    class: if is_rec { "keybinding-recorder is-recording" } else { "keybinding-recorder" },
                    "data-keybinding-recorder": if is_rec { "active" } else { "idle" },
                    aria_label: "Shortcut for {spec.label}: {bound_label}",
                    onclick: move |_| {
                        conflict.set(None);
                        error.set(String::new());
                        recording.set(if is_rec { None } else { Some(id) });
                    },
                    onkeydown: move |event: KeyboardEvent| {
                        handle_recorder_keydown(&event, actor, id, keys, recording, conflict, error);
                    },
                    if is_rec { "Press shortcut…" } else { "{bound_label}" }
                }
                if is_custom {
                    button {
                        r#type: "button",
                        class: "keybinding-reset",
                        onclick: move |_| {
                            let mut next = keys();
                            if let Some(default) = CommandRegistry::find(id).default_chord
                                && let Some(other) = next.find_conflict(id, &default)
                            {
                                recording.set(None);
                                error.set(String::new());
                                conflict.set(Some((id, default, other)));
                                return;
                            }
                            next.reset_command(id);
                            next.save(actor);
                            keys.set(next);
                            conflict.set(None);
                            error.set(String::new());
                        },
                        "Reset"
                    }
                }
            }
        }
    }
}
