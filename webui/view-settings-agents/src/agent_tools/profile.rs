use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile, runtime_backend_label, worker_provisioner_label};
use gatehouse_wire::{AgentToolKind, AgentToolPolicy, EnsureValid};
use mochiba_webui_settings_core::shared::Notice;

use super::labels::{
    approval_ceiling_value, parse_approval_ceiling, parse_scope, scope_value, tool_label,
};
use super::limits::ProfileAgentToolLimits;

/// Validates profile agent-tool limits and target ceilings before saving.
pub(crate) fn ensure_agent_tools_policy(
    policy: &AgentToolPolicy,
) -> Result<(), (&'static str, String)> {
    policy
        .ensure_valid()
        .map_err(|errors| ("agent_tools", errors.to_string()))
}

#[component]
pub(crate) fn ProfileAgentTools(client: Client, mut value: Signal<Profile>) -> Element {
    let profiles_api = client.clone();
    let mut profiles = use_resource(move || {
        let api = profiles_api.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });
    let templates_api = client;
    let mut templates = use_resource(move || {
        let api = templates_api.clone();
        async move { api.worker_templates().await }
    });

    let policy = value.read().agent_tools.clone();
    let enabled = policy.enabled;

    rsx! {
        div { class: "agent-tools-profile-tab",
            h3 { "Mochiba MCP tool bridge" }
            p { class: "muted", "Deny-by-default capability ceiling for sessions using this profile. Running sessions may only narrow these limits." }

            label { class: "check",
                input {
                    r#type: "checkbox",
                    checked: enabled,
                    onchange: move |e| value.write().agent_tools.enabled = e.checked(),
                }
                span { "Enable Mochiba MCP tool bridge" }
            }

            fieldset { class: "choice-list", disabled: !enabled,
                legend { "Allowed tools" }
                for kind in AgentToolKind::ALL {
                    label { class: "check choice-row", key: "{kind.mcp_name()}",
                        input {
                            r#type: "checkbox",
                            checked: policy.allowed_tools.contains(&kind),
                            onchange: move |e| {
                                if e.checked() {
                                    value.write().agent_tools.allowed_tools.insert(kind);
                                } else {
                                    value.write().agent_tools.allowed_tools.remove(&kind);
                                }
                            },
                        }
                        span {
                            "{tool_label(kind)}"
                            small { "{kind.mcp_name()}" }
                        }
                    }
                }
            }

            div { class: "fields-grid",
                label { "Cross-session scope"
                    select {
                        aria_label: "Cross-session scope",
                        disabled: !enabled,
                        value: scope_value(policy.cross_session_scope),
                        onchange: move |e| {
                            value.write().agent_tools.cross_session_scope = parse_scope(&e.value());
                        },
                        option { value: "none", "None" }
                        option { value: "children_only", "Children only" }
                        option { value: "same_owner_same_profile", "Same owner, same profile" }
                        option { value: "same_owner_any_profile", "Same owner, any allowed profile" }
                    }
                }
                label { "Max child approval policy"
                    select {
                        aria_label: "Max child approval policy",
                        disabled: !enabled,
                        value: approval_ceiling_value(policy.max_child_approval_policy),
                        onchange: move |e| {
                            value.write().agent_tools.max_child_approval_policy =
                                parse_approval_ceiling(&e.value());
                        },
                        option { value: "", "Inherit parent ceiling" }
                        option { value: "never", "Deny unapproved actions" }
                        option { value: "untrusted", "Untrusted" }
                        option { value: "on_request", "On request" }
                        option { value: "on_failure", "On failure" }
                        option { value: "auto", "Auto" }
                        option { value: "full_access", "Full Access" }
                    }
                }
            }

            label { class: "check",
                input {
                    r#type: "checkbox",
                    disabled: !enabled,
                    checked: policy.allow_explicit_grants,
                    onchange: move |e| value.write().agent_tools.allow_explicit_grants = e.checked(),
                }
                span { "Allow live explicit cross-session grants" }
            }

            fieldset { class: "choice-list", disabled: !enabled,
                legend { "Allowed spawn target profiles" }
                match &*profiles.read_unchecked() {
                    Some(Ok(rows)) if rows.is_empty() => rsx! { p { class: "muted", "No profiles available." } },
                    Some(Ok(rows)) => rsx! {
                        for row in rows {
                            label { class: "check choice-row", key: "{row.id}",
                                input {
                                    r#type: "checkbox",
                                    checked: policy.allowed_target_profiles.contains(&row.value.id),
                                    onchange: {
                                        let id = row.value.id;
                                        move |e| {
                                            if e.checked() {
                                                value.write().agent_tools.allowed_target_profiles.insert(id);
                                            } else {
                                                value.write().agent_tools.allowed_target_profiles.remove(&id);
                                            }
                                        }
                                    },
                                }
                                span {
                                    "{row.value.name}"
                                    small { "{row.id}" }
                                }
                            }
                        }
                    },
                    Some(Err(err)) => rsx! {
                        Notice { message: err.to_string() }
                        button { r#type: "button", onclick: move |_| profiles.restart(), "Retry profiles" }
                    },
                    None => rsx! { p { class: "muted", "Loading profiles..." } },
                }
            }

            fieldset { class: "choice-list", disabled: !enabled,
                legend { "Allowed JIT orchestrator templates" }
                match &*templates.read_unchecked() {
                    Some(Ok(rows)) if rows.is_empty() => rsx! { p { class: "muted", "No worker templates configured." } },
                    Some(Ok(rows)) => rsx! {
                        for tpl in rows {
                            label { class: "check choice-row", key: "{tpl.id}",
                                input {
                                    r#type: "checkbox",
                                    checked: policy.allowed_worker_templates.contains(&tpl.id),
                                    onchange: {
                                        let id = tpl.id.clone();
                                        move |e| {
                                            if e.checked() {
                                                value.write().agent_tools.allowed_worker_templates.insert(id.clone());
                                            } else {
                                                value.write().agent_tools.allowed_worker_templates.remove(&id);
                                            }
                                        }
                                    },
                                }
                                span {
                                    "{tpl.id}"
                                    small {
                                        if let Some(rt) = tpl.runtime_backend {
                                            "{worker_provisioner_label(tpl)} · {runtime_backend_label(rt)} runtime"
                                        } else {
                                            "{worker_provisioner_label(tpl)}"
                                        }
                                    }
                                }
                            }
                        }
                    },
                    Some(Err(err)) => rsx! {
                        Notice { message: err.to_string() }
                        button { r#type: "button", onclick: move |_| templates.restart(), "Retry templates" }
                    },
                    None => rsx! { p { class: "muted", "Loading templates..." } },
                }
            }

            ProfileAgentToolLimits { value, enabled }
        }
    }
}
