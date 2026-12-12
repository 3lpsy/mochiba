use crate::{editor::Editor, row::WorkflowRow};
use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::RequestId;
use wire_workflows::Workflow;

#[component]
pub fn Workflows(client: Client) -> Element {
    let mut editor = use_signal(|| None::<Option<Workflow>>);
    let mut archived = use_signal(|| false);
    let mut cursor = use_signal(|| None::<RequestId>);
    let mut recent = use_signal(|| 0u64);
    let api = client.clone();
    let enabled = use_resource(move || {
        let api = api.clone();
        async move { api.workflows_enabled().await }
    });
    let api = client.clone();
    let page = use_resource(move || {
        let after = cursor();
        let archived = archived();
        let _ = recent();
        let api = api.clone();
        async move { api.workflows(after, archived).await }
    });
    let api = client.clone();
    let templates = use_resource(move || {
        let _ = recent();
        let api = api.clone();
        async move { api.worker_templates().await }
    });
    let changed = use_callback(move |()| recent += 1);
    let close = use_callback(move |()| {
        editor.set(None);
        cursor.set(None);
        changed.call(());
    });
    let writable = matches!(&*enabled.read(), Some(Ok(true)));
    let template_list = templates
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    rsx! {section{class:"workflow-page",style{{include_str!("style.css")}}
        if let Some(draft)=editor(){
            Editor{client:client.clone(),workflow:draft,ondone:close}
        }else{
            header{class:"workflow-heading",h2{"Workflows"}button{disabled:!writable,onclick:move |_|editor.set(Some(None)),"New workflow"}}
            if let Some(result)=&*enabled.read(){match result{Ok(false)=>rsx!{p{role:"status","Workflow execution is disabled."}},Err(e)=>rsx!{p{role:"alert","{e}"}},_=>rsx!{}}}
            label{class:"workflow-check",input{r#type:"checkbox",checked:archived(),onchange:move |e|{archived.set(e.checked());cursor.set(None);}} "Show archived"}
            match &*page.read(){
                None=>rsx!{p{role:"status","Loading workflows…"}},
                Some(Err(err))=>rsx!{p{role:"alert","{err}"}button{onclick:move |_|changed.call(()),"Retry"}},
                Some(Ok(p))=>rsx!{
                    if p.items.is_empty(){p{"No workflows in this view."}}
                    for item in p.items.iter().cloned(){ WorkflowRow{key:"{item.id}",client:client.clone(),item,templates:template_list.clone(),writable,onedit:move |v|editor.set(Some(Some(v))),onchange:changed} }
                    nav{class:"workflow-actions",aria_label:"Workflow pages",if cursor().is_some(){button{onclick:move |_|cursor.set(None),"First page"}}if let Some(next)=p.next{button{onclick:move |_|cursor.set(Some(next)),"Next page"}}}
                }
            }
        }
    }}
}
