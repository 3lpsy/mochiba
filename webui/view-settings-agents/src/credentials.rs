use crate::{credential_form::CredentialForm, grants::GrantForm};
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CredentialRecord, Principal, Revision};
use gatehouse_wire::CredentialOwner;
use mochiba_webui_settings_core::shared::Notice;

#[component]
pub fn Credentials(
    client: Client,
    principal: Principal,
    route: mochiba_webui_settings_core::navigation::Route,
    onnavigate: EventHandler<mochiba_webui_settings_core::navigation::Route>,
    #[props(default = false)] general_secrets: bool,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let api = client.clone();
    let mut records = use_resource(move || {
        let api = api.clone();
        async move { api.credentials().await }
    });
    let page = if general_secrets {
        "secrets"
    } else {
        "credentials"
    };
    let title = if general_secrets {
        "Secrets"
    } else {
        "AI Credentials"
    };
    let id = mochiba_webui_settings_core::record_page::selected_id(&route);
    if let Some(id) = id {
        let existing = records
            .read_unchecked()
            .as_ref()
            .and_then(|v| v.as_ref().ok())
            .and_then(|rows| {
                rows.iter()
                    .find(|r| r.metadata.id == id && is_visible(r, general_secrets))
            })
            .cloned();
        if id != "new" && existing.is_none() {
            return rsx! {p{role:"status",if let Some(Err(error))=records.read_unchecked().as_ref(){"{error}"}else if records.read_unchecked().is_none(){"Loading credential…"}else{"Credential unavailable."}}};
        }
        if matches!(
            route,
            mochiba_webui_settings_core::navigation::Route::GrantRecord { .. }
        ) {
            let Some(record) = existing else {
                return rsx! {p{role:"alert","Credential unavailable."}};
            };
            if !principal.is_admin || record.metadata.owner != CredentialOwner::Server {
                return rsx! {p{role:"alert","Only administrators can manage grants for shareable credentials."}};
            }
            let back_id = record.metadata.id.clone();
            return rsx! {h2{"Manage use grants"}p{"{record.metadata.label}"}GrantForm{client,record,ondone:move |()|records.restart()}button{onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Record{page:page.to_owned(),id:back_id.clone()}),"Back to credential"}};
        }
        if mochiba_webui_settings_core::record_page::is_editing(&route) {
            if let Some(record) = &existing
                && !(record.metadata.owner == CredentialOwner::User(principal.actor_id)
                    || (principal.is_admin && record.metadata.owner == CredentialOwner::Server))
            {
                return rsx! {p{role:"alert","You cannot manage this credential."}};
            }
            let initial = drafts
                .peek()
                .connection_return
                .as_ref()
                .filter(|p| p.kind == mochiba_webui_settings_core::management_drafts::ConnectionKind::Credential)
                .and_then(|p| {
                    drafts
                        .peek()
                        .accounts
                        .get(&p.key)
                        .map(|a| a.record.value.clone())
                });
            return rsx! {h2{if id=="new"{if general_secrets{"New secret"}else{"New AI credential"}}else{"Replace credential value"}}
                if !general_secrets && existing.is_none(){crate::ai_credential_form::AiCredentialForm{client,principal,initial_provider:initial.as_ref().map(|v|v.provider_id.clone()).unwrap_or_default(),initial_profiles:initial.as_ref().map(|v|v.allowed_profiles.clone()).unwrap_or_default(),initial_server_owned:initial.as_ref().is_some_and(|v|matches!(v.owner,CredentialOwner::Server)),ondone:move |id|{records.restart();let next=mochiba_webui_settings_core::management_drafts::finish_connection(&mut drafts.write(),mochiba_webui_settings_core::management_drafts::ConnectionKind::Credential,Some(id)).unwrap_or(mochiba_webui_settings_core::navigation::Route::Page(page.to_owned()));onnavigate.call(next);},oncancel:move |()|{let next=mochiba_webui_settings_core::management_drafts::finish_connection(&mut drafts.write(),mochiba_webui_settings_core::management_drafts::ConnectionKind::Credential,None).unwrap_or(mochiba_webui_settings_core::navigation::Route::Page(page.to_owned()));onnavigate.call(next);}}}

                else{CredentialForm{key:"{id}",client,principal,existing,general_secrets,ondone:move |()|{records.restart();let next=if general_secrets{mochiba_webui_settings_core::management_drafts::finish_workspace_secret(&mut drafts.write(),true)}else{None};onnavigate.call(next.unwrap_or(mochiba_webui_settings_core::navigation::Route::Page(page.into())));},oncancel:move |()|{let next=if general_secrets{mochiba_webui_settings_core::management_drafts::finish_workspace_secret(&mut drafts.write(),false)}else{None};onnavigate.call(next.unwrap_or(mochiba_webui_settings_core::navigation::Route::Page(page.into())));}}}
            };
        }
        if let Some(record) = existing {
            let can_manage = record.metadata.owner == CredentialOwner::User(principal.actor_id)
                || (principal.is_admin && record.metadata.owner == CredentialOwner::Server);
            return rsx! {mochiba_webui_settings_core::record_page::DetailPage{title:record.metadata.label.clone(),page:page.to_owned(),id:record.metadata.id.clone(),can_edit:can_manage,onnavigate,fields:vec![("Ownership".to_owned(),if record.metadata.owner==CredentialOwner::Server{"Shareable · server owned"}else{"Personal"}.into()),("Status".to_owned(),if record.metadata.is_active{"Active"}else{"Retired"}.into()),("Value version".to_owned(),record.version.to_string()),("Purpose".to_owned(),purpose_label(&record)) ],
                ul{class:"settings-list",CredentialRow{client,principal,record,ongrants:move |id|onnavigate.call(mochiba_webui_settings_core::navigation::Route::GrantRecord{page:page.to_owned(),id}),onedit:move |row:CredentialRecord|onnavigate.call(mochiba_webui_settings_core::navigation::Route::EditRecord{page:page.to_owned(),id:row.metadata.id}),ondone:move |()|records.restart()}}
            }};
        }
    }
    rsx! {div{class:"settings-heading",h2{"{title}"}button{class:"primary",onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Record{page:page.to_owned(),id:"new".to_owned()}),if general_secrets{"Add secret"}else{"Add AI credential"}}}
        p{if general_secrets{"Secrets for runtime services. Values stay private; grants control use."}else{"API keys and subscription logins, bound to a provider."}}
        match &*records.read_unchecked(){None=>rsx!{p{"Loading credentials…"}},Some(Err(error))=>rsx!{Notice{message:error.to_string()}button{onclick:move |_|records.restart(),"Retry"}},Some(Ok(rows))=>rsx!{
            if !rows.iter().any(|r|is_visible(r,general_secrets)){p{class:"settings-empty","No credentials available."}}
            ul{class:"settings-list",for row in rows.iter().filter(|r|is_visible(r,general_secrets)){mochiba_webui_settings_core::record_page::RecordLink{title:row.metadata.label.clone(),subtitle:format!("{} · {}",if row.metadata.owner==CredentialOwner::Server{"Shareable"}else{"Personal"},if row.metadata.is_active{"Active"}else{"Retired"}),badge:if general_secrets { delivery_badge(row) } else { None },route:mochiba_webui_settings_core::navigation::Route::Record{page:page.to_owned(),id:row.metadata.id.clone()},onnavigate}}}
        }}
    }
}
#[component]
fn CredentialRow(
    client: Client,
    principal: Principal,
    record: CredentialRecord,
    onedit: EventHandler<CredentialRecord>,
    ongrants: EventHandler<String>,
    ondone: EventHandler<()>,
) -> Element {
    let mut pending = use_signal(|| false);
    let mut message = use_signal(String::new);
    let can_manage = record.metadata.owner == CredentialOwner::User(principal.actor_id)
        || (principal.is_admin && record.metadata.owner == CredentialOwner::Server);
    let edit = record.clone();
    let toggle = record.clone();
    let grant = record.clone();
    rsx! {
        li { class:"settings-row credential-actions",
            div {
                Notice { message:message() }
                if principal.is_admin && grant.metadata.owner==CredentialOwner::Server {
                    button{onclick:move |_|ongrants.call(grant.metadata.id.clone()),"Manage use grants"}
                }
            }
            if can_manage {
                div { class:"settings-actions",
                    button { disabled:pending(), onclick:move |_| onedit.call(edit.clone()), "Replace value" }
                    button { disabled:pending(), onclick:move |_| {
                        pending.set(true); let client=client.clone(); let record=toggle.clone();
                        spawn(async move { let result=client.credential_active(&record.metadata.id,&Revision{expected_revision:Some(record.revision),value:!record.metadata.is_active}).await;
                            pending.set(false); match result { Ok(_) => ondone.call(()), Err(error)=>message.set(error.to_string()) }
                        });
                    }, if record.metadata.is_active { "Retire" } else { "Activate" } }
                }
            }
        }
    }
}

