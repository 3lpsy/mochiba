use gatehouse_webui_api::{Machine, Profile};
use gatehouse_wire::{HarnessKind, ProfileId};

/// Unified agent picker entry representing either a built-in harness or a profile-allowlisted ACP agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AgentOption {
    pub value: String,
    pub label: String,
}

/// Formats a built-in harness kind for display in the unified agent selector and context strip.
pub(crate) fn harness_display_label(kind: HarnessKind) -> &'static str {
    match kind {
        HarnessKind::Claude => "Claude",
        HarnessKind::Codex => "Codex",
        HarnessKind::OpenCode => "OpenCode",
        HarnessKind::Antigravity => "Antigravity",
        HarnessKind::Acp => "ACP",
    }
}

/// Resolves the advertised display label for an ACP agent on non-revoked machines for `profile_id`.
pub(crate) fn advertised_acp_label(
    profile_id: Option<ProfileId>,
    machines: &[Machine],
    agent_id: &str,
) -> String {
    let found = machines.iter().find_map(|machine| {
        if machine.is_revoked || profile_id.is_some_and(|id| machine.profile_id != id) {
            return None;
        }
        machine
            .acp_agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .map(|agent| agent.label.as_str())
    });
    match found {
        Some(label) if !label.trim().is_empty() => format!("{label} (ACP)"),
        _ => format!("{agent_id} (ACP)"),
    }
}

/// Builds the unified agent dropdown options for a profile and its enrolled machines.
pub(crate) fn unified_agent_options(profile: &Profile, machines: &[Machine]) -> Vec<AgentOption> {
    let mut options = Vec::new();
    for kind in &profile.harnesses {
        if *kind != HarnessKind::Acp {
            options.push(AgentOption {
                value: kind.to_string(),
                label: harness_display_label(*kind).to_owned(),
            });
        }
    }
    if profile.harnesses.contains(&HarnessKind::Acp) {
        for id in &profile.acp_agent_ids {
            options.push(AgentOption {
                value: format!("acp:{id}"),
                label: advertised_acp_label(Some(profile.id), machines, id),
            });
        }
    }
    options
}

/// Encodes `(harness, acp_agent_id)` into the unified agent selector value.
pub(crate) fn encode_agent_value(harness: &str, acp_agent_id: &str) -> String {
    if harness == "acp" && !acp_agent_id.is_empty() {
        format!("acp:{acp_agent_id}")
    } else {
        harness.to_owned()
    }
}

/// Decodes a unified agent selector value back into `(harness, acp_agent_id)`.
pub(crate) fn decode_agent_value(value: &str) -> (String, String) {
    if let Some(id) = value.strip_prefix("acp:") {
        ("acp".to_owned(), id.to_owned())
    } else {
        (value.to_owned(), String::new())
    }
}

/// Returns a reconciled `(harness, acp_agent_id)` pair when the current selection is invalid for `profile`.
pub(crate) fn reconcile_agent_selection(
    profile: &Profile,
    harness: &str,
    acp_agent_id: &str,
) -> Option<(String, String)> {
    let is_valid = if harness == "acp" {
        profile.harnesses.contains(&HarnessKind::Acp)
            && !acp_agent_id.is_empty()
            && profile.acp_agent_ids.contains(acp_agent_id)
    } else {
        acp_agent_id.is_empty()
            && harness
                .parse::<HarnessKind>()
                .is_ok_and(|kind| kind != HarnessKind::Acp && profile.harnesses.contains(&kind))
    };
    if is_valid {
        return None;
    }
    if let Some(first_builtin) = profile
        .harnesses
        .iter()
        .find(|kind| **kind != HarnessKind::Acp)
    {
        return Some((first_builtin.to_string(), String::new()));
    }
    if profile.harnesses.contains(&HarnessKind::Acp)
        && let Some(first_acp) = profile.acp_agent_ids.first()
    {
        return Some(("acp".to_owned(), first_acp.clone()));
    }
    None
}

/// Formats the selected agent label for the launch context summary strip.
pub(crate) fn format_agent_display(
    harness: &str,
    acp_agent_id: &str,
    profile_id: Option<ProfileId>,
    machines: &[Machine],
) -> String {
    if harness == "acp" && !acp_agent_id.is_empty() {
        return advertised_acp_label(profile_id, machines, acp_agent_id);
    }
    harness.parse::<HarnessKind>().map_or_else(
        |_| harness.to_owned(),
        |k| harness_display_label(k).to_owned(),
    )
}
