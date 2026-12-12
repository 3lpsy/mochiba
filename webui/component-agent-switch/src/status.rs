use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::SessionId;

#[component]
pub fn Transition(
    client: Client,
    session: SessionId,
    phase: Option<String>,
    failure: Option<String>,
) -> Element {
    let updates = use_context::<super::state::ConversationUpdates>();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    rsx! {
        if let Some(phase)=phase{
            div{class:"agent-transition",role:"status",
                if phase=="recovery_required"{
                    p{"Agent switch needs recovery. Your draft is kept."}
                    button{disabled:busy(),onclick:move |_|{if busy(){return;}busy.set(true);error.set(String::new());let api=client.clone();spawn(async move{match api.recover_switch(session).await{Ok(value)=>updates.accept(value),Err(failure)=>error.set(failure.to_string())}busy.set(false);});},if busy(){"Recovering…"}else{"Retry recovery"}}
                }else{"Switching agents… Your workspace and draft are kept."}
            }
        }
        if let Some(failure)=failure{p{class:"agent-transition error",role:"alert","{failure}"}}
        if !error().is_empty(){p{class:"agent-transition error",role:"alert","{error}"}}
    }
}