fn is_visible(record: &CredentialRecord, general_secrets: bool) -> bool {
    if record.metadata.ai.is_some() {
        return !general_secrets;
    }
    if record.metadata.allowed_deliveries.is_empty() {
        return general_secrets;
    }
    record.metadata.allowed_deliveries.iter().any(|delivery| {
        let is_ai = delivery.purpose == gatehouse_wire::CredentialPurpose::HarnessAuthFile
            || (delivery.purpose == gatehouse_wire::CredentialPurpose::HarnessEnvironment
                && delivery.recipient == "provider");
        if general_secrets { !is_ai } else { is_ai }
    })
}

#[cfg(test)]
mod tests;

fn delivery_badge(record: &CredentialRecord) -> Option<(String, String)> {
    let deliveries = &record.metadata.allowed_deliveries;
    if deliveries
        .iter()
        .any(|d| d.purpose == gatehouse_wire::CredentialPurpose::EgressInjection)
    {
        return Some(("Egress Injected".into(), "verdict-injected".into()));
    }
    if deliveries
        .iter()
        .any(|d| d.purpose == gatehouse_wire::CredentialPurpose::GitSshProxy)
    {
        return Some(("Git SSH Proxy".into(), "verdict-git-ssh".into()));
    }
    if deliveries.iter().any(|d| {
        d.purpose == gatehouse_wire::CredentialPurpose::HarnessEnvironment
            && d.recipient == "harness"
    }) {
        return Some(("Direct Env (Legacy)".into(), "verdict-denied".into()));
    }
    None
}

