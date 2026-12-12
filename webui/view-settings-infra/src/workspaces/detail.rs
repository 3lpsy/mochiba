use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Versioned};
use gatehouse_workspace::{
    Durability, PlacementPolicy, PromoteWorkspace, Workspace, WorkspaceSource,
};
use mochiba_webui_settings_core::navigation::Route;
#[component]
pub(super) fn WorkspaceDetail(
    client: Client,
    principal: Principal,
    row: Versioned<Workspace>,
    onnavigate: EventHandler<Route>,
    onchange: EventHandler<()>,
) -> Element {
    let value = &row.value;
    let managed = principal.is_admin || principal.actor_id == value.owner_id;
    let mut keeping = use_signal(|| false);
    let mut name = use_signal(|| value.label.clone());
    let mut busy = use_signal(|| false);
    let mut message = use_signal(String::new);
    let id = value.id.clone();
    let revision = row.revision;
    let api = client.clone();
    let mut profiles = use_resource(move || {
        let api = api.clone();
        async move {
            mochiba_webui_settings_core::shared::catalog::<gatehouse_webui_api::Profile>(
                &api, "profiles",
            )
            .await
        }
    });
    let placement_api = client.clone();
    let placement_id = value.id.clone();
    let mut actual = use_resource(move || {
        let api = placement_api.clone();
        let id = placement_id.clone();
        async move { api.workspace_placement(&id).await }
    });
    let names = match &*profiles.read_unchecked() {
        Some(Ok(profiles)) => value
            .allowed_profiles
            .iter()
            .map(|id| {
                profiles.iter().find(|p| p.value.id == *id).map_or_else(
                    || "Unavailable profile".to_owned(),
                    |p| p.value.name.clone(),
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
        _ => "Loading profiles…".into(),
    };
    let source = match &value.source {
        WorkspaceSource::Empty => "Empty files".into(),
        WorkspaceSource::Git {
            repository,
            reference,
            ssh_known_hosts,
            ca_pem,
            ..
        } => {
            let mut lines = vec![repository.clone(), reference.clone()];
            if ssh_known_hosts.is_some() {
                lines.push("SSH known_hosts pinned".into());
            }
            if ca_pem.is_some() {
                lines.push("Custom HTTPS CA configured".into());
            }
            lines.join("\n")
        }
        WorkspaceSource::LocalDirectory { path, .. } => path.clone(),
    };
    let placement = match &value.placement {
        PlacementPolicy::Orchestrator { .. } => "Selected orchestrator".to_owned(),
        PlacementPolicy::Eligible { machine_ids } if machine_ids.is_empty() => {
            "Any compatible orchestrator".to_owned()
        }
        PlacementPolicy::Eligible { .. } => "Selected compatible orchestrators".to_owned(),
        PlacementPolicy::SharedStorage { storage_id } => format!("Shared storage · {storage_id}"),
    };
    rsx! {mochiba_webui_settings_core::record_page::DetailPage{title:value.label.clone(),page:"workspaces",id:value.id.clone(),can_edit:managed,onnavigate,
          fields:vec![("Source".into(),source),("Files".into(),match value.durability{Durability::Scratch=>"Scratch",Durability::Persistent=>"Kept for future sessions",Durability::Borrowed=>"Existing folder · never deleted by Gatehouse"}.into()),("Placement".into(),placement),("Allowed profiles".into(),names),("Status".into(),if value.enabled{"Enabled"}else{"Disabled"}.into()),("Sharing".into(),format!("{} users · {} teams",value.access.users.len(),value.access.teams.len()))],
          section{class:"workspace-section",h3{"Physical placement"}
    match &*actual.read_unchecked(){None=>rsx!{p{role:"status","Loading placement…"}},Some(Err(failure))=>rsx!{p{role:"alert","Could not load the physical placement: {failure}"}button{onclick:move |_|actual.restart(),"Retry placement"}},Some(Ok(None))=>rsx!{p{"Not prepared yet. A compatible orchestrator is selected when the first session starts."}},Some(Ok(Some(placement)))=>rsx!{dl{class:"record-details",dt{"Orchestrator"}dd{"{placement.machine_id}"}if let Some(storage_id)=&placement.storage_id{dt{"Shared storage"}dd{"{storage_id}"}}dt{"Folder"}dd{"{placement.path}"}dt{"Generation"}dd{"{placement.generation}"}dt{"Commit"}dd{if let Some(commit)=&placement.checked_out_commit{"{commit}"}else{"No Git commit recorded"}}}button{onclick:move |_|actual.restart(),"Refresh placement"}}}
    }
    if matches!(value.source,WorkspaceSource::Git{..}){super::git_status::GitStatus{client:client.clone(),value:value.clone(),saved:true}}
          if matches!(&value.source,WorkspaceSource::Git{..}) && !value.id.starts_with("wt-"){super::NewWorktree {client:client.clone(),parent:value.id.clone(),profiles:value.allowed_profiles.iter().copied().collect::<Vec<_>>(),oncreated:move |_:String|onchange.call(())}}
          if matches!(&*profiles.read_unchecked(),Some(Err(_))){p{role:"alert","Profile names could not be loaded."}button{onclick:move |_|profiles.restart(),"Retry profiles"}}
          if value.durability==Durability::Scratch&&managed{button{id:"workspace-keep-trigger",class:"primary",onclick:move |_|keeping.set(true),"Keep workspace"}}
          details{class:"workspace-section",summary{"File transfer policy"}p{"Transfers between orchestrators are not connected yet."}dl{class:"record-details",dt{"Excludes"}dd{pre{{value.transfer.excludes.join("\n")}}}dt{"Maximum file"}dd{"{value.transfer.max_file_bytes} bytes"}dt{"Maximum snapshot"}dd{"{value.transfer.max_snapshot_bytes} bytes"}}}
          }
          if keeping(){div{class:"profile-duplicate-backdrop",onkeydown:move |event|{if event.key()==Key::Tab{event.prevent_default();let step=if event.modifiers().contains(Modifiers::SHIFT){-1}else{1};document::eval(&format!("const root=document.querySelector('.profile-duplicate-dialog');const fields=[...root.querySelectorAll('input:not(:disabled),button:not(:disabled)')];fields[(fields.indexOf(document.activeElement)+{step}+fields.length)%fields.length]?.focus()"));}
       if event.key()==Key::Escape&&!busy(){keeping.set(false);document::eval("document.getElementById('workspace-keep-trigger')?.focus()");}},section{class:"profile-duplicate-dialog",role:"dialog",aria_modal:true,aria_labelledby:"workspace-keep-title",h3{id:"workspace-keep-title","Keep workspace"}p{"Keep these files for future sessions. Existing sessions continue using the same workspace."}
          form{onsubmit:move |event|{event.prevent_default();if busy(){return;}
       if name().trim().is_empty(){message.set("Enter a workspace name.".into());return;}let api=client.clone();let id=id.clone();busy.set(true);spawn(async move{match api.promote_workspace(&id,&PromoteWorkspace{expected_revision:revision,label:name().trim().into()}).await{Ok(_)=>{keeping.set(false);onchange.call(());},Err(error)=>message.set(super::model::message(error))}busy.set(false);});},label{class:"full","Name" input{autofocus:true,value:name(),maxlength:128,disabled:busy(),oninput:move |event|name.set(event.value())}}
          mochiba_webui_settings_core::shared::Notice{message:message()}
          div{class:"settings-actions full",button{r#type:"button",disabled:busy(),onclick:move |_|{keeping.set(false);document::eval("document.getElementById('workspace-keep-trigger')?.focus()");},"Cancel"}button{r#type:"submit",class:"primary",disabled:busy(),if busy(){"Keeping…"}else{"Keep workspace"}}}}
          }}}
          }
}
