use super::targets::{
    decode_target, encode_target, explain, focus_trigger, format_target_label, switch_options,
    trap_focus,
};
use dioxus::prelude::*;
use gatehouse_webui_api::{
    AgentTarget, Client, ConfirmSwitch, Machine, Profile, SwitchPreview, SwitchRequest,
    TransferMode, TransferOptions,
};
use gatehouse_wire::{ProfileId, SessionId};
use mochiba_webui_component_icons::{Glyph, Icon};

#[component]
pub fn SwitchAgent(client: Client, session: SessionId, is_busy: bool) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        button{r#type:"button",class:"composer-option",disabled:is_busy,aria_label:"Switch agent",title:"Switch agent",onclick:move |_|open.set(true),Icon{kind:Glyph::Switch} span{class:"action-label","Switch agent"}}
        if open(){Dialog{client,session,onclose:move |()|{open.set(false);spawn(async move{gloo_timers::future::TimeoutFuture::new(0).await;focus_trigger();});}}}
    }
}
#[component]
fn Dialog(client: Client, session: SessionId, onclose: EventHandler<()>) -> Element {
    let requests = use_context::<mochiba_webui_provider_workbench::WorktreeRequests>();
    let reservation = use_resource(move || requests.reserve());
    let updates = use_context::<super::state::ConversationUpdates>();
    let mut harness = use_signal(String::new);
    let mut acp_agent_id = use_signal(String::new);
    let mut account = use_signal(String::new);
    let mut runtime_default = use_signal(|| false);
    let models = use_signal(Vec::<String>::new);
    let mut model = use_signal(String::new);
    let valid = use_signal(|| false);
    let refresh = use_signal(|| 0_u32);
    let mut custom = use_signal(|| false);
    let mut mode = use_signal(|| TransferMode::Recent);
    let mut budget = use_signal(|| "16384".to_owned());
    let mut note = use_signal(String::new);
    let mut preview = use_signal(|| None::<(SwitchRequest, SwitchPreview)>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let api = client.clone();
    let mut setup = use_resource(move || {
        let api = api.clone();
        async move {
            let conversation = api.conversation(session).await?;
            let profiles = api.catalog_all::<Profile>("profiles").await?;
            let profile = profiles
                .into_iter()
                .find(|p| p.value.id == conversation.profile_id)
                .ok_or(gatehouse_webui_api::ApiError::Unavailable)?;
            let accounts = api.provider_accounts().await?;
            let machines = api
                .catalog_all::<Machine>("machines")
                .await
                .map(|rows| rows.into_iter().map(|row| row.value).collect::<Vec<_>>())
                .unwrap_or_default();
            Ok::<_, gatehouse_webui_api::ApiError>((
                conversation,
                profile.value,
                accounts,
                machines,
            ))
        }
    });
    use_effect(move || {
        if harness.peek().is_empty()
            && let Some(Ok((conversation, profile, _, machines))) = setup.read().as_ref()
        {
            let active = conversation
                .children
                .iter()
                .find(|child| child.session_id == conversation.active_session_id);
            let options = switch_options(profile, machines);
            let active_val = active.map(|child| {
                encode_target(
                    &child.target.harness.to_string(),
                    child.target.acp_agent_id.as_deref().unwrap_or_default(),
                )
            });
            let first = options
                .iter()
                .find(|opt| active_val.as_deref() != Some(opt.value.as_str()))
                .or_else(|| options.first());
            if let Some(first) = first {
                let (next_h, next_acp) = decode_target(&first.value);
                harness.set(next_h);
                acp_agent_id.set(next_acp);
            }
        }
    });
    let profile_id: Option<ProfileId> = setup
        .read()
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .map(|(_, p, _, _)| p.id);
    let api = client.clone();
    let is_acp = harness() == "acp";
    let retained_default = setup
        .read()
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .is_some_and(|(conversation, _, _, _)| {
            conversation.children.iter().any(|child| {
                child.target.account_id.is_none()
                    && child.target.harness.to_string() == harness()
                    && child.target.acp_agent_id.as_deref().unwrap_or_default() == acp_agent_id()
                    && child.target.model.as_deref().unwrap_or_default() == model()
            })
        });
    let can_preview = reservation.read().is_some()
        && if is_acp {
            !acp_agent_id().is_empty()
        } else {
            valid() && (!account().is_empty() || retained_default)
        };
    let preview_account = preview
        .read()
        .as_ref()
        .and_then(|(_, plan)| plan.target.account_id.as_ref())
        .and_then(|id| {
            setup
                .read()
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .and_then(|(_, _, accounts, _)| {
                    accounts
                        .iter()
                        .find(|row| &row.value.id == id)
                        .map(|row| row.value.label.clone())
                })
        })
        .unwrap_or_else(|| {
            if is_acp {
                "Runtime / Vault credentials".to_owned()
            } else {
                "Previous runtime credentials".to_owned()
            }
        });
    let mut create_preview = move || {
        if busy() || !can_preview {
            return;
        }
        let Ok(kind) = harness().parse() else {
            error.set("Choose an agent.".into());
            return;
        };
        let Ok(max_input_tokens) = budget().parse::<u32>() else {
            error.set("Enter a whole-number context budget.".into());
            return;
        };
        if !(8192..=2_000_000).contains(&max_input_tokens) {
            error.set("Use a context budget from 8,192 to 2,000,000 tokens.".into());
            return;
        }
        let request = SwitchRequest {
            target: AgentTarget {
                harness: kind,
                acp_agent_id: is_acp.then_some(acp_agent_id()).filter(|id| !id.is_empty()),
                account_id: (!is_acp && !account().is_empty()).then_some(account()),
                model: (!model().is_empty()).then_some(model()),
            },
            transfer: TransferOptions {
                mode: mode(),
                max_input_tokens,
                reserve_tokens: 4096,
                handoff_note: note(),
            },
        };
        busy.set(true);
        error.set(String::new());
        let api = api.clone();
        spawn(async move {
            match api.preview_switch(session, &request).await {
                Ok(value) => preview.set(Some((request, value))),
                Err(failure) => error.set(explain(failure)),
            }
            busy.set(false);
        });
    };
    let confirm_client = client.clone();
    rsx! {
        style{{include_str!("switch.css")}}
        div{class:"agent-switch-backdrop",onclick:move |_|{if !busy(){onclose.call(());}},
            section{class:"agent-switch-dialog",tabindex:-1,onmounted:move |event|{spawn(async move{let _=event.set_focus(true).await;});},role:"dialog",aria_modal:"true",aria_label:"Switch agent",onclick:move |event|event.stop_propagation(),onkeydown:move |event|{if event.key()==Key::Escape&&!busy(){event.prevent_default();onclose.call(());}else if event.key()==Key::Tab{trap_focus(&event);}},
                h2{"Switch agent"}p{"Keep this workspace and conversation."}
                if let Some((request,plan))=preview(){
                    {
                        let target_label = setup
                            .read()
                            .as_ref()
                            .and_then(|r| r.as_ref().ok())
                            .map_or_else(
                                || format_target_label(&plan.target, None, &[]),
                                |(_, profile, _, machines)| {
                                    format_target_label(&plan.target, Some(profile), machines)
                                },
                            );
                        rsx! {
                            p{class:"switch-target",{format!("{} · {} · {}",target_label,preview_account,plan.target.model.as_deref().unwrap_or("Provider default"))}}
                        }
                    }
                    h3{if plan.retained_session_id.is_some(){"Resume a previous agent session"}else{"Start a new agent session"}}
                    p{if plan.retained_session_id.is_some(){"This agent keeps its native context. Only conversation history it has not seen is added."}else{"This agent receives the selected conversation history as new context."}}
                    dl{dt{"Permissions"}dd{{mochiba_webui_component_composer_controls::composer_options::permission_label(plan.effective_approval_policy,&plan.target.harness.to_string())}}dt{"Additional input estimate"}dd{"{plan.transfer.estimated_input_tokens} tokens"}dt{"History transfer"}dd{"{plan.transfer.included_entries} entries included · {plan.transfer.omitted_entries} omitted"}}
                    if plan.effective_approval_policy!=plan.active_approval_policy{p{class:"switch-permission-warning",role:"note",strong{"Permissions will change. "}if plan.retained_session_id.is_some(){"The previous agent keeps its own confirmed permissions. "}if plan.effective_approval_policy==gatehouse_wire::ApprovalPolicy::FullAccess{"Full Access skips approval prompts within runtime access limits."}else{"Review the target permissions before confirming."}}}
                    else if plan.effective_approval_policy==gatehouse_wire::ApprovalPolicy::FullAccess{p{class:"switch-notice","Full Access remains enabled. Approval prompts are skipped within runtime access limits."}}
                    if plan.transfer.omitted_entries>0{p{class:"switch-notice","Some earlier history will be omitted from the prompt. The full text archive remains in the workspace. Image pixels are not replayed."}}
                    p{class:"switch-notice","{plan.cost_notice} Estimates exclude retained native context, instructions, your next message, and output."}
                    details{summary{"Review transferred context"}pre{"{plan.transfer.context}"}}
                    div{class:"switch-actions",button{disabled:busy(),onclick:move |_|{preview.set(None);error.set(String::new());},"Back"}button{class:"primary",disabled:busy(),onclick:move |_|{if busy(){return;}busy.set(true);error.set(String::new());let api=confirm_client.clone();let request=ConfirmSwitch{request:request.clone(),preview_id:plan.preview_id.clone()};spawn(async move{match api.switch_agent(session,&request).await{Ok(value)=>{updates.accept(value);onclose.call(());},Err(failure)=>{error.set(explain(failure));preview.set(None);}}busy.set(false);});},if busy(){"Switching…"}else{"Confirm switch"}}}
                }else{
                    match setup.read().as_ref(){Some(Ok((conversation,profile,accounts,machines)))=>rsx!{fieldset{disabled:busy(),class:"switch-configuration",
                        if conversation.children.len()>1{details{summary{"Previous agents"}for child in conversation.children.iter().filter(|child|child.session_id!=conversation.active_session_id){button{r#type:"button",class:"previous-agent-choice",onclick:{let target=child.target.clone();move |_|{harness.set(target.harness.to_string());acp_agent_id.set(target.acp_agent_id.clone().unwrap_or_default());account.set(target.account_id.clone().unwrap_or_default());runtime_default.set(target.account_id.is_none());model.set(target.model.clone().unwrap_or_default());custom.set(target.model.is_some());}},"{format_target_label(&child.target, Some(profile), machines)} · "{child.target.account_id.as_ref().and_then(|id|accounts.iter().find(|row|&row.value.id==id).map(|row|row.value.label.as_str())).unwrap_or("Runtime credentials")}" · "{child.target.model.as_deref().unwrap_or("Provider default")}}}}}

                        label{"Agent" select{aria_label:"Switch to agent",value:encode_target(&harness(),&acp_agent_id()),onchange:move |event|{let (next_h,next_acp)=decode_target(&event.value());let next_is_acp=next_h=="acp";harness.set(next_h);acp_agent_id.set(next_acp);account.set(String::new());runtime_default.set(next_is_acp);model.set(String::new());},for opt in switch_options(profile,machines){option{key:"{opt.value}",value:opt.value.clone(),selected:encode_target(&harness(),&acp_agent_id())==opt.value,"{opt.label}"}}}}
                        if !is_acp {mochiba_webui_component_composer_controls::account_picker::AccountPicker{client:client.clone(),refresh,profile:profile_id,harness:harness(),selected:account,runtime_default,models,model,is_valid:valid}}
                        label{"Model" select{aria_label:"Switch to model",value:if custom(){"__custom__".to_owned()}else{model()},onchange:move |event|{custom.set(event.value()=="__custom__");model.set(if custom(){String::new()}else{event.value()});},option{value:"",selected:model().is_empty()&&!custom(),"Provider default"}for item in models(){option{value:item.clone(),selected:model()==item,"{item}"}}option{value:"__custom__",selected:custom(),"Custom model…"}}}
                        if custom(){label{"Model ID" input{aria_label:"Switch custom model",maxlength:256,value:model(),oninput:move |event|model.set(event.value())}}}
                        if !is_acp&&account().is_empty()&&!retained_default{p{class:"switch-notice","Choose an account for a new agent session. Runtime default can only resume an exact previous agent and model."}}
                        label{"Conversation history" select{aria_label:"History transfer",value:if mode()==TransferMode::Recent{"recent"}else{"full"},onchange:move |event|mode.set(if event.value()=="full"{TransferMode::Full}else{TransferMode::Recent}),option{value:"recent","Recent history within budget"}option{value:"full","Full history, or cancel if it will not fit"}}}
                        details{summary{"Context options"}label{"Context budget in tokens" input{r#type:"number",min:8192,max:2_000_000,value:budget(),oninput:move |event|budget.set(event.value())}}small{"History-transfer allowance only; reserves 4,096 tokens. Native context and your next message may exceed it."}label{"Handoff note" textarea{maxlength:4096,value:note(),oninput:move |event|note.set(event.value())}}}
                        div{class:"switch-actions",button{disabled:busy(),onclick:move |_|onclose.call(()),"Cancel"}button{class:"primary",disabled:busy()||!can_preview,onclick:move |_|create_preview(),if busy(){"Preparing preview…"}else if reservation.read().is_none(){"Waiting for workspace…"}else{"Review switch"}}}
                    }},Some(Err(failure))=>rsx!{p{class:"error","{failure}"}button{onclick:move |_|setup.restart(),"Retry"}button{onclick:move |_|onclose.call(()),"Close"}},None=>rsx!{p{role:"status","Loading agent options…"}}
                    }
                }
                if !error().is_empty(){p{class:"error",role:"alert","{error}"}}
            }
        }
    }
}
