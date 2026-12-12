use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, Profile, Revision};
use gatehouse_wire::{ApprovalPolicy, HarnessKind, SessionAction};
use mochiba_webui_settings_core::shared::Notice;

#[component]
pub(crate) fn ProfileForm(
    client: Client,
    record: Document<Profile>,
    draft_key: String,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let mut drafts = use_context::<Signal<mochiba_webui_settings_core::ProfileDrafts>>();
    let cached = drafts.peek().0.get(&draft_key).cloned();
    let initial = use_hook(move || {
        cached.unwrap_or_else(
            || mochiba_webui_settings_core::profile_drafts::ProfileDraft {
                roots: record.value.workspace_roots.join("\n"),
                baseline: record.value.clone(),
                record,
            },
        )
    });
    let comparison = initial.baseline;
    let record = initial.record;
    let original = record.value.clone();
    let mut value = use_signal(move || original);
    let mut roots = use_signal(move || initial.roots);
    let mut discarding = use_signal(|| false);
    let comparison_roots = comparison.workspace_roots.join("\n");
    let dirty_baseline = comparison.clone();
    let dirty_roots = comparison_roots.clone();
    let is_dirty = use_memo(move || value() != dirty_baseline || roots() != dirty_roots);
    let cache_key = draft_key.clone();
    let baseline = record.clone();
    use_effect(move || {
        let mut record = baseline.clone();
        record.value = value();
        drafts.write().0.insert(
            cache_key.clone(),
            mochiba_webui_settings_core::profile_drafts::ProfileDraft {
                record,
                baseline: comparison.clone(),
                roots: roots(),
            },
        );
    });
    let save_key = draft_key.clone();
    let discard_key = draft_key.clone();
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut tab = use_signal(|| "harnesses");
    let skills_client = client.clone();
    let secrets_client = client.clone();
    let agent_tools_client = client.clone();
    let mcp_client = client.clone();
    let acp_client = client.clone();
    rsx! {form{class:"profile-form",onsubmit:move |e|{e.prevent_default();if busy(){return;}let mut profile=value();profile.workspace_roots=roots().lines().map(str::trim).filter(|v|!v.is_empty()).map(str::to_owned).collect();if profile.name.trim().is_empty()||profile.workspace_roots.is_empty()||profile.harnesses.is_empty()||profile.approval_policies.is_empty()||!profile.allowed_actions.contains(&SessionAction::Start){error.set("Provide a name, workspace root, harness, approval policy, and Start sessions permission.".into());return;}
    if let Err((target_tab, message)) = crate::profile_acp::ensure_profile_acp(&profile){tab.set(target_tab);error.set(message);return;}
    if let Err((target_tab, message)) = super::profile_runtime::ensure_runtime_settings(&profile.execution, &profile.runtime.network){tab.set(target_tab);error.set(message.into());return;}
    if let Err((target_tab, message)) = crate::agent_tools::ensure_agent_tools_policy(&profile.agent_tools){tab.set(target_tab);error.set(message);return;}let api=client.clone();let save_key=save_key.clone();busy.set(true);spawn(async move{match api.put_profile(&Revision{expected_revision:(record.revision>0).then_some(record.revision),value:profile}).await{Ok(_)=>{drafts.write().0.remove(&save_key);ondone.call(());},Err(e)=>error.set(e.to_string())}busy.set(false);});},
            fieldset {class:"full profile-fields",disabled:busy(),
            label{"Profile name" input{aria_label:"Profile name",value:value.read().name.clone(),required:true,maxlength:256,oninput:move |e|value.write().name=e.value()}}
            label{"Maximum sessions" input{r#type:"number",min:1,max:64,value:"{value.read().max_sessions}",oninput:move |e|{if let Ok(n)=e.value().parse(){value.write().max_sessions=n;}}}}
            label{class:"full","Workspace roots, one per line" textarea{aria_label:"Workspace roots",value:roots(),required:true,oninput:move |e|roots.set(e.value())}}
            div{class:"full profile-tabs",role:"tablist",aria_label:"Profile configuration",onkeydown:move |event:KeyboardEvent|{
                let tabs=["harnesses","approvals","permissions","execution","network","skills","secrets","mcp_servers","agent_tools"];
                let index=tabs.iter().position(|id|*id==tab()).unwrap_or(0);
                let next=match event.key(){Key::ArrowRight=>Some((index+1)%tabs.len()),Key::ArrowLeft=>Some((index+tabs.len()-1)%tabs.len()),Key::Home=>Some(0),Key::End=>Some(tabs.len()-1),_=>None};
                if let Some(next)=next{event.prevent_default();tab.set(tabs[next]);document::eval(&format!("document.getElementById('profile-tab-{}')?.focus()",tabs[next]));}
            },
                for (id,label) in [("harnesses","Harnesses"),("approvals","Approval Policies"),("permissions","Session Permissions"),("execution","Execution Target"),("network","Network Access"),("skills","Skills"),("secrets","Secrets"),("mcp_servers","MCP Servers"),("agent_tools","Agent tools")] {
                    button{r#type:"button",id:"profile-tab-{id}",role:"tab",tabindex:if tab()==id{0}else{-1},aria_selected:tab()==id,aria_controls:"profile-panel-{id}",class:if tab()==id{"active"}else{""},onclick:move |_|tab.set(id),"{label}"}
                }
            }
            fieldset{class:"full choice-list profile-panel",id:"profile-panel-harnesses",role:"tabpanel",aria_labelledby:"profile-tab-harnesses",hidden:tab()!="harnesses",legend{"Allowed harnesses"}for (kind,label) in [(HarnessKind::Claude,"Claude"),(HarnessKind::Codex,"Codex"),(HarnessKind::OpenCode,"OpenCode"),(HarnessKind::Antigravity,"Antigravity"),(HarnessKind::Acp,"Generic ACP")] {label{class:"check",input{r#type:"checkbox",checked:value.read().harnesses.contains(&kind),onchange:move |e|{if e.checked(){value.write().harnesses.insert(kind);}else{value.write().harnesses.remove(&kind);}}}"{label}"}}if value.read().harnesses.contains(&HarnessKind::Acp){crate::profile_acp::ProfileAcpAgents{client:acp_client,value}}}
            fieldset{class:"full choice-list profile-panel",id:"profile-panel-approvals",role:"tabpanel",aria_labelledby:"profile-tab-approvals",hidden:tab()!="approvals",legend{"Allowed approval policies"}for (kind,label) in [(ApprovalPolicy::Untrusted,"Untrusted"),(ApprovalPolicy::OnRequest,"On request"),(ApprovalPolicy::OnFailure,"On failure"),(ApprovalPolicy::Never,"Deny unapproved actions"),(ApprovalPolicy::Auto,"Auto"),(ApprovalPolicy::FullAccess,"Full Access")] {label{class:"check",input{r#type:"checkbox",checked:value.read().approval_policies.contains(&kind),onchange:move |e|{if e.checked(){value.write().approval_policies.insert(kind);}else{value.write().approval_policies.remove(&kind);}}}"{label}"}}}
            fieldset{class:"full choice-list profile-panel",id:"profile-panel-permissions",role:"tabpanel",aria_labelledby:"profile-tab-permissions",hidden:tab()!="permissions",legend{"Session permissions"}for (kind,label) in [(SessionAction::Start,"Start sessions"),(SessionAction::Observe,"View sessions"),(SessionAction::SendInput,"Send messages"),(SessionAction::RespondApproval,"Respond to approvals"),(SessionAction::Interrupt,"Interrupt turns"),(SessionAction::Terminate,"Stop sessions"),(SessionAction::BrowseFiles,"Browse files"),(SessionAction::CreateFiles,"Create files"),(SessionAction::WriteFiles,"Edit files"),(SessionAction::DeleteFiles,"Delete files"),(SessionAction::Terminal,"Use terminal")] {label{class:"check",input{r#type:"checkbox",checked:value.read().allowed_actions.contains(&kind),onchange:move |e|{if e.checked(){value.write().allowed_actions.insert(kind);}else{value.write().allowed_actions.remove(&kind);}}}"{label}"}}}
            div{class:"full profile-panel fields-grid",id:"profile-panel-execution",role:"tabpanel",aria_labelledby:"profile-tab-execution",hidden:tab()!="execution",super::profile_runtime::ExecutionFields{value}}
            div{class:"full profile-panel fields-grid",id:"profile-panel-network",role:"tabpanel",aria_labelledby:"profile-tab-network",hidden:tab()!="network",super::profile_runtime::NetworkFields{value}mochiba_webui_view_settings_infra::NetworkBindings{client:client.clone(),value}}
            div{class:"full profile-panel",id:"profile-panel-skills",role:"tabpanel",aria_labelledby:"profile-tab-skills",hidden:tab()!="skills",crate::skills::ProfileSkills{client:skills_client,value}}
            div{class:"full profile-panel",id:"profile-panel-secrets",role:"tabpanel",aria_labelledby:"profile-tab-secrets",hidden:tab()!="secrets",crate::secrets::ProfileSecrets{client:secrets_client,value}}
            div{class:"full profile-panel",id:"profile-panel-mcp_servers",role:"tabpanel",aria_labelledby:"profile-tab-mcp_servers",hidden:tab()!="mcp_servers",mochiba_webui_view_settings_infra::ProfileMcpServers{client:mcp_client,value}}
            div{class:"full profile-panel",id:"profile-panel-agent_tools",role:"tabpanel",aria_labelledby:"profile-tab-agent_tools",hidden:tab()!="agent_tools",crate::agent_tools::ProfileAgentTools{client:agent_tools_client,value}}
            label{class:"check full",input{r#type:"checkbox",checked:value.read().enabled,onchange:move |e|value.write().enabled=e.checked()}"Enabled for new sessions"}
            }
            div{class:"full",Notice{message:error()}p{class:"muted","Changes apply to new sessions. Unsaved edits are kept while you navigate this tab."}div{class:"settings-actions",button{class:"primary",r#type:"submit",disabled:busy(),"Save profile"}button{r#type:"button",disabled:busy(),onclick:move |_|{if is_dirty(){discarding.set(true);}else{drafts.write().0.remove(&draft_key);oncancel.call(());}},"Cancel"}}}
        }
        if discarding(){div {class:"discard-confirm",role:"alert",p {"Discard unsaved profile changes?"}
            button {onclick:move |_|{drafts.write().0.remove(&discard_key);oncancel.call(());},"Discard changes"}
            button {onclick:move |_|discarding.set(false),"Keep editing"}
        }}
        }
}
