use dioxus::prelude::*;
use gatehouse_webui_api::{ApiToken, Client, Principal};
use mochiba_webui_settings_core::shared::Notice;
#[path = "token_form.rs"]
mod form;

#[component]
pub(crate) fn Tokens(client: Client, principal: Principal) -> Element {
    let mut cursor = use_signal(|| None::<String>);
    let api = client.clone();
    let mut page = use_resource(move || {
        let api = api.clone();
        let after = cursor();
        async move { api.api_tokens(after.as_deref()).await }
    });
    let api = client.clone();
    let names = use_resource(move || {
        let api = api.clone();
        async move {
            api.catalog_all::<gatehouse_webui_api::Profile>("profiles")
                .await
        }
    });
    let profile_names = names
        .read_unchecked()
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(|rows| {
            rows.iter()
                .map(|row| (row.value.id, row.value.name.clone()))
                .collect::<std::collections::BTreeMap<_, _>>()
        })
        .unwrap_or_default();
    rsx! {
        h2 { "API tokens" }
        p { "Tokens act as you within the selected scope. Browser and bootstrap sessions are not listed." }
        form::TokenForm {client:client.clone(),principal,oncreated:move |()| {cursor.set(None);page.restart();}}
        match &*page.read_unchecked() {
            None => rsx! {p {"Loading tokens…"}},
            Some(Err(error)) => rsx! {p {role:"alert","{error}"} button {onclick:move |_|page.restart(),"Retry"}},
            Some(Ok(data)) => rsx! {
                if data.items.is_empty() {p {"No API tokens on this page."}}
                ul {class:"settings-list",for token in &data.items {TokenRow {key:"{token.id}-{token.revoked}",client:client.clone(),token:token.clone(),now:data.server_time,profile_names:profile_names.clone(),onrevoked:move |()|page.restart()}}}
                div {class:"toolbar",if cursor().is_some(){button {onclick:move |_|cursor.set(None),"First page"}} if let Some(next)=&data.next {button {onclick:{let next=next.clone();move |_|cursor.set(Some(next.clone()))},"Next page"}}}
            }
        }
    }
}
#[component]
fn TokenRow(
    client: Client,
    token: ApiToken,
    now: u64,
    profile_names: std::collections::BTreeMap<gatehouse_wire::ProfileId, String>,
    onrevoked: EventHandler<()>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut message = use_signal(String::new);
    let status = match token.expires_at {
        _ if token.revoked => "Revoked".to_owned(),
        None => "Service token, never expires".to_owned(),
        Some(expires_at) if expires_at <= now => "Expired".to_owned(),
        Some(expires_at) => format!("Expires in {} hours", (expires_at - now).div_ceil(3600)),
    };
    let targets = token
        .principal
        .targets
        .iter()
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    rsx! {li {class:"settings-row",div {strong {"{token.id}"}p {"{status}"}p {if token.principal.is_admin {"Administrator"}else {{token.principal.profiles.iter().map(|id|profile_names.get(id).map_or("Unavailable profile",String::as_str)).collect::<Vec<_>>().join(", ")} " · Targets: {targets}"}} Notice {message:message()}}
        if !token.revoked {button {disabled:busy(),onclick:move |_| {if busy(){return;}busy.set(true);let api=client.clone();let id=token.id.clone();spawn(async move {match api.revoke_api_token(&id).await {Ok(_)=>onrevoked.call(()),Err(error)=>message.set(error.to_string())}busy.set(false);});},"Revoke token"}}
    }}
}
