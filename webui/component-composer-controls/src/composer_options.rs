use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, ApprovalPolicy, Effort, HarnessCommand, SessionId};
use mochiba_webui_component_icons::{Glyph, Icon};

#[component]
pub fn ComposerOptions(
    client: Client,
    actor: ActorId,
    session: Option<SessionId>,
    harness: String,
    policies: Vec<ApprovalPolicy>,
    mut plan: Signal<bool>,
    mut selected: Signal<Option<ApprovalPolicy>>,
    model: String,
    state: crate::session_controls::Controls,
) -> Element {
    let harness = if session.is_some() {
        (state.harness)()
    } else {
        harness
    };
    let current = if session.is_some() {
        (state.policy)()
    } else {
        selected().or_else(|| crate::session_launch::default_policy(policies.iter().copied()))
    };
    let allowed = if session.is_some() {
        (state.allowed_policies)()
    } else {
        policies
    };
    let supported = (state.supported_policies)();
    let is_full_access_granted = allowed.contains(&ApprovalPolicy::FullAccess);
    let full_access_help = full_access_help(is_full_access_granted, session.is_some());
    let mut choices = Vec::new();
    for policy in allowed {
        if session.is_some() && !supported.contains(&policy) {
            continue;
        }
        if session.is_none() && policy == ApprovalPolicy::Auto {
            continue;
        }
        if !choices.iter().any(|candidate| {
            permission_label(*candidate, &harness) == permission_label(policy, &harness)
        }) {
            choices.push(policy);
        }
    }
    if let Some(policy) = current
        && !choices.contains(&policy)
    {
        if let Some(equivalent) = choices.iter_mut().find(|candidate| {
            permission_label(**candidate, &harness) == permission_label(policy, &harness)
        }) {
            *equivalent = policy;
        } else {
            choices.push(policy);
        }
    }
    let is_full_access_listed = choices.contains(&ApprovalPolicy::FullAccess);
    let efforts = state
        .model_efforts
        .read()
        .get(&model)
        .cloned()
        .unwrap_or_default();
    let can_effort = session.is_some() && (state.is_loaded)() && !efforts.is_empty();
    let can_policy = session.is_none() || ((state.is_loaded)() && !supported.is_empty());
    let busy = state.pending.read().is_some();
    let is_plan = if session.is_some() {
        (state.is_plan)()
    } else {
        plan()
    };
    let is_plan_supported = (session.is_none() || (state.is_plan_supported)())
        && (harness != "claude"
            || !matches!(
                current,
                Some(ApprovalPolicy::Untrusted | ApprovalPolicy::Never)
            ));
    let plan_client = client.clone();
    let effort_client = client.clone();
    rsx! { div {class:"composer-options",
        if is_plan_supported || is_plan {
            button { r#type:"button",class:"plan-toggle",aria_label:"Plan mode",aria_pressed:is_plan.to_string(),disabled:busy || (session.is_some() && (!(state.is_loaded)() || (state.is_active)())),
                title:"Plan the next change",onclick:move |_| {if let Some(id)=session {crate::session_controls::send(plan_client.clone(),actor,id,HarnessCommand::SetPlanMode{enabled:!is_plan},state);} else { plan.set(!is_plan); }},
                Icon{kind:Glyph::Context} "Plan mode"
            }
        }
        label {class:"permission-picker effort-control",Icon{kind:Glyph::Effort} span{"Effort"}
            select{aria_label:"Effort",disabled:!can_effort||busy,value:(state.effort)().map_or("",Effort::as_str),
                onchange:move |event|{if let Some(id)=session{let effort=serde_json::from_value::<Effort>(serde_json::Value::String(event.value())).ok();crate::session_controls::send(effort_client.clone(),actor,id,HarnessCommand::SelectEffort{effort},state);}},
                option{value:"","Agent default"}
                for effort in efforts {option{value:effort.as_str(),"{effort_label(effort)}"}}
            }Icon{kind:Glyph::Chevron}
        }
        label {class:"permission-picker",Icon{kind:Glyph::Permissions} span{"Permissions"}
            select{aria_label:"Permissions",disabled:!can_policy||busy||(is_plan && harness=="claude"),value:current.map_or("",policy_value),
                onchange:move |event|{if let Some(policy)=parse_policy(&event.value()){if let Some(id)=session{crate::session_controls::send(client.clone(),actor,id,HarnessCommand::SetApprovalPolicy{policy},state);}else{selected.set(Some(policy));}}},
                if !is_full_access_listed {option{value:"full_access",disabled:true,title:full_access_help,"Full Access (unavailable)"}}
                for policy in choices {option{value:policy_value(policy),selected:current==Some(policy),"{permission_label(policy,&harness)}"}}
            }Icon{kind:Glyph::Chevron}
        }
        div{class:"control-help",button{r#type:"button","popovertarget":"composer-control-help",aria_label:"About session options",title:"About session options",Icon{kind:Glyph::Info} "About these controls"}
            div{id:"composer-control-help",class:"shell-popover control-popover","popover":"auto",role:"note",
                p{if session.is_none(){"The agent reports available effort settings after the session starts."}else if !can_effort{"This model does not report adjustable effort settings."}else{"Effort changes apply to your next message."}}
                if !is_full_access_listed {p{"{full_access_help}"}}
                p{if !can_policy{"This connection does not support changing permissions during a session."}else{"Permissions are limited by your profile. Codex applies changes to the next message. Full Access skips agent approval prompts within the runtime’s access limits."}}
            }
        }
    }}
}
pub fn policy_value(policy: ApprovalPolicy) -> &'static str {
    match policy {
        ApprovalPolicy::Untrusted => "untrusted",
        ApprovalPolicy::OnRequest => "on_request",
        ApprovalPolicy::OnFailure => "on_failure",
        ApprovalPolicy::Never => "never",
        ApprovalPolicy::Auto => "auto",
        ApprovalPolicy::FullAccess => "full_access",
    }
}
fn parse_policy(value: &str) -> Option<ApprovalPolicy> {
    serde_json::from_value(serde_json::Value::String(value.into())).ok()
}
pub fn permission_label(policy: ApprovalPolicy, harness: &str) -> &'static str {
    match (harness, policy) {
        (_, ApprovalPolicy::Auto) => "Auto",
        (_, ApprovalPolicy::FullAccess) => "Full Access",
        ("claude" | "antigravity" | "acp", ApprovalPolicy::Untrusted | ApprovalPolicy::Never)
        | ("opencode", ApprovalPolicy::Never) => "Deny unapproved actions",
        ("codex", ApprovalPolicy::Never) => "Never ask",
        ("codex", ApprovalPolicy::Untrusted) => "Ask for untrusted actions",
        _ => "Ask when needed",
    }
}
fn effort_label(effort: Effort) -> &'static str {
    match effort {
        Effort::None => "None",
        Effort::Minimal => "Minimal",
        Effort::Low => "Low",
        Effort::Medium => "Medium",
        Effort::High => "High",
        Effort::Xhigh => "Extra high",
        Effort::Max => "Max",
    }
}

fn full_access_help(is_granted: bool, is_session: bool) -> &'static str {
    match (is_granted, is_session) {
        (false, true) => {
            "Full Access requires a profile grant when the session starts. Enable it in the profile and start a new session."
        }
        (false, false) => "Enable Full Access in this profile’s allowed approval policies.",
        _ => {
            "This connection does not report support for changing to Full Access during a session."
        }
    }
}
