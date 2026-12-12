use super::model::Options;
use dioxus::prelude::*;
use gatehouse_workspace::{
    AcquisitionRoute, Durability, PlacementPolicy, Workspace, WorkspaceSource,
};
#[component]
pub(super) fn SourceFields(
    mut value: Signal<Workspace>,
    options: Options,
    locked: bool,
    draft_key: String,
    client: gatehouse_webui_api::Client,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ManagementDrafts>>();
    let current = value();
    let folder = matches!(current.source, WorkspaceSource::LocalDirectory { .. });
    let machines: Vec<_> = options
        .machines
        .iter()
        .filter(|row| {
            !row.value.is_revoked && current.allowed_profiles.contains(&row.value.profile_id)
        })
        .cloned()
        .collect();
    let selected_machine = match &current.placement {
        PlacementPolicy::Orchestrator { machine_id } => machine_id.clone(),
        _ => String::new(),
    };
    let shared_storages: std::collections::BTreeSet<String> = machines
        .iter()
        .flat_map(|row| row.value.shared_storage_ids.iter().cloned())
        .collect();
    let default_shared_storage = shared_storages.first().cloned().unwrap_or_default();
    let shared_list_hint = if shared_storages.is_empty() {
        "No compatible orchestrator advertises a shared storage root yet. Definitions can be saved before attachment.".to_owned()
    } else {
        format!(
            "Mounted on compatible orchestrators: {}",
            shared_storages
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let choices = machines
        .iter()
        .map(|row| {
            let name = options
                .profiles
                .iter()
                .find(|p| p.value.id == row.value.profile_id)
                .map_or("Unavailable profile", |p| p.value.name.as_str());
            (
                row.value.id.clone(),
                format!(
                    "{name} · {}{}",
                    &row.value.id[row.value.id.len().saturating_sub(8)..],
                    if row.value.is_draining {
                        " · Draining"
                    } else {
                        ""
                    }
                ),
            )
        })
        .collect::<Vec<_>>();
    rsx! {
    if let WorkspaceSource::Git{repository,reference,credential_id,acquisition,ssh_known_hosts,ca_pem}=&current.source{
    p{class:"full field-help","Clone an HTTPS or SSH repository into a managed workspace. Future sessions reuse its checkout."}
    label{class:"full","Repository URL" input{r#type:"text",aria_label:"Workspace repository URL",disabled:locked,value:repository.clone(),placeholder:"https://git.example.com/team/project.git or ssh://git@git.example.com/team/project.git",oninput:move |event|if let WorkspaceSource::Git{repository,credential_id,ssh_known_hosts,ca_pem,..}=&mut value.write().source{let next=event.value();if next.trim().starts_with("ssh://"){*ca_pem=None;}else{*ssh_known_hosts=None;}*repository=next;*credential_id=None;}}}
    label{class:"full","Branch, tag, or commit" input{disabled:locked,value:reference.clone(),oninput:move |event|if let WorkspaceSource::Git{reference,..}=&mut value.write().source{*reference=event.value();}}small{"Use HEAD for the default branch."}}
    if repository.trim().starts_with("ssh://") {
        label{class:"full","Pinned SSH known_hosts" textarea{disabled:locked,rows:3,value:ssh_known_hosts.clone().unwrap_or_default(),placeholder:"git.example.com ssh-ed25519 AAAA...",oninput:move |event|if let WorkspaceSource::Git{ssh_known_hosts,..}=&mut value.write().source{let text=event.value();*ssh_known_hosts=(!text.trim().is_empty()).then_some(text);}}small{"OpenSSH known_hosts lines without wildcards. Required unless pinned by an administrator on the executing service."}}
    } else {
        label{class:"full","Custom HTTPS CA PEM (optional)" textarea{disabled:locked,rows:4,value:ca_pem.clone().unwrap_or_default(),placeholder:"-----BEGIN CERTIFICATE-----",oninput:move |event|if let WorkspaceSource::Git{ca_pem,..}=&mut value.write().source{let text=event.value();*ca_pem=(!text.trim().is_empty()).then_some(text);}}small{"Optional public PEM bundle (1 to 16 certificates, max 64 KiB) for private HTTPS Git servers."}}
    }
    label{class:"full","Git secret" select{disabled:locked,value:credential_id.clone().unwrap_or_default(),onchange:move |event|if let WorkspaceSource::Git{credential_id,..}=&mut value.write().source{*credential_id=(!event.value().is_empty()).then(||event.value());},option{value:"",selected:credential_id.is_none(),"Anonymous"}
    for secret in options.credentials.iter().filter(|row|super::model::is_credential_allowed(&current,row)){option{value:secret.metadata.id.clone(),selected:credential_id.as_ref()==Some(&secret.metadata.id),"{secret.metadata.label}"}}
    if let Some(id)=credential_id && !options.credentials.iter().any(|row|row.metadata.id==*id&&super::model::is_credential_allowed(&current,row)){option{value:id.clone(),selected:true,disabled:true,"Current secret unavailable"}}
    }small{"Only repository-scoped service secrets allowed for every selected profile appear here."}}
    if !locked {button{class:"full",r#type:"button",disabled:current.allowed_profiles.is_empty()||gatehouse_wire::canonical_git_repository(repository).is_err(),onclick:move |_|{
        if let WorkspaceSource::Git{repository,..}=&value().source {
            drafts.write().workspace_secret=Some(mochiba_webui_settings_core::management_drafts::WorkspaceSecretReturn{key:draft_key.clone(),repository:repository.clone(),profiles:value().allowed_profiles,credential_id:None});
            let _ = mochiba_webui_settings_core::navigation::navigate(&mochiba_webui_settings_core::navigation::Route::Record{page:"secrets".into(),id:"new".into()});
        }
    },"Create Git secret"}}
    label{class:"full","Acquire through" select{aria_label:"Git acquisition route",disabled:locked,value:if *acquisition==AcquisitionRoute::Gatehouse{"gatehouse"}else{"orchestrator"},onchange:move |event|if let WorkspaceSource::Git{acquisition,..}=&mut value.write().source{*acquisition=if event.value()=="gatehouse"{AcquisitionRoute::Gatehouse}else{AcquisitionRoute::Orchestrator};},option{value:"orchestrator",selected:*acquisition==AcquisitionRoute::Orchestrator,"Orchestrator"}option{value:"gatehouse",selected:*acquisition==AcquisitionRoute::Gatehouse,"Gatehouse"}}small{"Acquire through a service that can reach the repository. Git credentials stay with that service."}}
    super::git_status::GitStatus{client:client.clone(),value:current.clone(),saved:locked}
    label{class:"full","File lifetime" select{disabled:locked,value:if current.durability==Durability::Scratch{"scratch"}else{"persistent"},onchange:move |event|value.write().durability=if event.value()=="scratch"{Durability::Scratch}else{Durability::Persistent},option{value:"persistent",selected:current.durability==Durability::Persistent,"Keep for future sessions"}option{value:"scratch",selected:current.durability==Durability::Scratch,"Scratch"}}}
    }else if folder{
    p{class:"full field-help","Use a folder already on an orchestrator. Gatehouse does not own or delete these files."}
    }else{p{class:"full field-help",if current.durability==Durability::Scratch{"Start with empty files. Keep the workspace later if you want to reuse it."}else{"Start with empty files and keep them for future sessions."}}}
    if folder&&current.allowed_profiles.is_empty(){p{class:"full field-help","Choose allowed profiles below to see compatible orchestrators."}}
    if folder{label{class:"full","Orchestrator" select{disabled:locked,value:selected_machine.clone(),onchange:move |event|{let id=event.value();value.write().placement=PlacementPolicy::Orchestrator{machine_id:id.clone()};if let WorkspaceSource::LocalDirectory{machine_id,..}=&mut value.write().source{*machine_id=id;}},option{value:"",disabled:true,"Choose an orchestrator"}for (id,label) in &choices{option{value:id.clone(),selected:*id==selected_machine,"{label}"}}if !selected_machine.is_empty()&&!choices.iter().any(|(id,_)|*id==selected_machine){option{value:selected_machine.clone(),selected:true,disabled:true,"Current orchestrator unavailable"}}}}
    if let WorkspaceSource::LocalDirectory{path,..}=&current.source{label{class:"full","Folder" input{disabled:locked,value:path.clone(),placeholder:"/srv/project",oninput:move |event|if let WorkspaceSource::LocalDirectory{path,..}=&mut value.write().source{*path=event.value();}}small{"Must be inside a workspace root allowed by the orchestrator's profile."}}}}
    details{class:"full workspace-section",summary{"Placement"}
    PlacementFields{value,folder,locked,selected_machine,choices,shared_storages,default_shared_storage,shared_list_hint}
    p{class:"field-help","A saved definition does not imply shared files across orchestrators unless placed on configured shared storage."}
    }
    }
}

#[component]
#[allow(clippy::too_many_arguments)]
fn PlacementFields(
    mut value: Signal<Workspace>,
    folder: bool,
    locked: bool,
    selected_machine: String,
    choices: Vec<(String, String)>,
    shared_storages: std::collections::BTreeSet<String>,
    default_shared_storage: String,
    shared_list_hint: String,
) -> Element {
    let current = value();
    rsx! {
        if folder {
            p{"Runs on the orchestrator selected above. Files stay in that folder."}
        } else {
            label{"Where can this run?" select{
                disabled:locked,
                value:match current.placement{
                    PlacementPolicy::Orchestrator{..}=>"specific",
                    PlacementPolicy::SharedStorage{..}=>"shared",
                    PlacementPolicy::Eligible{..}=>"eligible",
                },
                onchange:move |event|{
                    let shared_default=default_shared_storage.clone();
                    value.write().placement=match event.value().as_str(){
                        "specific"=>PlacementPolicy::Orchestrator{machine_id:String::new()},
                        "shared"=>PlacementPolicy::SharedStorage{storage_id:shared_default},
                        _=>PlacementPolicy::Eligible{machine_ids:std::collections::BTreeSet::default()},
                    };
                },
                option{value:"eligible",selected:matches!(current.placement,PlacementPolicy::Eligible{..}),"Any compatible orchestrator"}
                option{value:"specific",selected:matches!(current.placement,PlacementPolicy::Orchestrator{..}),"Choose an orchestrator"}
                option{value:"shared",selected:matches!(current.placement,PlacementPolicy::SharedStorage{..}),"Shared storage"}
            }}
            if matches!(current.placement,PlacementPolicy::Orchestrator{..}){
                label{"Orchestrator" select{
                    disabled:locked,
                    value:selected_machine.clone(),
                    onchange:move |event|value.write().placement=PlacementPolicy::Orchestrator{machine_id:event.value()},
                    option{value:"",disabled:true,"Choose an orchestrator"}
                    for (id,label) in &choices{option{value:id.clone(),selected:*id==selected_machine,"{label}"}}
                    if !selected_machine.is_empty()&&!choices.iter().any(|(id,_)|*id==selected_machine){option{value:selected_machine.clone(),selected:true,disabled:true,"Current orchestrator unavailable"}}
                }}
            }
            if let PlacementPolicy::SharedStorage{storage_id}=&current.placement{
                label{"Shared storage ID"
                    input{
                        disabled:locked,
                        list:"workspace-shared-storage-ids",
                        value:storage_id.clone(),
                        placeholder:"team-nfs",
                        oninput:move |event|value.write().placement=PlacementPolicy::SharedStorage{storage_id:event.value()}
                    }
                    small{"{shared_list_hint}"}
                }
                datalist{id:"workspace-shared-storage-ids",for id in &shared_storages{option{value:id.clone()}}}
            }
        }
    }
}
