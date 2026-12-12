use crate::profile_form::ProfileForm;
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Profile};
use gatehouse_wire::{
    ApprovalPolicy, ExecutionTarget, HarnessKind, ProfileId, SessionAction, SessionIdentity,
};
use mochiba_webui_settings_core::shared::Notice;

#[component]
pub fn Profiles(
    client: Client,
    is_admin: bool,
    route: mochiba_webui_settings_core::navigation::Route,
    onnavigate: EventHandler<mochiba_webui_settings_core::navigation::Route>,
) -> Element {
    let api = client.clone();
    let mut profiles = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });

    if let mochiba_webui_settings_core::navigation::Route::ViewProfile(id) = route {
        return match &*profiles.read_unchecked() {
            Some(Ok(rows)) => match rows.iter().find(|r| r.value.id == id) {
                Some(row) => {
                    rsx! {crate::profile_details::ProfileDetails{client:client.clone(),profile:row.value.clone(),revision:row.revision,is_admin,onnavigate:move |next|{profiles.restart();onnavigate.call(next);}}}
                }
                None => rsx! {Notice{message:"Profile unavailable.".to_owned()}},
            },
            Some(Err(error)) => rsx! {Notice{message:error.to_string()}},
            None => rsx! {p{role:"status","Loading profile…"}},
        };
    }
    if !matches!(
        route,
        mochiba_webui_settings_core::navigation::Route::Page(_)
    ) {
        return rsx! {
            div {class:"settings-heading",h2 {if route==mochiba_webui_settings_core::navigation::Route::NewProfile {"New profile"}else{"Edit profile"}}
                button {onclick:move |_|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("profiles".to_owned())),"Back to profiles"}
            }
            if !is_admin {Notice {message:"Administrator access is required to edit profiles.".to_owned()}}
            else if route==mochiba_webui_settings_core::navigation::Route::NewProfile {
                for slot in ["new"] {ProfileForm {key:"{slot}",draft_key:slot.to_owned(),client:client.clone(),record:new_profile(),ondone:move |()|{profiles.clear();profiles.restart();onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("profiles".to_owned()));},oncancel:move |()|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("profiles".to_owned()))}}
            } else {
                match &*profiles.read_unchecked() {
                    None=>rsx!{p {"Loading profile…"}},
                    Some(Err(error))=>rsx!{Notice {message:error.to_string()}button {onclick:move |_|profiles.restart(),"Retry"}},
                    Some(Ok(rows))=>rsx!{for record in rows.iter().filter(|record|route==mochiba_webui_settings_core::navigation::Route::EditProfile(record.value.id)) {
                        ProfileForm {key:"{record.id}",draft_key:record.id.clone(),client:client.clone(),record:record.clone(),ondone:move |()|{profiles.clear();profiles.restart();onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("profiles".to_owned()));},oncancel:move |()|onnavigate.call(mochiba_webui_settings_core::navigation::Route::Page("profiles".to_owned()))}
                    } if !rows.iter().any(|record|route==mochiba_webui_settings_core::navigation::Route::EditProfile(record.value.id)){Notice {message:"This profile is unavailable or you no longer have access.".to_owned()}}}
                }
            }
        };
    }
    rsx! {
        div { class: "settings-heading", h2 { "Profiles" }
            if is_admin { button { class:"primary", onclick:move |_| onnavigate.call(mochiba_webui_settings_core::navigation::Route::NewProfile), "New profile" } }
        }
        p { "Execution, permissions, and workspace access for new sessions." }
        match &*profiles.read_unchecked() {
            None => rsx!{p{"Loading profiles…"}},
            Some(Err(error)) => rsx!{Notice{message:error.to_string()}button{onclick:move |_|profiles.restart(),"Retry"}},
            Some(Ok(rows)) => rsx!{ul{class:"settings-list",for row in rows {mochiba_webui_settings_core::record_page::RecordLink{title:row.value.name.clone(),subtitle:format!("{} · {} sessions\n{}",row.value.harnesses.iter().map(|kind|format!("{kind:?}")).collect::<Vec<_>>().join(", "),row.value.max_sessions,if row.value.enabled{"Enabled"}else{"Disabled"}),route:mochiba_webui_settings_core::navigation::Route::ViewProfile(row.value.id),onnavigate}}}}

        }
    }
}
fn new_profile() -> Document<Profile> {
    let id = ProfileId::new();
    Document {
        id: id.to_string(),
        revision: 0,
        value: Profile {
            id,
            name: String::new(),
            harnesses: [
                HarnessKind::Claude,
                HarnessKind::Codex,
                HarnessKind::OpenCode,
            ]
            .into(),
            workspace_roots: vec!["/workspace".to_owned()],
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            runtime: gatehouse_wire::RuntimeConstraints::default(),
            enabled: true,
            max_sessions: 4,
            allowed_actions: [
                SessionAction::Start,
                SessionAction::Interrupt,
                SessionAction::Observe,
                SessionAction::SendInput,
                SessionAction::RespondApproval,
                SessionAction::Terminate,
                SessionAction::BrowseFiles,
                SessionAction::CreateFiles,
                SessionAction::WriteFiles,
                SessionAction::DeleteFiles,
                SessionAction::Terminal,
            ]
            .into(),
            approval_policies: [ApprovalPolicy::OnRequest, ApprovalPolicy::FullAccess].into(),
            skill_ids: std::collections::BTreeSet::default(),
            secret_bindings: Vec::new(),
            tunnel_ids: std::collections::BTreeSet::default(),
            assets: vec![],
            agent_tools: gatehouse_wire::AgentToolPolicy::default(),
            allowed_mcp_server_ids: std::collections::BTreeSet::default(),
            acp_agent_ids: std::collections::BTreeSet::default(),
        },
    }
}
