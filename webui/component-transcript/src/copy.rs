use dioxus::prelude::*;
use mochiba_webui_component_icons::{Glyph, Icon};
use wasm_bindgen_futures::JsFuture;

#[derive(Clone, Copy, PartialEq)]
enum CopyState {
    Ready,
    Writing,
    Copied,
    Failed,
}

#[component]
pub(crate) fn CopyReply(text: String) -> Element {
    let mut state = use_signal(|| CopyState::Ready);
    rsx! {
        div {class:"reply-copy",
            button {class:"copy-reply",r#type:"button",title:"Copy reply as Markdown",aria_label:"Copy reply",
                onclick:move |_| {
                    if state() == CopyState::Writing {return;}
                    let Some(clipboard) = web_sys::window().map(|w| w.navigator().clipboard())
                        .filter(|clipboard| !clipboard.is_undefined() && !clipboard.is_null())
                    else {state.set(CopyState::Failed);return};
                    state.set(CopyState::Writing);
                    let write = clipboard.write_text(&text);
                    spawn(async move {
                        state.set(if JsFuture::from(write).await.is_ok() {CopyState::Copied} else {CopyState::Failed});
                    });
                },
                onblur:move |_| {if state() == CopyState::Copied {state.set(CopyState::Ready);}},
                Icon{kind:if state()==CopyState::Copied{Glyph::Check}else{Glyph::Copy}}
                span {aria_hidden:true,if state()==CopyState::Copied{"Copied"}else{"Copy"}}
            }
            span {role:"status",class:if state()==CopyState::Failed{"copy-error"}else{"visually-hidden"},
                match state() {
                    CopyState::Copied => "Reply copied.",
                    CopyState::Failed => "Could not copy. Select the reply to copy it.",
                    CopyState::Ready | CopyState::Writing => "",
                }
            }
        }
    }
}