fn purpose_label(record: &CredentialRecord) -> String {
    if let Some(git) = &record.metadata.git {
        let mut lines = vec![format!(
            "Git {}\n{}",
            if git.kind == gatehouse_wire::GitCredentialKind::HttpsToken {
                "HTTPS token"
            } else {
                "SSH key"
            },
            git.repository
        )];
        for delivery in &record.metadata.allowed_deliveries {
            if delivery.purpose == gatehouse_wire::CredentialPurpose::GitSshProxy {
                lines.push(format!("Git SSH Proxy: {}", delivery.recipient));
            }
        }
        return lines.join("\n");
    }
    record.metadata.ai.as_ref().map_or_else(
        || {
            record
                .metadata
                .allowed_deliveries
                .iter()
                .map(|delivery| {
                    let prefix = match delivery.purpose {
                        gatehouse_wire::CredentialPurpose::EgressInjection => {
                            "Egress Injected".to_owned()
                        }
                        gatehouse_wire::CredentialPurpose::GitSshProxy => {
                            "Git SSH Proxy".to_owned()
                        }
                        gatehouse_wire::CredentialPurpose::HarnessEnvironment
                            if delivery.recipient == "harness" =>
                        {
                            "Direct Env (Legacy)".to_owned()
                        }
                        _ => mochiba_webui_settings_core::record_page::label(&delivery.purpose),
                    };
                    format!("{prefix}: {}", delivery.recipient)
                })
                .collect::<Vec<_>>()
                .join("\n")
        },
        |ai| mochiba_webui_settings_core::ai_credential_scope::label(ai.kind).to_owned(),
    )
}
