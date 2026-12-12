use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile};
use serde::Deserialize;
#[derive(Deserialize)]
struct EnrollmentToken {
    token: String,
}
#[component]
pub(crate) fn Enrollment(client: Client) -> Element {
    let api = client.clone();
    let mut profiles = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });
    let mut profile = use_signal(String::new);
    let mut name = use_signal(String::new);
    let mut token = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    rsx! {section{class:"enrollment",h2{"Enroll an orchestrator"}
        p{"Create a one-use bootstrap token for this orchestrator and profile. It expires after 10 minutes."}
        form{onsubmit:move |e|{e.prevent_default();if busy(){return;}
        if name().is_empty()||name().len()>128||!name().chars().all(|c|c.is_ascii_alphanumeric()||c=='_'||c=='-'){error.set("Use an orchestrator name containing only letters, numbers, hyphens, or underscores.".into());return;}error.set(String::new());let api=client.clone();let request=serde_json::json!({"machine_name":name(),"profile_id":profile(),"requires_approval":false});busy.set(true);spawn(async move{match api.post::<EnrollmentToken>("/api/v1/enrollment-tokens",&request).await{Ok(value)=>token.set(value.token),Err(e)=>error.set(e.to_string())}busy.set(false);});},
            label{"Orchestrator name" input{value:name(),disabled:busy()||!token().is_empty(),required:true,maxlength:128,oninput:move |e|name.set(e.value())}}
            label{"Profile" select{value:profile(),disabled:busy()||!token().is_empty(),required:true,onchange:move |e|profile.set(e.value()),option{value:"","Choose profile"}if let Some(Ok(rows))=&*profiles.read_unchecked(){for row in rows.iter().filter(|r|r.value.enabled){option{value:row.id.clone(),"{row.value.name}"}}}}}
            button{r#type:"submit",disabled:busy()||!token().is_empty(),"Create bootstrap token"}
        }
        if !token().is_empty(){label{"Bootstrap token" textarea{aria_label:"Orchestrator bootstrap token",readonly:true,value:token()}}p{"Configure the orchestrator with this token, the same orchestrator name, the Gatehouse gRPC endpoint, and its trusted CA. This token authorizes enrollment without a second approval."}button{onclick:move |_|token.set(String::new()),"I saved the bootstrap token"}}
        if let Some(Err(e))=&*profiles.read_unchecked(){p{class:"error",role:"alert","{e}"}button{onclick:move |_|profiles.restart(),"Retry profiles"}}
        if !error().is_empty(){p{role:"alert",class:"error","{error}"}}
    }}
}
