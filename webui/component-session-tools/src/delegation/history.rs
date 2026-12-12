use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{RequestId, SessionId};

#[component]
pub fn DelegatedTasks(client: Client, session: SessionId) -> Element {
    let mut open = use_signal(|| false);
    rsx! {div{class:"thread-goal",button{r#type:"button",aria_expanded:open(),onclick:move |_|open.toggle(),"Delegated tasks"}if open(){History{client,session}}}}
}
#[component]
fn History(client: Client, session: SessionId) -> Element {
    let mut after = use_signal(|| None::<RequestId>);
    let compare_client = client.clone();
    let mut page = use_resource(move || {
        let api = client.clone();
        let cursor = after();
        async move { api.delegated_runs(session, cursor).await }
    });
    let read = page.read();
    let Some(result) = read.as_ref() else {
        return rsx! {p{role:"status","Loading delegated tasks…"}};
    };
    let tasks = match result {
        Ok(tasks) => tasks,
        Err(e) => return rsx! {p{role:"alert","Could not load delegated tasks. {e}"}},
    };
    rsx! {div{class:"delegated-history",
        if tasks.items.is_empty(){p{"No delegated tasks on this page."}}
        for run in &tasks.items{section{key:"{run.id}",strong{"{run.prompt}"}ul{for child in &run.children{li{key:"{child.session_id}",
            a{href:"/sessions/{child.session_id}","{child.target.agent.as_ref().and_then(|a|a.model.as_deref()).unwrap_or(child.target.label())}"}" · {child.status.label()}"
            if let Some(detail)=&child.detail{p{"{detail}"}}
        }}}if run.children.len()>1{super::compare::Compare{client:compare_client.clone(),run:run.clone()}}}}
        div{class:"toolbar",button{onclick:move |_|page.restart(),"Refresh"}if let Some(next)=tasks.next{button{onclick:move |_|after.set(Some(next)),"Next page"}}if after().is_some(){button{onclick:move |_|after.set(None),"First page"}}}
    }}
}
