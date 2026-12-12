use dioxus::prelude::*;
use gatehouse_webui_api::{AgentTarget, Machine, Profile};
use gatehouse_wire::HarnessKind;
use wasm_bindgen::JsCast;

pub(super) struct SwitchOption {
    pub value: String,
    pub label: String,
}

/// Lists built-in harnesses and profile-allowlisted ACP agents for the switch dialog.
pub(super) fn switch_options(profile: &Profile, machines: &[Machine]) -> Vec<SwitchOption> {
    let mut options = Vec::new();
    for kind in &profile.harnesses {
        if *kind != HarnessKind::Acp {
            options.push(SwitchOption {
                value: kind.to_string(),
                label: harness_label(*kind).to_owned(),
            });
        }
    }
    if profile.harnesses.contains(&HarnessKind::Acp) {
        for id in &profile.acp_agent_ids {
            options.push(SwitchOption {
                value: format!("acp:{id}"),
                label: acp_label(profile, machines, id),
            });
        }
    }
    options
}

pub(super) fn encode_target(harness: &str, acp_agent_id: &str) -> String {
    if harness == "acp" && !acp_agent_id.is_empty() {
        format!("acp:{acp_agent_id}")
    } else {
        harness.to_owned()
    }
}

pub(super) fn decode_target(value: &str) -> (String, String) {
    if let Some(id) = value.strip_prefix("acp:") {
        ("acp".to_owned(), id.to_owned())
    } else {
        (value.to_owned(), String::new())
    }
}

pub(super) fn format_target_label(
    target: &AgentTarget,
    profile: Option<&Profile>,
    machines: &[Machine],
) -> String {
    if target.harness == HarnessKind::Acp
        && let Some(id) = target.acp_agent_id.as_deref()
    {
        return match profile {
            Some(p) => acp_label(p, machines, id),
            None => format!("{id} (ACP)"),
        };
    }
    harness_label(target.harness).to_owned()
}

fn harness_label(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::Claude => "Claude",
        HarnessKind::Codex => "Codex",
        HarnessKind::OpenCode => "OpenCode",
        HarnessKind::Antigravity => "Antigravity",
        HarnessKind::Acp => "ACP",
    }
}

fn acp_label(profile: &Profile, machines: &[Machine], id: &str) -> String {
    let advertised = machines.iter().find_map(|machine| {
        if machine.is_revoked || machine.profile_id != profile.id {
            return None;
        }
        machine
            .acp_agents
            .iter()
            .find(|agent| agent.id == id)
            .map(|agent| agent.label.as_str())
    });
    match advertised {
        Some(label) if !label.trim().is_empty() => format!("{label} (ACP)"),
        _ => format!("{id} (ACP)"),
    }
}

pub(super) fn explain(error: gatehouse_webui_api::ApiError) -> String {
    match error {
        gatehouse_webui_api::ApiError::Conflict => {
            "The session changed or is still busy. Wait for its current turn, then review the switch again."
                .into()
        }
        gatehouse_webui_api::ApiError::Forbidden => {
            "This profile or account does not allow this switch. Check agent access and workspace file permissions."
                .into()
        }
        other => other.to_string(),
    }
}

pub(super) fn trap_focus(event: &KeyboardEvent) {
    let Some(document) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let Ok(nodes) = document.query_selector_all(
        ".agent-switch-dialog button:not([disabled]),.agent-switch-dialog select,.agent-switch-dialog input,.agent-switch-dialog textarea,.agent-switch-dialog summary",
    ) else {
        return;
    };
    let nodes = (0..nodes.length())
        .filter_map(|index| nodes.item(index))
        .filter_map(|node| node.dyn_into::<web_sys::HtmlElement>().ok())
        .filter(|node| node.offset_width() > 0 && node.offset_height() > 0)
        .collect::<Vec<_>>();
    let count = nodes.len();
    if count == 0 {
        return;
    }
    let active = document.active_element();
    let index = (0..count).find(|i| {
        nodes.get(*i).is_some_and(|node| {
            active
                .as_ref()
                .is_some_and(|active| node.is_same_node(Some(active)))
        })
    });
    let next = if event.modifiers().shift() {
        index.filter(|i| *i > 0).map_or(count - 1, |i| i - 1)
    } else {
        index.map_or(0, |i| (i + 1) % count)
    };
    if let Some(element) = nodes.get(next) {
        event.prevent_default();
        let _ = element.focus();
    }
}

pub(super) fn focus_trigger() {
    if let Some(element) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| {
            d.query_selector("button[aria-label='Switch agent']")
                .ok()
                .flatten()
        })
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = element.focus();
    }
}
