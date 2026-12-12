use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, SessionSummary};
#[component]
pub fn SessionOptions(
    end_status: Option<gatehouse_webui_api::SessionEndStatus>,
    client: Client,
    row: Document<SessionSummary>,
    ondone: EventHandler<Document<SessionSummary>>,
    oncancel: EventHandler<()>,
) -> Element {
    let initial = row.value.title.clone();
    let mut title = use_signal(move || initial);
    let mut archived = use_signal(move || row.value.archived);
    let mut section = use_signal(|| row.value.section);
    let mut project = use_signal(|| row.value.project.clone());
    let mut pending = use_signal(|| false);
    let mut error = use_signal(String::new);
    let end_client = client.clone();
    let session_id = row.value.id;
    rsx! {form{class:"session-options",onsubmit:move|event|{event.prevent_default();if pending(){return;}pending.set(true);let api=client.clone();let mut updated=row.clone();let request=gatehouse_webui_api::SessionMetadata{expected_revision:row.revision,title:title(),archived:archived(),section:section(),project:project()};spawn(async move{match api.session_metadata(updated.value.id,&request).await{Ok(_)=>{updated.value.title=request.title.trim().to_owned();updated.value.archived=request.archived;updated.value.section=request.section;updated.value.project=request.project;updated.revision+=1;ondone.call(updated);},Err(failure)=>error.set(failure.to_string())}pending.set(false);});},
        label{"Session name" input{value:title(),maxlength:200,oninput:move|event|title.set(event.value())}}
        label{"Section" select{value:section().label(),onchange:move |e|{if let Some(s)=gatehouse_wire::ThreadSection::ALL.into_iter().find(|s|s.label()==e.value()){section.set(s);}},for s in gatehouse_wire::ThreadSection::ALL{option{value:s.label(),{s.label()}}}}}
        label{"Project" input{value:project(),maxlength:80,placeholder:"Optional project",oninput:move |e|project.set(e.value())}}
        label{input{r#type:"checkbox",checked:archived(),onchange:move|event|archived.set(event.checked())}"Archive session"}
        small{"Archiving hides the session from the active list. It does not stop its runtime."}
        if !error().is_empty(){p{role:"alert",class:"error","{error}"}}
        button{r#type:"submit",disabled:pending(),"Save"}button{r#type:"button",disabled:pending(),onclick:move |_|oncancel.call(()),"Cancel"}
    }
    mochiba_webui_component_session_tools::end_session::EndSession { client:end_client, session:session_id, initial:end_status }
    }
}
