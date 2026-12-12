use dioxus::prelude::*;
use gatehouse_webui_api::{Client, DelegatedRun};
use gatehouse_wire::{RequestId, SessionId};
#[component]
pub(super) fn Compare(client: Client, run: DelegatedRun) -> Element {
    let mut open = use_signal(|| false);
    rsx! {button{r#type:"button",aria_expanded:open(),onclick:move |_|open.toggle(),"Compare answers"}
        if open(){div{class:"answer-comparison",for child in run.children{section{key:"{child.session_id}",h3{"{child.target.agent.as_ref().and_then(|a|a.model.as_deref()).unwrap_or(child.target.label())}"}Answer{client:client.clone(),source:run.source,run:run.id,child:child.session_id}}}}}
    }
}
#[component]
fn Answer(client: Client, source: SessionId, run: RequestId, child: SessionId) -> Element {
    let mut after = use_signal(|| 0u64);
    let mut page = use_resource(move || {
        let api = client.clone();
        let cursor = after();
        async move { api.child_output(source, run, child, cursor).await }
    });
    let read = page.read();
    match read.as_ref() {
        None => rsx! {p{role:"status","Loading answer…"}},
        Some(Err(e)) => {
            rsx! {p{role:"status","Answer unavailable. {e}"}button{onclick:move |_|page.restart(),"Retry"}}
        }
        Some(Ok(value)) => {
            let next = value.next;
            rsx! {if value.text.is_empty(){p{"No answer text on this page."}}else{pre{class:"prose","{value.text}"}}if let Some(next)=next{button{onclick:move |_|after.set(next),"Next page"}}button{onclick:move |_|{after.set(0);page.restart();},"Refresh answer"}}
        }
    }
}
