use dioxus::prelude::*;
use gatehouse_webui_api::AgentToolAuditPage;

use super::format::{audit_outcome_label, format_unix_time, is_denied_or_failed, short_session_id};

#[component]
pub(super) fn AuditSection(
    page: AgentToolAuditPage,
    has_cursor: bool,
    onnext: EventHandler<Option<String>>,
) -> Element {
    let mut denied_only = use_signal(|| false);

    let rows: Vec<_> = page
        .items
        .iter()
        .filter(|row| !denied_only() || is_denied_or_failed(&row.outcome))
        .collect();

    rsx! {
        section { class: "at-section", aria_label: "Agent tool audit log",
            div { class: "at-section-head",
                h3 { "Audit log" }
                div { class: "at-filter", role: "group", aria_label: "Filter audit records",
                    button {
                        r#type: "button",
                        aria_pressed: !denied_only(),
                        onclick: move |_| denied_only.set(false),
                        "All"
                    }
                    button {
                        r#type: "button",
                        aria_pressed: denied_only(),
                        onclick: move |_| denied_only.set(true),
                        "Denied"
                    }
                }
            }

            if rows.is_empty() {
                p { class: "at-muted",
                    if denied_only() {
                        "No denied or failed tool calls on this page."
                    } else {
                        "No agent tool invocations recorded yet."
                    }
                }
            } else {
                table { class: "at-audit-table",
                    thead {
                        tr {
                            th { "Time" }
                            th { "Tool" }
                            th { "Target" }
                            th { "Outcome" }
                            th { "ms" }
                        }
                    }
                    tbody {
                        for row in rows {
                            {
                                let target = match (
                                    &row.target_session_id,
                                    &row.target_template_id,
                                    &row.target_path,
                                ) {
                                    (Some(sid), Some(tpl), _) => {
                                        format!("{tpl} ({})", short_session_id(*sid))
                                    }
                                    (Some(sid), None, Some(path)) => {
                                        format!("{} {path}", short_session_id(*sid))
                                    }
                                    (Some(sid), None, None) => short_session_id(*sid),
                                    (None, Some(tpl), _) => tpl.clone(),
                                    (None, None, Some(path)) => path.clone(),
                                    (None, None, None) => "-".to_owned(),
                                };
                                let denied = is_denied_or_failed(&row.outcome);
                                let outcome = audit_outcome_label(&row.outcome);
                                rsx! {
                                    tr { key: "{row.id}",
                                        td { "{format_unix_time(row.recorded_at_unix_seconds)}" }
                                        td { "{row.tool.mcp_name().trim_start_matches(\"mochiba_\")}" }
                                        td { "{target}" }
                                        td { class: if denied { "at-outcome-denied" } else { "" }, "{outcome}" }
                                        td { "{row.latency_ms}" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if page.next.is_some() || has_cursor {
                div { class: "at-inline-controls",
                    if let Some(next) = page.next {
                        button {
                            r#type: "button",
                            onclick: move |_| onnext.call(Some(next.clone())),
                            "Older"
                        }
                    }
                    if has_cursor {
                        button {
                            r#type: "button",
                            onclick: move |_| onnext.call(None),
                            "Newest"
                        }
                    }
                }
            }
        }
    }
}
