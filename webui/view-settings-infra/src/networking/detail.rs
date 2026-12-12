//! Complete `PolicyDetail` inspector with structured rule table and one-click profile attachment.

use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile, Revision, Versioned};
use gatehouse_wire::{NetworkAccess, NetworkPolicyDefinition, ProfileId};
use mochiba_webui_settings_core::navigation::Route;

use super::detail_format::{policy_detail_fields, policy_detail_rule_rows};
use super::preview::PolicySimulator;

/// Renders the complete policy detail inspector with structured rules table and profile attachment.
#[component]
pub(super) fn PolicyDetail(
    client: Client,
    row: Versioned<NetworkPolicyDefinition>,
    selected_id: String,
    is_admin: bool,
    onnavigate: EventHandler<Route>,
) -> Element {
    let policy = &row.value;
    let fields = policy_detail_fields(policy, row.revision);
    let rule_rows = policy_detail_rule_rows(policy);

    let profiles_client = client.clone();
    let mut profiles_res = use_resource(move || {
        let api = profiles_client.clone();
        async move {
            if is_admin {
                api.catalog_all::<Profile>("profiles")
                    .await
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        }
    });
    let profiles = profiles_res.read().clone().unwrap_or_default();
    let mut selected_profiles = use_signal(BTreeSet::<ProfileId>::new);
    let mut attach_busy = use_signal(|| false);
    let mut attach_status = use_signal(String::new);

    let policy_id_for_attach = policy.id.clone();
    let policy_rev = row.revision;

    rsx! {
        mochiba_webui_settings_core::record_page::DetailPage {
            title: policy.label.clone(),
            page: "networking",
            id: selected_id,
            can_edit: is_admin,
            onnavigate,
            fields,
            section { class: "egress-detail-rules", aria_label: "Ordered egress rules",
                h3 { "Ordered Egress Rules ({rule_rows.len()})" }
                if rule_rows.is_empty() {
                    p { class: "field-help", "No ordered egress rules configured." }
                } else {
                    table { class: "egress-rules-table",
                        thead {
                            tr {
                                th { "#" }
                                th { "Rule" }
                                th { "Action" }
                                th { "Protocol" }
                                th { "Destination" }
                                th { "Scope" }
                                th { "Slot" }
                            }
                        }
                        tbody {
                            for item in rule_rows {
                                tr { class: if item.enabled { "" } else { "is-disabled" },
                                    td { class: "mono", "{item.order}" }
                                    td {
                                        "{item.label}"
                                        if !item.enabled { span { class: "muted", " (disabled)" } }
                                    }
                                    td { span { class: "egress-verdict {item.action_class}", "{item.action_label}" } }
                                    td { class: "mono", "{item.protocol}" }
                                    td { class: "mono", "{item.destination}" }
                                    td { class: "mono", "{item.methods_paths}" }
                                    td { class: "mono", if item.slots.is_empty() { "-" } else { "{item.slots}" } }
                                }
                            }
                        }
                    }
                }
            }
            if is_admin && !profiles.is_empty() {
                section { class: "egress-attach-panel", aria_label: "Attach revision to profiles",
                    h3 { "Attach Revision {policy_rev} to Profiles" }
                    p { class: "field-help", "Pin this policy revision onto profiles without navigating to each profile separately." }
                    div { class: "egress-attach-list",
                        for doc in profiles.iter() {
                            {
                                let pid = doc.value.id;
                                let is_pinned_here = matches!(
                                    &doc.value.runtime.network,
                                    NetworkAccess::Policy { id, revision }
                                        if *id == policy_id_for_attach && *revision == policy_rev
                                );
                                let is_older = matches!(
                                    &doc.value.runtime.network,
                                    NetworkAccess::Policy { id, revision }
                                        if *id == policy_id_for_attach && *revision != policy_rev
                                );
                                let checked = selected_profiles.read().contains(&pid);
                                rsx! {
                                    label { key: "{pid}", class: "check",
                                        input {
                                            r#type: "checkbox",
                                            checked,
                                            disabled: attach_busy() || is_pinned_here,
                                            onchange: move |ev| {
                                                let mut set = selected_profiles.write();
                                                if ev.checked() {
                                                    set.insert(pid);
                                                } else {
                                                    set.remove(&pid);
                                                }
                                            },
                                        }
                                        "{doc.value.name}"
                                        if is_pinned_here {
                                            span { class: "egress-verdict verdict-allowed", "Rev {policy_rev}" }
                                        } else if is_older {
                                            span { class: "egress-verdict verdict-prompted", "Outdated rev" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    div { class: "egress-rule-controls",
                        button {
                            r#type: "button",
                            class: "primary",
                            disabled: attach_busy() || selected_profiles.read().is_empty(),
                            onclick: {
                                let api = client.clone();
                                let target_policy_id = policy_id_for_attach.clone();
                                let profile_docs = profiles.clone();
                                move |_| {
                                    if attach_busy() {
                                        return;
                                    }
                                    let chosen: BTreeSet<ProfileId> = selected_profiles.read().clone();
                                    let to_update: Vec<_> = profile_docs
                                        .iter()
                                        .filter(|doc| chosen.contains(&doc.value.id))
                                        .cloned()
                                        .collect();
                                    if to_update.is_empty() {
                                        return;
                                    }
                                    let api = api.clone();
                                    let pid_str = target_policy_id.clone();
                                    attach_busy.set(true);
                                    attach_status.set(String::new());
                                    spawn(async move {
                                        let mut updated_count = 0_usize;
                                        let mut errors = Vec::new();
                                        for doc in to_update {
                                            let mut next = doc.value.clone();
                                            next.runtime.network = NetworkAccess::Policy {
                                                id: pid_str.clone(),
                                                revision: policy_rev,
                                            };
                                            match api
                                                .put_profile(&Revision {
                                                    expected_revision: Some(doc.revision),
                                                    value: next,
                                                })
                                                .await
                                            {
                                                Ok(_) => updated_count += 1,
                                                Err(err) => errors.push(format!("{}: {err}", doc.value.name)),
                                            }
                                        }
                                        attach_busy.set(false);
                                        selected_profiles.write().clear();
                                        profiles_res.restart();
                                        if errors.is_empty() {
                                            attach_status.set(format!(
                                                "Attached revision {policy_rev} to {updated_count} profile(s)."
                                            ));
                                        } else {
                                            attach_status.set(format!(
                                                "Updated {updated_count}; failed: {}",
                                                errors.join(", ")
                                            ));
                                        }
                                    });
                                }
                            },
                            if attach_busy() { "Attaching…" } else { "Attach revision to selected profiles" }
                        }
                    }
                    if !attach_status().is_empty() {
                        p { class: "field-help", role: "status", "{attach_status}" }
                    }
                }
            }
            p { class: "settings-notice",
                "Enforced on Tier 1 host orchestrators or relayed through Gatehouse (Tier 2 zero-secret workers). Sessions fail closed if required capabilities are unavailable."
            }
            PolicySimulator {
                client,
                policy: policy.clone(),
                is_saved: true,
            }
        }
    }
}
