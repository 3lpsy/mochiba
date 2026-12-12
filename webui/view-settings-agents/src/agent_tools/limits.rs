use dioxus::prelude::*;
use gatehouse_webui_api::Profile;
use gatehouse_wire::{
    MAX_ACTIVE_CHILDREN_CEILING, MAX_CALLS_PER_MINUTE_CEILING, MAX_SPAWN_DEPTH_CEILING,
    MAX_TOOL_TOKEN_TTL_SECONDS, MAX_TOTAL_SPAWNS_CEILING, MIN_TOOL_TOKEN_TTL_SECONDS,
};

#[component]
pub(super) fn ProfileAgentToolLimits(mut value: Signal<Profile>, enabled: bool) -> Element {
    let limits = value.read().agent_tools.limits;
    rsx! {
        fieldset { class: "fields-grid", disabled: !enabled,
            legend { "Guardrails & limits" }
            label { "Max spawn depth (0-{MAX_SPAWN_DEPTH_CEILING})"
                input {
                    r#type: "number",
                    min: 0,
                    max: i64::from(MAX_SPAWN_DEPTH_CEILING),
                    value: "{limits.max_spawn_depth}",
                    oninput: move |e| {
                        if let Ok(v) = e.value().parse::<u8>() {
                            value.write().agent_tools.limits.max_spawn_depth = v;
                        }
                    },
                }
            }
            label { "Max active children (0-{MAX_ACTIVE_CHILDREN_CEILING})"
                input {
                    r#type: "number",
                    min: 0,
                    max: i64::from(MAX_ACTIVE_CHILDREN_CEILING),
                    value: "{limits.max_active_children}",
                    oninput: move |e| {
                        if let Ok(v) = e.value().parse::<u16>() {
                            value.write().agent_tools.limits.max_active_children = v;
                        }
                    },
                }
            }
            label { "Max total spawns (0-{MAX_TOTAL_SPAWNS_CEILING})"
                input {
                    r#type: "number",
                    min: 0,
                    max: i64::from(MAX_TOTAL_SPAWNS_CEILING),
                    value: "{limits.max_total_spawns_per_session}",
                    oninput: move |e| {
                        if let Ok(v) = e.value().parse::<u16>() {
                            value.write().agent_tools.limits.max_total_spawns_per_session = v;
                        }
                    },
                }
            }
            label { "Calls / min (1-{MAX_CALLS_PER_MINUTE_CEILING})"
                input {
                    r#type: "number",
                    min: 1,
                    max: i64::from(MAX_CALLS_PER_MINUTE_CEILING),
                    value: "{limits.max_calls_per_minute}",
                    oninput: move |e| {
                        if let Ok(v) = e.value().parse::<u16>() {
                            value.write().agent_tools.limits.max_calls_per_minute = v;
                        }
                    },
                }
            }
            label { "Token TTL (s) ({MIN_TOOL_TOKEN_TTL_SECONDS}-{MAX_TOOL_TOKEN_TTL_SECONDS})"
                input {
                    r#type: "number",
                    min: i64::try_from(MIN_TOOL_TOKEN_TTL_SECONDS).unwrap_or(60),
                    max: i64::try_from(MAX_TOOL_TOKEN_TTL_SECONDS).unwrap_or(3_600),
                    value: "{limits.tool_token_ttl_seconds}",
                    oninput: move |e| {
                        if let Ok(v) = e.value().parse::<u64>() {
                            value.write().agent_tools.limits.tool_token_ttl_seconds = v;
                        }
                    },
                }
            }
        }
    }
}
