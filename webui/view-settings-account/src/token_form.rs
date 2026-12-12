use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Profile};
use mochiba_webui_settings_core::shared::Notice;
use std::collections::BTreeSet;
#[component]
pub(super) fn TokenForm(
    client: Client,
    principal: Principal,
    oncreated: EventHandler<()>,
) -> Element {
    let mut profiles = use_signal(BTreeSet::new);
    let mut targets = use_signal(BTreeSet::new);
    let mut admin = use_signal(|| false);
    let mut days = use_signal(|| "7".to_owned());
    let mut secret = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut message = use_signal(String::new);
    let api = client.clone();
    let mut catalog = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });
    rsx! {
        form {onsubmit:move |event| {event.prevent_default();if busy() {return;}let Ok(days)=days().parse::<u64>()else{message.set("Choose 1 to 31 days.".into());return;};if !(1..=31).contains(&days){message.set("Choose 1 to 31 days.".into());return;}let api=client.clone();let scope=Principal{actor_id:principal.actor_id,is_admin:admin(),profiles:profiles(),targets:targets()};busy.set(true);message.set(String::new());spawn(async move{let result=async{let now=api.api_tokens(None).await?.server_time;api.issue_api_token(scope,now+days*86400).await}.await;match result{Ok(issued)=>{secret.set(issued.token);oncreated.call(());},Err(error)=>message.set(format!("{error} If the response was lost, check the list and revoke the new token before creating another."))}busy.set(false);});},
            fieldset{class:"management-fields full",disabled:busy()||!secret().is_empty(),
            label {"Expires after (days)" input {r#type:"number",min:1,max:31,required:true,value:days(),oninput:move |e|days.set(e.value())}}
            if principal.is_admin {label {class:"check",input {r#type:"checkbox",checked:admin(),onchange:move |e|admin.set(e.checked())}"Administrator access"}}
            if !admin() {
                fieldset {legend {"Profiles"} match &*catalog.read_unchecked(){Some(Ok(rows))=>rsx!{for row in rows {label {class:"check",input {r#type:"checkbox",checked:profiles.read().contains(&row.value.id),onchange:{let id=row.value.id;move |e|{if e.checked(){profiles.write().insert(id);}else{profiles.write().remove(&id);}}}}"{row.value.name}"}}},Some(Err(error))=>rsx!{p {role:"alert","{error}"}button{r#type:"button",onclick:move |_|catalog.restart(),"Retry profiles"}},None=>rsx!{p {"Loading profiles…"}}}}
                fieldset {legend {"Runtime targets"} for target in gatehouse_wire::ExecutionTarget::GRANT_NAMES {if principal.is_admin||principal.targets.contains(target){label {class:"check",input {r#type:"checkbox",checked:targets.read().contains(target),onchange:move |e|{if e.checked(){targets.write().insert(target.to_owned());}else{targets.write().remove(target);}}}"{target}"}}}}
            }
            }
            div {class:"full",Notice {message:message()}button {r#type:"submit",disabled:busy()||!secret().is_empty(),"Create API token"}}
        }
        if !secret().is_empty(){section {class:"settings-row",aria_label:"New API token",p {"Copy this token now. It cannot be shown again."}textarea {aria_label:"API token value",readonly:true,value:secret()}button {onclick:move |_|secret.set(String::new()),"I saved the token"}}}
    }
}
