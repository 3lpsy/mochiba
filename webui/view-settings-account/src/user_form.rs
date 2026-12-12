use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Principal};
use gatehouse_wire::{ActorId, ProfileId};
use mochiba_webui_settings_core::shared::{Notice, UserSummary};
use std::collections::BTreeSet;
#[component]
pub(crate) fn UserForm(
    client: Client,
    current_actor: ActorId,
    existing: Option<Document<UserSummary>>,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let initial = existing.clone();
    let mut username = use_signal(move || {
        initial
            .as_ref()
            .map_or_else(String::new, |item| item.value.username.clone())
    });
    let initial = existing.clone();
    let mut admin = use_signal(move || {
        initial
            .as_ref()
            .is_some_and(|item| item.value.principal.is_admin)
    });
    let initial = existing.clone();
    let mut enabled = use_signal(move || initial.as_ref().is_none_or(|item| item.value.enabled));
    let initial = existing.clone();
    let mut profiles = use_signal(move || {
        initial
            .as_ref()
            .map_or_else(BTreeSet::<ProfileId>::new, |item| {
                item.value.principal.profiles.clone()
            })
    });
    let api = client.clone();
    let mut catalog = use_resource(move || {
        let api = api.clone();
        async move {
            api.catalog_all::<gatehouse_webui_api::Profile>("profiles")
                .await
        }
    });
    let initial = existing.clone();
    let mut targets = use_signal(move || {
        initial.as_ref().map_or_else(
            || "local".into(),
            |item| {
                item.value
                    .principal
                    .targets
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            },
        )
    });
    let mut password = use_signal(String::new);
    let mut message = use_signal(String::new);
    let mut pending = use_signal(|| false);
    let update = existing.clone();
    let reset_client = client.clone();
    rsx! {form{onsubmit:move|event|{event.prevent_default();if pending(){return;}let allowed=profiles();let principal=Principal{actor_id:update.as_ref().map_or_else(ActorId::new,|item|item.value.principal.actor_id),is_admin:admin(),profiles:allowed,targets:targets().split_whitespace().map(str::to_owned).collect()};
        let api=client.clone();let update=update.clone();let name=username();let secret=std::mem::take(&mut *password.write());let is_enabled=enabled();pending.set(true);
        spawn(async move{let result=if let Some(item)=update{api.put::<serde_json::Value>(&format!("/api/v1/users/{}",item.id),&serde_json::json!({"expected_revision":item.revision,"principal":principal,"enabled":is_enabled})).await}else{api.post::<serde_json::Value>("/api/v1/users",&serde_json::json!({"principal":principal,"username":name,"password":if secret.is_empty(){None}else{Some(secret)}})).await};pending.set(false);match result{Ok(_)=>ondone.call(()),Err(error)=>message.set(error.to_string())}});
    },fieldset{class:"management-fields full",disabled:pending(),label{"Username" input{required:true,value:username(),disabled:existing.is_some(),oninput:move|event|username.set(event.value())}}
    if existing.is_none(){label{"Password, leave empty for OIDC only" input{r#type:"password",value:password(),autocomplete:"new-password",oninput:move|event|password.set(event.value())}}}
    label{class:"check",input{r#type:"checkbox",checked:admin(),onchange:move|event|admin.set(event.checked())}"Administrator"}
    if existing.is_some(){label{class:"check",input{r#type:"checkbox",checked:enabled(),onchange:move|event|enabled.set(event.checked())}"Enabled"}}
    fieldset{legend{"Allowed profiles"}match &*catalog.read_unchecked(){None=>rsx!{p{"Loading profiles…"}},Some(Err(e))=>rsx!{p{role:"alert","{e}"}button{r#type:"button",onclick:move |_|catalog.restart(),"Retry profiles"}},Some(Ok(rows))=>rsx!{for row in rows{label{class:"check",input{r#type:"checkbox",checked:profiles.read().contains(&row.value.id),onchange:{let id=row.value.id;move |e|{if e.checked(){profiles.write().insert(id);}else{profiles.write().remove(&id);}}}}"{row.value.name}"}}}}}
    fieldset{legend{"Runtime targets"}for target in gatehouse_wire::ExecutionTarget::GRANT_NAMES{label{class:"check",input{r#type:"checkbox",checked:targets().split_whitespace().any(|value|value==target),onchange:move |event|{let mut current=targets().split_whitespace().map(str::to_owned).collect::<BTreeSet<_>>();if event.checked(){current.insert(target.into());}else{current.remove(target);}targets.set(current.into_iter().collect::<Vec<_>>().join(" "));}}"{target}"}}}
    }
    div{class:"full",Notice{message:message()}div{class:"settings-actions",button{r#type:"submit",disabled:pending(),"Save user"}button{r#type:"button",disabled:pending(),onclick:move |_|oncancel.call(()),"Cancel"}}}
    }
    if let Some(record)=&existing {details {summary {if record.value.principal.actor_id==current_actor {"Change password"}else{"Reset password"}}crate::password::ResetPassword {client:reset_client,actor_id:record.value.principal.actor_id,is_personal:record.value.principal.actor_id==current_actor}}}
    }
}
