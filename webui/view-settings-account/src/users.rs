use crate::user_form::UserForm;
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal};
use mochiba_webui_settings_core::shared::{Notice, UserSummary, catalog};
#[component]
pub fn Users(
    client: Client,
    principal: Principal,
    route: mochiba_webui_settings_core::navigation::Route,
    onnavigate: EventHandler<mochiba_webui_settings_core::navigation::Route>,
) -> Element {
    let api = client.clone();
    let mut users = use_resource(move || {
        let api = api.clone();
        async move { catalog::<UserSummary>(&api, "users").await }
    });
    let mut message = use_signal(String::new);
    if let Some(id) = mochiba_webui_settings_core::record_page::selected_id(&route) {
        if id == "oidc" {
            return rsx! {h2{"Link OIDC identity"}OidcLink{client,onmessage:move |value|message.set(value)}Notice{message:message()}button{onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("users".to_owned())),"Back to users"}};
        }
        let row = users
            .read_unchecked()
            .as_ref()
            .and_then(|v| v.as_ref().ok())
            .and_then(|rows| rows.iter().find(|r| r.id == id))
            .cloned();
        if id != "new" && row.is_none() {
            return rsx! {p{role:"status",if users.read_unchecked().is_none(){"Loading user…"}else{"User unavailable."}}};
        }
        if mochiba_webui_settings_core::record_page::is_editing(&route) {
            return rsx! {div{key:"{id}",h2{if id=="new"{"New user"}else{"Edit user access"}}UserForm{current_actor:principal.actor_id,client,existing:row,ondone:move |()|{users.restart();onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("users".to_owned()));},oncancel:move |()|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("users".to_owned()))}}};
        }
        if let Some(row) = row {
            return rsx! {mochiba_webui_settings_core::record_page::DetailPage{title:row.value.username.clone(),page:"users".to_owned(),id:row.id.clone(),can_edit:true,onnavigate,fields:vec![("Role".to_owned(),if row.value.principal.is_admin{"Administrator"}else{"User"}.into()),("Status".to_owned(),if row.value.enabled{"Enabled"}else{"Disabled"}.into()),("Login".to_owned(),if row.value.has_password{"Local password"}else{"External identity"}.into()),("Allowed profiles".to_owned(),row.value.principal.profiles.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")),("Runtime targets".to_owned(),row.value.principal.targets.iter().cloned().collect::<Vec<_>>().join(", "))]}};
        }
    }
    rsx! {div{class:"settings-heading",h2{"Users"}button{class:"primary",onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Record{page:"users".to_owned(),id:"new".to_owned()}),"Add user"}}
        match &*users.read_unchecked(){None=>rsx!{p{"Loading users…"}},Some(Err(error))=>rsx!{Notice{message:error.to_string()}button{onclick:move |_|users.restart(),"Retry"}},Some(Ok(rows))=>rsx!{ul{class:"settings-list",for row in rows{mochiba_webui_settings_core::record_page::RecordLink{title:row.value.username.clone(),subtitle:format!("{} · {}",if row.value.principal.is_admin{"Administrator"}else{"User"},if row.value.enabled{"Enabled"}else{"Disabled"}),route:mochiba_webui_settings_core::navigation::Route::Record{page:"users".to_owned(),id:row.id.clone()},onnavigate}}}}}
        button{onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Record{page:"users".to_owned(),id:"oidc".to_owned()}),"Link OIDC identity"}
    }
}
#[component]
fn OidcLink(client: Client, onmessage: EventHandler<String>) -> Element {
    let api = client.clone();
    let mut users = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<UserSummary>("users").await }
    });
    let mut issuer = use_signal(String::new);
    let mut subject = use_signal(String::new);
    let mut user = use_signal(String::new);
    let mut pending = use_signal(|| false);
    rsx! {form{onsubmit:move|event|{event.prevent_default();if pending(){return;}let Ok(id)=user().parse::<gatehouse_wire::ActorId>()else{onmessage.call("Enter a valid user ID.".to_owned());return;};let request=serde_json::json!({"issuer":issuer(),"subject":subject(),"user_id":id});let api=client.clone();pending.set(true);spawn(async move{let result=api.put::<serde_json::Value>("/api/v1/oidc/links",&request).await;pending.set(false);onmessage.call(match result{Ok(_)=>"Identity linked.".to_owned(),Err(error)=>error.to_string()});});},label{"Issuer URL" input{r#type:"url",required:true,value:issuer(),oninput:move|event|issuer.set(event.value())}}label{"Subject" input{required:true,value:subject(),oninput:move|event|subject.set(event.value())}}label{"User" select{aria_label:"OIDC user",required:true,value:user(),onchange:move|event|user.set(event.value()),option{value:"","Choose user"}if let Some(Ok(rows))=&*users.read_unchecked(){for row in rows{option{value:row.value.principal.actor_id.to_string(),disabled:!row.value.enabled,"{row.value.username}"}}}}}if let Some(Err(error))=&*users.read_unchecked(){p{role:"alert","{error}"}button{r#type:"button",onclick:move |_|users.restart(),"Retry users"}}button{r#type:"submit",disabled:pending(),"Link identity"}}}
}
