use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Revision, Team, TeamRecord};
use gatehouse_wire::RequestId;
use std::collections::BTreeSet;

#[component]
pub fn Teams(
    client: Client,
    principal: Principal,
    route: mochiba_webui_settings_core::navigation::Route,
    onnavigate: EventHandler<mochiba_webui_settings_core::navigation::Route>,
) -> Element {
    let api = client.clone();
    let mut teams = use_resource(move || {
        let api = api.clone();
        async move { api.teams().await }
    });
    let fresh = use_signal(|| TeamRecord {
        revision: 0,
        team: Team {
            id: RequestId::new().to_string(),
            name: String::new(),
            members: BTreeSet::new(),
            is_active: true,
        },
    });
    if let Some(id) = mochiba_webui_settings_core::record_page::selected_id(&route) {
        let row = if id == "new" {
            Some(fresh())
        } else {
            teams
                .read_unchecked()
                .as_ref()
                .and_then(|v| v.as_ref().ok())
                .and_then(|rows| rows.iter().find(|r| r.team.id == id))
                .cloned()
        };
        let Some(row) = row else {
            return rsx! {p{role:"status",if teams.read_unchecked().is_none(){"Loading team…"}else{"Team unavailable."}}};
        };
        if mochiba_webui_settings_core::record_page::is_editing(&route) {
            if !principal.is_admin {
                return rsx! {p{role:"alert","Administrator access is required to manage teams."}};
            }
            return rsx! {div{key:"{id}",h2{if id=="new"{"New team"}else{"Edit team"}}TeamForm{client,record:row,ondone:move |()|{teams.restart();onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("teams".to_owned()));},oncancel:move |()|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("teams".to_owned()))}}};
        }
        return rsx! {mochiba_webui_settings_core::record_page::DetailPage{title:row.team.name.clone(),page:"teams".to_owned(),id:row.team.id.clone(),can_edit:principal.is_admin,onnavigate,fields:vec![("Status".to_owned(),if row.team.is_active{"Active"}else{"Inactive · credential grants paused"}.into()),("Members".to_owned(),row.team.members.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))]}};
    }
    rsx! {div{class:"settings-heading",h2{"Teams"}if principal.is_admin{button{class:"primary",onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Record{page:"teams".to_owned(),id:"new".to_owned()}),"New team"}}}p{"Teams share credential access through explicit grants. Membership does not grant server administration."}
        match &*teams.read_unchecked(){None=>rsx!{p{"Loading teams…"}},Some(Err(error))=>rsx!{p{role:"alert","{error}"}button{onclick:move |_|teams.restart(),"Retry"}},Some(Ok(rows))=>rsx!{if rows.is_empty(){p{class:"settings-empty","No teams available."}}ul{class:"settings-list",for row in rows{mochiba_webui_settings_core::record_page::RecordLink{title:row.team.name.clone(),subtitle:format!("{} members · {}",row.team.members.len(),if row.team.is_active{"Active"}else{"Inactive"}),route:mochiba_webui_settings_core::navigation::Route::Record{page:"teams".to_owned(),id:row.team.id.clone()},onnavigate}}}}}
        if principal.is_admin {
            crate::audit::CredentialAuditSection { client }
        }
    }
}
#[component]
fn TeamForm(
    client: Client,
    record: TeamRecord,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let key = if record.revision == 0 {
        "new".to_owned()
    } else {
        record.team.id.clone()
    };
    let cached = drafts.peek().teams.get(&key).cloned();
    let initial = use_hook(move || {
        cached.unwrap_or_else(
            || mochiba_webui_settings_core::management_drafts::TeamDraft {
                baseline: record.team.clone(),
                record,
            },
        )
    });
    let record = initial.record;
    let baseline = initial.baseline;
    let original = record.team.clone();
    let mut value = use_signal(move || original);
    let cache_key = key.clone();
    let source = record.clone();
    let comparison = baseline.clone();
    use_effect(move || {
        let mut record = source.clone();
        record.team = value();
        drafts.write().teams.insert(
            cache_key.clone(),
            mochiba_webui_settings_core::management_drafts::TeamDraft {
                record,
                baseline: comparison.clone(),
            },
        );
    });
    let cancel_key = key.clone();
    let api = client.clone();
    let mut users = use_resource(move || {
        let api = api.clone();
        async move {
            api.catalog_all::<mochiba_webui_settings_core::shared::UserSummary>("users")
                .await
        }
    });
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    rsx! {form{onsubmit:move |event|{event.prevent_default();if busy(){return;}let api=client.clone();let team=value();let revision=record.revision;let save_key=key.clone();busy.set(true);spawn(async move{let result=if revision==0{api.create_team(&team).await}else{api.update_team(&Revision{expected_revision:Some(revision),value:team}).await};match result{Ok(_)=>{drafts.write().teams.remove(&save_key);ondone.call(());},Err(e)=>error.set(e.to_string())}busy.set(false);});},
        fieldset{class:"management-fields full",disabled:busy(),
            label{class:"full","Team name" input{aria_label:"Team name",required:true,maxlength:256,value:value.read().name.clone(),oninput:move |e|value.write().name=e.value()}}
            fieldset{class:"full",legend{"Members"}match &*users.read_unchecked(){None=>rsx!{p{"Loading users…"}},Some(Err(e))=>rsx!{p{role:"alert","{e}"}button{r#type:"button",onclick:move |_|users.restart(),"Retry users"}},Some(Ok(rows))=>rsx!{
                if rows.is_empty(){p{"No users available."}}
                for row in rows{label{class:"check",input{r#type:"checkbox",disabled:!row.value.enabled&&!value.read().members.contains(&row.value.principal.actor_id),checked:value.read().members.contains(&row.value.principal.actor_id),onchange:{let id=row.value.principal.actor_id;move |e|{if e.checked(){value.write().members.insert(id);}else{value.write().members.remove(&id);}}}}"{row.value.username}" if !row.value.enabled{" (disabled)"}}}
            }}}
            label{class:"check full",input{r#type:"checkbox",checked:value.read().is_active,onchange:move |e|value.write().is_active=e.checked()}"Active"}
            p{class:"full muted","Deactivating a team revokes leases and stops active sessions without an alternate grant. Previously delivered values cannot be recalled."}
        }
        div{class:"full settings-actions",button{class:"primary",r#type:"submit",disabled:busy(),"Save team"}mochiba_webui_settings_core::shared::CancelEdit{dirty:value()!=baseline,disabled:busy(),oncancel:move |()|{drafts.write().teams.remove(&cancel_key);oncancel.call(());}}}
        mochiba_webui_settings_core::shared::Notice{message:error()}
    }}
}
