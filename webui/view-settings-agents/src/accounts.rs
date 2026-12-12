use crate::account_form::AccountForm;
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Profile, ProviderAccount, Versioned};
use gatehouse_wire::{CredentialOwner, RequestId};

#[component]
pub fn Accounts(
    client: Client,
    principal: Principal,
    route: mochiba_webui_settings_core::navigation::Route,
    onnavigate: EventHandler<mochiba_webui_settings_core::navigation::Route>,
) -> Element {
    let api = client.clone();
    let mut rows = use_resource(move || {
        let api = api.clone();
        async move { api.provider_accounts().await }
    });
    let api = client.clone();
    let mut catalog = use_resource(move || {
        let api = api.clone();
        async move {
            Ok::<_, gatehouse_webui_api::ApiError>((
                api.providers().await?,
                api.credentials().await?,
                api.catalog_all::<Profile>("profiles").await?,
            ))
        }
    });
    let mut editing = use_signal(|| None::<Versioned<ProviderAccount>>);
    let draft_owner = principal.actor_id;
    use_effect(use_reactive!(|(route)| {
        if let Some(id) = mochiba_webui_settings_core::record_page::selected_id(&route)
            .filter(|_| mochiba_webui_settings_core::record_page::is_editing(&route))
        {
            if id == "new" {
                if editing
                    .peek()
                    .as_ref()
                    .is_none_or(|record| record.revision != 0)
                {
                    editing.set(Some(Versioned {
                        revision: 0,
                        value: ProviderAccount {
                            is_credential_usable: false,
                            id: RequestId::new().to_string(),
                            label: String::new(),
                            provider_id: String::new(),
                            owner: CredentialOwner::User(draft_owner),
                            enabled: true,
                            credential_id: String::new(),
                            allowed_profiles: vec![],
                        },
                    }));
                }
            } else if let Some(Ok(records)) = &*rows.read_unchecked() {
                editing.set(
                    records
                        .iter()
                        .find(|record| record.value.id == *id)
                        .cloned(),
                );
            }
        } else {
            editing.set(None);
        }
    }));
    if let mochiba_webui_settings_core::navigation::Route::Record { id, .. } = &route
        && id != "new"
    {
        return match &*rows.read_unchecked() {
            Some(Ok(items)) => match items.iter().find(|row| row.value.id == *id) {
                Some(row) => {
                    let references = catalog.read_unchecked();
                    let provider = references
                        .as_ref()
                        .and_then(|v| v.as_ref().ok())
                        .and_then(|(p, _, _)| {
                            p.iter().find(|p| p.value.id == row.value.provider_id)
                        })
                        .map_or("Unavailable", |p| p.value.label.as_str())
                        .to_owned();
                    let credential = references
                        .as_ref()
                        .and_then(|v| v.as_ref().ok())
                        .and_then(|(_, c, _)| {
                            c.iter().find(|c| c.metadata.id == row.value.credential_id)
                        })
                        .map_or("Unavailable", |c| c.metadata.label.as_str())
                        .to_owned();
                    rsx! {mochiba_webui_settings_core::record_page::DetailPage{title:row.value.label.clone(),page:"accounts".to_owned(),id:id.clone(),can_edit:principal.is_admin||row.value.owner==CredentialOwner::User(principal.actor_id),onnavigate,
                    fields:vec![("Provider".to_owned(),provider),("AI credential".to_owned(),credential),("Ownership".to_owned(),if matches!(row.value.owner,CredentialOwner::Server){"Shareable · server owned"}else{"Personal"}.into()),("Status".to_owned(),if row.value.enabled{"Enabled"}else{"Disabled"}.into()),("Allowed profiles".to_owned(),references.as_ref().and_then(|v|v.as_ref().ok()).map(|(_,_,profiles)|row.value.allowed_profiles.iter().map(|id|profiles.iter().find(|p|p.value.id==*id).map_or("Unavailable profile",|p|p.value.name.as_str())).collect::<Vec<_>>().join("\n")).unwrap_or_default())]}}
                }
                None => rsx! {p{role:"alert","Account unavailable."}},
            },
            Some(Err(error)) => rsx! {p{role:"alert","{error}"}},
            None => rsx! {p{role:"status","Loading account…"}},
        };
    }
    rsx! {
        div{class:"settings-heading",h2{if editing().is_some(){"Configure account"}else{"Provider accounts"}}
            if editing().is_none(){button{class:"primary",onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Record{page:"accounts".to_owned(),id:"new".to_owned()}),"New account"}}
        }
        p{"Keep a separate account for each subscription or API credential. Shared accounts follow the credential's user and team grants."}
        if let Some(record)=editing(){if principal.is_admin||record.value.owner==CredentialOwner::User(principal.actor_id){AccountForm{key:"{record.value.id}-{record.revision}",client:client.clone(),principal:principal.clone(),record,ondone:move |()|{editing.set(None);onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("accounts".to_owned()));rows.restart();catalog.restart();},oncancel:move |()|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("accounts".to_owned()))}}else{p{role:"alert","You cannot manage this account."}}}
        else if matches!(route,mochiba_webui_settings_core::navigation::Route::Record{..}){p{role:"status",if rows.read_unchecked().is_none(){"Loading configuration…"}else{"This configuration is unavailable or you no longer have access."}}button{onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("accounts".to_owned())),"Back to list"}}
        else {
            if let Some(Err(error))=&*catalog.read_unchecked(){p{role:"alert","{error}"}button{onclick:move |_|catalog.restart(),"Retry reference names"}}
            match &*rows.read_unchecked(){None=>rsx!{p{"Loading accounts…"}},Some(Err(e))=>rsx!{p{role:"alert","{e}"}button{onclick:move |_|rows.restart(),"Retry"}},Some(Ok(records))=>rsx!{
                if records.is_empty(){p{class:"settings-empty","No accounts available. Add a provider and credential, then choose which profiles can use the account."}}
                ul{class:"settings-list",for row in records{mochiba_webui_settings_core::record_page::RecordLink{title:row.value.label.clone(),subtitle:format!("{} · {}",if matches!(row.value.owner,CredentialOwner::Server){"Shareable account"}else{"Personal account"},if row.value.enabled{"Enabled"}else{"Disabled"}),route:mochiba_webui_settings_core::navigation::Route::Record{page:"accounts".to_owned(),id:row.value.id.clone()},onnavigate}}}

                p{class:"muted","Enabled means configured for use. Authentication is checked by the harness when a session starts."}
                div{class:"settings-actions",mochiba_webui_settings_core::shared::SetupLink{page:"providers",label:"Manage providers"}mochiba_webui_settings_core::shared::SetupLink{page:"credentials",label:"Import credentials"}}
            }}
        }
    }
}
