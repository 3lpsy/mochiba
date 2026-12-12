//! Ordered egress rule builder with evaluation-order primary view and legacy L4 editor.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CredentialRecord, Document, Profile};
use gatehouse_wire::{EgressSimulateRequest, ServiceProtocol};

use super::model::RuleDraft;
use super::rule_draft::{EgressRuleDraft, group_rules_by_service};
use super::rule_row::EgressRuleRow;
use super::simulator::detect_shadowed_rules;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RuleViewMode {
    EvaluationOrder,
    GroupByService,
}

/// Ordered `EgressRule` builder with evaluation-order primary view and optional service grouping.
#[component]
pub fn EgressRuleBuilder(
    client: Client,
    mut rules: Signal<Vec<EgressRuleDraft>>,
    credentials: Vec<CredentialRecord>,
    profiles: Vec<Document<Profile>>,
    on_test_ssh: EventHandler<EgressSimulateRequest>,
    on_credential_created: EventHandler<()>,
) -> Element {
    let dragged_index = use_signal(|| None::<usize>);
    let mut view_mode = use_signal(|| RuleViewMode::EvaluationOrder);

    let snapshot = rules.read().clone();
    let mut validation_errors = BTreeMap::<String, String>::new();
    let mut valid_rules = Vec::new();
    for draft in &snapshot {
        match draft.to_rule() {
            Ok(rule) => valid_rules.push(rule),
            Err(err) => {
                validation_errors.insert(draft.id.clone(), err);
            }
        }
    }
    let shadow_warnings = detect_shadowed_rules(&valid_rules);
    let total = snapshot.len();

    rsx! {
        fieldset { class: "full network-rules",
            div { class: "egress-rules-legend-row",
                legend { "Ordered Egress Rules ({total})" }
                if total > 1 {
                    div { class: "egress-view-toggle", role: "group", aria_label: "Rule list layout",
                        button {
                            r#type: "button",
                            class: "egress-chip",
                            aria_pressed: view_mode() == RuleViewMode::EvaluationOrder,
                            onclick: move |_| view_mode.set(RuleViewMode::EvaluationOrder),
                            "Evaluation order"
                        }
                        button {
                            r#type: "button",
                            class: "egress-chip",
                            aria_pressed: view_mode() == RuleViewMode::GroupByService,
                            onclick: move |_| view_mode.set(RuleViewMode::GroupByService),
                            "Group by service"
                        }
                    }
                }
            }
            p { class: "field-help",
                "Deny rules always evaluate first globally. Non-deny rules match top-to-bottom. Click Edit on any rule to inspect or adjust details."
            }
            if snapshot.is_empty() {
                p { class: "field-help", "No ordered egress rules yet. Pick a preset above or add a rule below." }
            } else if view_mode() == RuleViewMode::EvaluationOrder {
                div { class: "egress-service-group",
                    for (index, draft) in snapshot.iter().enumerate() {
                        EgressRuleRow {
                            key: "{draft.id}",
                            client: client.clone(),
                            rule_id: draft.id.clone(),
                            index,
                            total,
                            allow_reorder: true,
                            rules,
                            dragged_index,
                            credentials: credentials.clone(),
                            profiles: profiles.clone(),
                            validation_error: validation_errors.get(&draft.id).cloned(),
                            shadow_warning: shadow_warnings.get(&draft.id).cloned(),
                            on_test_ssh,
                            on_credential_created,
                        }
                    }
                }
            } else {
                for group in group_rules_by_service(&snapshot) {
                    div { key: "svc-{group.service}", class: "egress-service-group",
                        div { class: "egress-service-header",
                            strong { "{group.service}" }
                            span { class: "muted", "{group.rule_indices.len()} rule(s)" }
                        }
                        for index in group.rule_indices {
                            if let Some(draft) = snapshot.get(index) {
                                EgressRuleRow {
                                    key: "{draft.id}",
                                    client: client.clone(),
                                    rule_id: draft.id.clone(),
                                    index,
                                    total,
                                    allow_reorder: false,
                                    rules,
                                    dragged_index,
                                    credentials: credentials.clone(),
                                    profiles: profiles.clone(),
                                    validation_error: validation_errors.get(&draft.id).cloned(),
                                    shadow_warning: shadow_warnings.get(&draft.id).cloned(),
                                    on_test_ssh,
                                    on_credential_created,
                                }
                            }
                        }
                    }
                }
            }
            div { class: "egress-builder-actions",
                button {
                    r#type: "button",
                    disabled: total >= 512,
                    onclick: move |_| rules.write().push(EgressRuleDraft::default()),
                    "Add HTTPS / L7 rule"
                }
                button {
                    r#type: "button",
                    class: "subtle",
                    disabled: total >= 512,
                    onclick: move |_| {
                        let mut draft = EgressRuleDraft {
                            protocol: ServiceProtocol::GitSsh,
                            ports: "22".into(),
                            action_kind: "inject".into(),
                            placement_kind: "git_ssh_agent".into(),
                            credential_slot: "git_ssh".into(),
                            scrub_response: false,
                            is_new_blank: true,
                            ..EgressRuleDraft::default()
                        };
                        draft.label = "Git SSH remote".into();
                        rules.write().push(draft);
                    },
                    "Add Git SSH rule"
                }
            }
        }
    }
}

/// Legacy L4 allow/deny rules editor kept for backwards-compatible policy records.
#[component]
pub fn Rules(
    mut rules: Signal<Vec<RuleDraft>>,
    label: &'static str,
    #[props(default)] help: Option<&'static str>,
) -> Element {
    rsx! {
        fieldset { class: "full network-rules",
            legend { "{label}" }
            if let Some(help) = help {
                p { class: "field-help", "{help}" }
            }
            for (index, row) in rules().iter().enumerate() {
                div { class: "network-rule", key: "{index}",
                    label { "Destination type"
                        select {
                            value: row.kind.clone(),
                            onchange: move |event| rules.write()[index].kind = event.value(),
                            for (id, name) in [
                                ("host", "Exact host"),
                                ("subdomains", "Subdomains"),
                                ("ip", "IP address"),
                                ("cidr", "IP range (CIDR)"),
                            ] {
                                option { value: id, selected: row.kind == id, "{name}" }
                            }
                        }
                    }
                    label { "Destination"
                        input {
                            value: row.destination.clone(),
                            placeholder: if row.kind == "cidr" { "10.0.0.0/8" } else { "example.com" },
                            oninput: move |event| rules.write()[index].destination = event.value(),
                        }
                    }
                    label { "Protocol"
                        select {
                            value: super::model::protocol_name(row.protocol),
                            onchange: move |event| {
                                rules.write()[index].protocol = super::model::protocol(&event.value());
                            },
                            for id in ["https", "http", "tcp"] {
                                option {
                                    value: id,
                                    selected: super::model::protocol_name(row.protocol) == id,
                                    "{id}"
                                }
                            }
                        }
                    }
                    label { "Ports"
                        input {
                            value: row.ports.clone(),
                            placeholder: "443, 8443",
                            oninput: move |event| rules.write()[index].ports = event.value(),
                        }
                    }
                    button {
                        r#type: "button",
                        class: "subtle",
                        aria_label: "Remove {label} rule {index}",
                        onclick: move |_| {
                            rules.write().remove(index);
                        },
                        "Remove"
                    }
                }
            }
            if rules().is_empty() {
                p { class: "field-help", "No legacy {label} rules." }
            }
            button {
                r#type: "button",
                disabled: rules().len() >= 512,
                onclick: move |_| rules.write().push(RuleDraft::default()),
                "Add legacy {label} rule"
            }
        }
    }
}
