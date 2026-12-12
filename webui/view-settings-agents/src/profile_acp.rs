use std::collections::BTreeMap;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Machine, Profile};
use gatehouse_wire::{HarnessKind, is_valid_acp_agent_id};

/// Validates profile ACP allowlist requirements when `HarnessKind::Acp` is enabled.
pub(crate) fn ensure_profile_acp(profile: &Profile) -> Result<(), (&'static str, String)> {
    if profile.harnesses.contains(&HarnessKind::Acp) && profile.acp_agent_ids.is_empty() {
        return Err((
            "harnesses",
            "Select or enter at least one allowed ACP agent when Generic ACP is enabled.".into(),
        ));
    }
    for id in &profile.acp_agent_ids {
        if !is_valid_acp_agent_id(id) {
            return Err((
                "harnesses",
                format!("ACP agent ID '{id}' must be a lowercase ASCII slug."),
            ));
        }
    }
    Ok(())
}

#[component]
pub(crate) fn ProfileAcpAgents(client: Client, mut value: Signal<Profile>) -> Element {
    let api = client.clone();
    let machines = use_resource(move || {
        let api = api.clone();
        async move { api.catalog_all::<Machine>("machines").await }
    });
    let mut manual_slug = use_signal(String::new);
    let mut slug_error = use_signal(String::new);

    let profile_id = value.read().id;
    let mut advertised: BTreeMap<String, String> = BTreeMap::new();
    if let Some(Ok(rows)) = &*machines.read_unchecked() {
        for row in rows {
            if row.value.profile_id == profile_id && !row.value.is_revoked {
                for agent in &row.value.acp_agents {
                    advertised
                        .entry(agent.id.clone())
                        .or_insert_with(|| agent.label.clone());
                }
            }
        }
    }

    let custom_ids: Vec<String> = value
        .read()
        .acp_agent_ids
        .iter()
        .filter(|id| !advertised.contains_key(*id))
        .cloned()
        .collect();

    rsx! {
        div { class: "full secret-binding",
            strong { "Allowed ACP agents" }
            p { class: "field-help",
                "Generic ACP requires at least one allowlisted agent ID. Agents advertised by orchestrators enrolled to this profile appear below."
            }
            div { class: "choice-list",
                for (id, label) in &advertised {
                    {
                        let agent_id = id.clone();
                        let checked = value.read().acp_agent_ids.contains(&agent_id);
                        rsx! {
                            label { class: "check choice-row", key: "acp-{id}",
                                input {
                                    r#type: "checkbox",
                                    checked,
                                    onchange: move |event: FormEvent| {
                                        if event.checked() {
                                            value.write().acp_agent_ids.insert(agent_id.clone());
                                        } else {
                                            value.write().acp_agent_ids.remove(&agent_id);
                                        }
                                    },
                                }
                                span {
                                    "{label} ({id})"
                                    small { "Advertised by an enrolled orchestrator" }
                                }
                            }
                        }
                    }
                }
                for id in custom_ids {
                    {
                        let agent_id = id.clone();
                        rsx! {
                            label { class: "check choice-row", key: "acp-custom-{id}",
                                input {
                                    r#type: "checkbox",
                                    checked: true,
                                    onchange: move |event: FormEvent| {
                                        if !event.checked() {
                                            value.write().acp_agent_ids.remove(&agent_id);
                                        }
                                    },
                                }
                                span {
                                    "{id}"
                                    small { "Pre-allowed slug (not currently advertised by an online orchestrator)" }
                                }
                            }
                        }
                    }
                }
            }
            if advertised.is_empty() && value.read().acp_agent_ids.is_empty() {
                p { class: "field-help",
                    "No enrolled orchestrator currently advertises ACP agents. Pre-allow a slug below before connecting one."
                }
            }
            div { class: "fields-grid",
                label {
                    "Pre-allow ACP agent slug"
                    input {
                        aria_label: "Pre-allow ACP agent slug",
                        value: "{manual_slug()}",
                        placeholder: "cursor",
                        oninput: move |event| {
                            manual_slug.set(event.value());
                            slug_error.set(String::new());
                        },
                    }
                }
                div { class: "settings-actions",
                    button {
                        r#type: "button",
                        onclick: move |_| {
                            let slug = manual_slug().trim().to_owned();
                            if !is_valid_acp_agent_id(&slug) {
                                slug_error.set(
                                    "Enter a valid lowercase ASCII slug (a-z, 0-9, -, _)."
                                        .into(),
                                );
                                return;
                            }
                            value.write().acp_agent_ids.insert(slug);
                            manual_slug.set(String::new());
                            slug_error.set(String::new());
                        },
                        "Add ACP agent"
                    }
                }
            }
            if !slug_error().is_empty() {
                p { class: "settings-error", role: "alert", "{slug_error()}" }
            }
        }
    }
}
