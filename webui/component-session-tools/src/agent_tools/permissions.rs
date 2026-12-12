use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, SessionAgentToolsView};
use gatehouse_wire::{AgentToolKind, SessionAgentToolOverride, SessionId};

use super::format::{approval_label, build_narrowing_override, scope_label, tool_short_label};

#[component]
pub(super) fn PermissionsSection(
    client: Client,
    session: SessionId,
    view: SessionAgentToolsView,
    is_runtime_available: bool,
    onupdated: EventHandler<()>,
) -> Element {
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);

    let ceiling = view.profile_policy.clone();
    let effective = view.effective_policy.clone();
    let max_depth = view.lineage.inherited_max_spawn_depth;

    let apply_patch = move |patch: SessionAgentToolOverride| {
        if busy() {
            return;
        }
        busy.set(true);
        error.set(String::new());
        let api = client.clone();
        spawn(async move {
            match api.update_session_agent_tools(session, &patch).await {
                Ok(_) => onupdated.call(()),
                Err(err) => error.set(err.to_string()),
            }
            busy.set(false);
        });
    };

    let mut disable_patch = view.session_override.clone().unwrap_or_default();
    disable_patch.enabled = Some(false);
    let reset_patch = SessionAgentToolOverride::default();

    rsx! {
        section { class: "at-section", aria_label: "Effective policy and limits",
            div { class: "at-section-head",
                h3 { "Policy & limits" }
                if is_runtime_available && ceiling.enabled {
                    div { class: "at-inline-controls",
                        if effective.enabled {
                            button {
                                r#type: "button",
                                disabled: busy(),
                                onclick: {
                                    let mut apply = apply_patch.clone();
                                    let patch = disable_patch.clone();
                                    move |_| apply(patch.clone())
                                },
                                "Disable on session"
                            }
                        }
                        if view.session_override.is_some() {
                            button {
                                r#type: "button",
                                disabled: busy(),
                                onclick: {
                                    let mut apply = apply_patch.clone();
                                    let patch = reset_patch.clone();
                                    move |_| apply(patch.clone())
                                },
                                "Reset override"
                            }
                        }
                    }
                }
            }

            div { class: "at-metrics",
                div { class: "at-metric",
                    span { "Spawn depth" }
                    strong { "{view.lineage.spawn_depth} / {max_depth}" }
                }
                div { class: "at-metric",
                    span { "Active children" }
                    strong { "{view.active_children} / {effective.limits.max_active_children}" }
                }
                div { class: "at-metric",
                    span { "Total spawns" }
                    strong { "{view.lineage.total_spawns} / {effective.limits.max_total_spawns_per_session}" }
                }
            }

            dl { class: "at-meta",
                dt { "Status" }
                dd {
                    if !ceiling.enabled {
                        "Disabled by profile ceiling"
                    } else if !effective.enabled {
                        "Disabled on this session (profile allows MCP tools)"
                    } else {
                        "Active"
                    }
                }
                dt { "Scope" }
                dd {
                    "{scope_label(effective.cross_session_scope)}"
                    if effective.cross_session_scope != ceiling.cross_session_scope {
                        " (ceiling: {scope_label(ceiling.cross_session_scope)})"
                    }
                }
                dt { "Child ceiling" }
                dd { "{approval_label(effective.max_child_approval_policy)}" }
                dt { "Rate / TTL" }
                dd { "{effective.limits.max_calls_per_minute}/min · {effective.limits.tool_token_ttl_seconds}s" }
                if let Some(parent) = view.lineage.parent_session_id {
                    dt { "Parent" }
                    dd {
                        a { href: "/sessions/{parent}", "{super::format::short_session_id(parent)}" }
                    }
                }
            }

            if ceiling.enabled {
                div { class: "at-tool-list",
                    for kind in AgentToolKind::ALL {
                        if ceiling.allowed_tools.contains(&kind) {
                            {
                                let is_on = effective.enabled && effective.allowed_tools.contains(&kind);
                                let next_tools: BTreeSet<AgentToolKind> = {
                                    let mut set = effective.allowed_tools.clone();
                                    if is_on {
                                        set.remove(&kind);
                                    } else {
                                        set.insert(kind);
                                    }
                                    set
                                };
                                let patch = build_narrowing_override(
                                    &ceiling,
                                    view.session_override.as_ref(),
                                    true,
                                    &next_tools,
                                    effective.allow_explicit_grants,
                                );
                                let mut apply = apply_patch.clone();
                                rsx! {
                                    label { class: "at-check", key: "{kind.mcp_name()}",
                                        input {
                                            r#type: "checkbox",
                                            checked: is_on,
                                            disabled: !is_runtime_available || busy() || !effective.enabled,
                                            onchange: move |_| apply(patch.clone()),
                                        }
                                        span { "{tool_short_label(kind)}" }
                                        small { "{kind.mcp_name()}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if !error().is_empty() {
                p { class: "at-error", role: "alert", "{error}" }
            }
        }
    }
}
