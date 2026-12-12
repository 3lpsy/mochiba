//! Topbar command palette trigger and global focus-aware keybinding dispatcher.

use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, SessionSummary};
use gatehouse_wire::ActorId;
use wasm_bindgen::{JsCast, closure::Closure};

use crate::dialog::PaletteDialog;
use crate::focus::FocusContext;
use crate::registry::{Action, CommandId};
use crate::shortcuts::Keybindings;

#[component]
pub fn CommandPalette(
    client: Client,
    actor: ActorId,
    sessions: ReadSignal<Vec<Document<SessionSummary>>>,
    onaction: EventHandler<Action>,
) -> Element {
    let mut open = use_signal(|| false);
    let keys = try_use_context::<Signal<Keybindings>>()
        .unwrap_or_else(|| use_signal(move || Keybindings::load(actor)));

    let _keys = use_hook(move || {
        Rc::new(Listener::new(move |event| {
            if event.repeat() || event.is_composing() || event.default_prevented() || *open.peek() {
                return;
            }
            let context = FocusContext::detect();
            let Some(command) = keys.peek().resolve_event(&event, context) else {
                return;
            };
            event.prevent_default();
            if command == CommandId::OpenPalette {
                open.set(true);
            } else {
                onaction.call(Action::Command(command));
            }
        }))
    });

    let mut dismiss = move || {
        if let Some(dialog) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.get_element_by_id("command-palette"))
            .and_then(|element| {
                wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlDialogElement>(element).ok()
            })
        {
            dialog.close();
        }
        open.set(false);
    };

    rsx! {
        style { {include_str!("palette.css")} }
        button {
            class: "palette-trigger",
            aria_label: "Command palette",
            title: "Search and commands",
            aria_expanded: open(),
            onclick: move |_| open.set(true),
            svg {
                width: "18",
                height: "18",
                view_box: "0 0 24 24",
                fill: "none",
                stroke: "currentColor",
                stroke_width: "1.6",
                "aria-hidden": "true",
                circle { cx: "10", cy: "10", r: "6.5" }
                path { d: "m15 15 5 5" }
            }
        }
        if open() {
            PaletteDialog {
                client,
                sessions,
                keys: keys(),
                onclose: move |()| dismiss(),
                onaction: move |action| {
                    dismiss();
                    onaction.call(action);
                },
            }
        }
    }
}

struct Listener {
    window: Option<web_sys::Window>,
    callback: Closure<dyn FnMut(web_sys::KeyboardEvent)>,
}

impl Listener {
    fn new(f: impl FnMut(web_sys::KeyboardEvent) + 'static) -> Self {
        let callback = Closure::wrap(Box::new(f) as Box<dyn FnMut(web_sys::KeyboardEvent)>);
        let window = web_sys::window().filter(|w| {
            w.add_event_listener_with_callback("keydown", callback.as_ref().unchecked_ref())
                .is_ok()
        });
        Self { window, callback }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(window) = &self.window {
            let _ = window.remove_event_listener_with_callback(
                "keydown",
                self.callback.as_ref().unchecked_ref(),
            );
        }
    }
}
