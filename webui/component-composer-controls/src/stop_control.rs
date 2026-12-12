use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, HarnessCommand, SessionId};
use mochiba_webui_component_icons::{Glyph, Icon};
use wasm_bindgen::JsCast;

#[component]
pub fn StopControl(
    client: Client,
    actor: ActorId,
    session: SessionId,
    state: crate::session_controls::Controls,
) -> Element {
    let mut confirming = use_signal(|| false);
    let dialog_id = format!("stop-confirm-{session}");
    rsx! {
        button { class:"stop-control", disabled:!(state.is_loaded)() || !(state.is_active)() || !(state.is_interrupt_allowed)() || state.pending.read().is_some(),
            title:if (state.is_active)(){"Stop the current response"}else{"No response is running"},
            aria_label:"Stop",onclick:move |_|confirming.set(true),Icon{kind:Glyph::Stop} span{class:"action-label","Stop"}
        }
        if confirming(){dialog {id:dialog_id.clone(),class:"stop-confirm",aria_label:"Stop this response?",
            onmounted:move |_|{if let Some(dialog)=web_sys::window().and_then(|window|window.document()).and_then(|document|document.get_element_by_id(&dialog_id)).and_then(|element|element.dyn_into::<web_sys::HtmlDialogElement>().ok()){let _=dialog.show_modal();}},
            oncancel:move |_|confirming.set(false),
            h3{"Stop this response?"}
            p{"The agent will stop its current work. Your conversation and draft stay available."}
            div{class:"dialog-actions",
                button{autofocus:true,onclick:move |_|confirming.set(false),"Keep working"}
                button{class:"danger",disabled:!(state.is_active)(),onclick:move |_|{confirming.set(false);crate::session_controls::send(client.clone(),actor,session,HarnessCommand::Interrupt,state);},"Stop response"}
            }
        }}
    }
}
