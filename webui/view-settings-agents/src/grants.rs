use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CredentialRecord, Revision, UseGrant};
use gatehouse_wire::{ActorId, CredentialSubject};
use mochiba_webui_settings_core::shared::Notice;

#[component]
pub(crate) fn GrantForm(
    client: Client,
    record: CredentialRecord,
    ondone: EventHandler<()>,
) -> Element {
    let mut kind = use_signal(|| "team".to_owned());
    let mut subject = use_signal(String::new);
    let mut active = use_signal(|| true);
    let mut expires = use_signal(|| None::<u64>);
    let mut message = use_signal(String::new);
    let mut pending = use_signal(|| false);
    let api = client.clone();
    let id = record.metadata.id.clone();
    let mut subjects = use_resource(move || {
        let api = api.clone();
        let id = id.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.teams().await?,
                api.catalog_all::<mochiba_webui_settings_core::shared::UserSummary>("users")
                    .await?,
                api.credential_grants(&id).await?,
            ))
        }
    });
    rsx! {
        match &*subjects.read_unchecked(){None=>rsx!{p{"Loading grants…"}},Some(Err(error))=>rsx!{p{role:"alert","{error}"}button{r#type:"button",onclick:move |_|subjects.restart(),"Retry grants"}},Some(Ok((teams,users,grants)))=>rsx!{
            if grants.is_empty(){p{class:"settings-empty","No explicit grants. Only the credential's manager can use it."}}
            ul{class:"settings-list",for grant in grants {li{class:"settings-row",div{strong{{match &grant.subject {CredentialSubject::Team(id)=>teams.iter().find(|row|row.team.id==*id).map_or("Unavailable team",|row|row.team.name.as_str()),CredentialSubject::User(id)=>users.iter().find(|row|row.value.principal.actor_id==*id).map_or("Unavailable user",|row|row.value.username.as_str())}}}small{if grant.is_active{"Allowed"}else{"Revoked"}if grant.expires_at_unix_seconds.is_some(){" · Expiry applies"}}}button{r#type:"button",disabled:pending(),onclick:{let grant=grant.clone();move |_|{match &grant.subject{CredentialSubject::Team(id)=>{kind.set("team".into());subject.set(id.clone());},CredentialSubject::User(id)=>{kind.set("user".into());subject.set(id.to_string());}}active.set(grant.is_active);expires.set(grant.expires_at_unix_seconds);}},"Edit grant"}}}
        }}}
        form{onsubmit:move |event|{event.prevent_default();if pending(){return;}let recipient=if kind()=="user"{let Ok(id)=subject().parse::<ActorId>()else{message.set("Choose a user.".into());return;};CredentialSubject::User(id)}else{if subject().is_empty(){message.set("Choose a team.".into());return;}CredentialSubject::Team(subject())};let request=Revision{expected_revision:Some(record.revision),value:UseGrant{subject:recipient,is_active:active(),expires_at_unix_seconds:expires()}};let api=client.clone();let id=record.metadata.id.clone();pending.set(true);spawn(async move{let result=api.grant(&id,&request).await;pending.set(false);match result{Ok(_)=>{message.set("Grant updated.".into());subjects.restart();ondone.call(());},Err(error)=>message.set(error.to_string())}});},
            fieldset{class:"management-fields full",disabled:pending(),
                label{"Grant to" select{value:kind(),onchange:move |e|{kind.set(e.value());subject.set(String::new());active.set(true);expires.set(None);},option{value:"team","Team"}option{value:"user","User"}}}
                label{"Recipient" select{aria_label:"Grant recipient",value:subject(),required:true,onchange:move |e|{subject.set(e.value());let recipient=if kind()=="team"{Some(CredentialSubject::Team(e.value()))}else{e.value().parse::<ActorId>().ok().map(CredentialSubject::User)};if let Some(Ok((_,_,grants)))=&*subjects.read_unchecked(){let prior=grants.iter().find(|g|Some(&g.subject)==recipient.as_ref());active.set(prior.is_none_or(|g|g.is_active));expires.set(prior.and_then(|g|g.expires_at_unix_seconds));}},option{value:"","Choose recipient"}if let Some(Ok((teams,users,_)))=&*subjects.read_unchecked(){if kind()=="team"{for row in teams{option{value:row.team.id.clone(),disabled:!row.team.is_active,"{row.team.name}"}}}else{for row in users{option{value:row.value.principal.actor_id.to_string(),disabled:!row.value.enabled,"{row.value.username}"}}}}}}
                label{class:"check full",input{r#type:"checkbox",checked:active(),onchange:move |e|active.set(e.checked())}"Allow use"}
            }
            div{class:"full",small{"Removing access revokes leases and stops active sessions without an alternate grant. Values already delivered cannot be recalled."}Notice{message:message()}button{r#type:"submit",disabled:pending(),"Apply grant"}}
        }
    }
}
