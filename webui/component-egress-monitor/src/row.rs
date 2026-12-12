//! One live egress traffic row with verdict pill, detail drawer, and one-click rule popovers.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    EgressRule, EgressTrafficDecision, EgressTrafficEvent, PromoteTrafficRuleRequest,
    ServiceProtocol, is_valid_credential_slot,
};

use crate::popover::{QuickRulePopover, RowPopover};
use crate::state_format::{
    QuickRuleAction, build_rule_from_event, format_bytes, format_time_hms, placement_label,
    protocol_label, verdict_pill,
};

#[component]
pub(super) fn TrafficRow(
    client: Client,
    event: EgressTrafficEvent,
    is_global: bool,
    is_admin: bool,
    is_runtime_available: bool,
    policy_id: Option<String>,
    available_policies: Vec<(String, String)>,
    known_slots: Vec<String>,
    on_promote_rule: Option<EventHandler<EgressRule>>,
    on_open_policy: Option<EventHandler<String>>,
    on_feedback: EventHandler<(bool, String)>,
) -> Element {
    let mut expanded = use_signal(|| false);
    let mut popover = use_signal(|| RowPopover::None);
    let slot_name = use_signal(|| {
        event
            .credential_slot
            .clone()
            .unwrap_or_else(|| default_slot_for_host(&event.host))
    });
    let placement_kind = use_signal(|| {
        if event.protocol == ServiceProtocol::GitSsh {
            "git_ssh_agent".to_owned()
        } else {
            "bearer".to_owned()
        }
    });
    let header_name = use_signal(|| "x-api-key".to_owned());
    let header_prefix = use_signal(String::new);
    let selected_policy_id = use_signal(|| {
        policy_id
            .clone()
            .or_else(|| available_policies.first().map(|(id, _)| id.clone()))
            .unwrap_or_default()
    });
    let mut busy = use_signal(|| false);

    let (verdict_label, verdict_class) = verdict_pill(event.decision);
    let time_text = format_time_hms(event.timestamp_unix_ms);
    let proto = protocol_label(event.protocol);
    let target = match (&event.method, &event.path) {
        (Some(method), Some(path)) => format!("{method} {}:{}{path}", event.host, event.port),
        (Some(method), None) => format!("{method} {}:{}", event.host, event.port),
        (None, Some(path)) => format!("{}:{}{path}", event.host, event.port),
        (None, None) => format!("{}:{}", event.host, event.port),
    };
    let rule_origin = event
        .matched_rule_label
        .clone()
        .or_else(|| event.matched_rule_id.clone());
    let metrics = format!(
        "{} / {} · {}ms",
        format_bytes(event.bytes_sent),
        format_bytes(event.bytes_received),
        event.latency_ms
    );

    let can_session_mutate = is_admin && is_runtime_available;
    let can_promote_policy = is_admin
        && (policy_id.is_some() || !available_policies.is_empty() || on_promote_rule.is_some());
    let can_mutate = can_session_mutate || can_promote_policy;
    let is_blocked_or_prompt = matches!(
        event.decision,
        EgressTrafficDecision::Denied
            | EgressTrafficDecision::GitSshDenied
            | EgressTrafficDecision::Prompted
            | EgressTrafficDecision::PlaceholderLeakBlocked
    );
    let primary_actions: &[(&str, RowPopover)] = if is_blocked_or_prompt {
        &[
            ("Allow", RowPopover::Allow),
            ("Bind", RowPopover::BindCredential),
        ]
    } else {
        &[
            ("Deny", RowPopover::Deny),
            ("Bind", RowPopover::BindCredential),
        ]
    };
    let secondary_action = if is_blocked_or_prompt {
        ("Deny", RowPopover::Deny)
    } else {
        ("Allow", RowPopover::Allow)
    };

    let apply_client = client.clone();
    let apply_event = event.clone();
    let apply_policy_id = policy_id.clone();
    let open_policy_id = policy_id.clone();

    rsx! {
        div { class: "egress-row",
            div { class: "egress-row-grid",
                span { class: "egress-time", "{time_text}" }
                span { class: "egress-verdict {verdict_class}", "{verdict_label}" }
                span { class: "egress-proto", "{proto}" }
                if let Some(code) = event.status_code {
                    span { class: "egress-proto", "{code}" }
                }
                span { class: "egress-target", "{target}" }
                if let Some(slot) = &event.credential_slot {
                    span { class: "egress-slot-tag", "slot:{slot}" }
                }
                if let Some(origin) = rule_origin {
                    {
                        let nav_pid = open_policy_id.clone();
                        let has_nav = nav_pid.is_some() && on_open_policy.is_some();
                        rsx! {
                            button {
                                r#type: "button",
                                class: "egress-rule-origin",
                                title: if has_nav { "Open governing policy" } else { "Inspect rule match details" },
                                onclick: move |_| {
                                    if let (Some(pid), Some(handler)) = (&nav_pid, &on_open_policy) {
                                        handler.call(pid.clone());
                                    } else {
                                        expanded.toggle();
                                    }
                                },
                                "{origin}"
                            }
                        }
                    }
                }
                span { class: "egress-metrics", "{metrics}" }
                div { class: "egress-row-actions",
                    if can_mutate {
                        for (label, target_pop) in primary_actions.iter().copied() {
                            button {
                                r#type: "button",
                                class: "subtle",
                                aria_expanded: popover() == target_pop,
                                onclick: move |_| {
                                    popover.set(if popover() == target_pop { RowPopover::None } else { target_pop });
                                },
                                "{label}"
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "subtle",
                        aria_expanded: expanded(),
                        onclick: move |_| expanded.toggle(),
                        if expanded() { "Hide" } else { "Details" }
                    }
                }
            }
            QuickRulePopover {
                kind: popover(),
                event_id: event.event_id.clone(),
                host: event.host.clone(),
                port: event.port,
                busy: busy(),
                can_session_mutate,
                can_promote_policy,
                available_policies,
                selected_policy_id,
                known_slots,
                slot_name,
                placement_kind,
                header_name,
                header_prefix,
                on_close: move |()| popover.set(RowPopover::None),
                on_apply: move |(action, to_policy): (QuickRuleAction, bool)| {
                    if busy() {
                        return;
                    }
                    let rule = build_rule_from_event(&apply_event, action);
                    if to_policy && let Some(handler) = &on_promote_rule {
                        handler.call(rule.clone());
                        popover.set(RowPopover::None);
                        on_feedback.call((false, format!("Added '{}' to policy draft.", rule.label)));
                        return;
                    }
                    let pid = selected_policy_id()
                        .trim()
                        .to_owned();
                    let pid = if pid.is_empty() {
                        apply_policy_id
                            .clone()
                            .filter(|id| !id.trim().is_empty())
                            .unwrap_or_else(|| "default".to_owned())
                    } else {
                        pid
                    };
                    let request = PromoteTrafficRuleRequest {
                        policy_id: pid.clone(),
                        rule: rule.clone(),
                        apply_to_session: !to_policy,
                    };
                    let api = apply_client.clone();
                    let session_id = apply_event.session_id;
                    busy.set(true);
                    spawn(async move {
                        let outcome = if to_policy {
                            api.promote_policy_rule_from_event(&pid, &request)
                                .await
                                .map(|_| format!("Added '{}' to policy {pid}.", rule.label))
                        } else {
                            api.session_quick_rule(session_id, &request)
                                .await
                                .map(|()| format!("Applied '{}' to session.", rule.label))
                        };
                        match outcome {
                            Ok(msg) => {
                                popover.set(RowPopover::None);
                                on_feedback.call((false, msg));
                            }
                            Err(err) => on_feedback.call((true, err.to_string())),
                        }
                        busy.set(false);
                    });
                },
            }
            if expanded() {
                div { class: "egress-detail-drawer",
                    if can_mutate {
                        div { class: "egress-drawer-actions",
                            button {
                                r#type: "button",
                                class: "subtle",
                                aria_expanded: popover() == secondary_action.1,
                                onclick: move |_| {
                                    let target_pop = secondary_action.1;
                                    popover.set(if popover() == target_pop { RowPopover::None } else { target_pop });
                                },
                                "{secondary_action.0} this destination"
                            }
                        }
                    }
                    dl { class: "egress-detail-dl",
                        dt { "Event ID" } dd { "{event.event_id}" }
                        if is_global { dt { "Session" } dd { "{event.session_id}" } }
                        dt { "Destination" } dd { "{event.host}:{event.port}" }
                        dt { "Protocol" } dd { "{proto}" }
                        if let Some(method) = &event.method { dt { "Method" } dd { "{method}" } }
                        if let Some(path) = &event.path { dt { "Canonical path" } dd { "{path}" } }
                        dt { "Verdict" } dd { "{verdict_label}" }
                        dt { "Placement" } dd { {placement_label(event.placement)} }
                        if let Some(rule_id) = &event.matched_rule_id { dt { "Rule ID" } dd { "{rule_id}" } }
                        if let Some(label) = &event.matched_rule_label { dt { "Rule label" } dd { "{label}" } }
                        if let Some(slot) = &event.credential_slot { dt { "Credential slot" } dd { "{slot}" } }
                        if let Some(code) = event.status_code { dt { "HTTP status" } dd { "{code}" } }
                        if let Some(user) = &event.ssh_user { dt { "SSH user" } dd { "{user}" } }
                        if let Some(fp) = &event.ssh_key_fingerprint { dt { "SSH key" } dd { "{fp}" } }
                        if let Some(reason) = &event.reason { dt { "Reason" } dd { "{reason}" } }
                    }
                }
            }
        }
    }
}

fn default_slot_for_host(host: &str) -> String {
    let normalized: String = host
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    if is_valid_credential_slot(&normalized) {
        normalized
    } else {
        "api_secret".to_owned()
    }
}
