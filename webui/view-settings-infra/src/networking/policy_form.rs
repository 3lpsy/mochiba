//! Service-centric egress policy builder with policy defaults, presets, and live dry-run simulator.

use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Profile, Revision, Versioned};
use gatehouse_wire::{
    EgressAuditMode, EgressPlacement, EgressPresetSummary, EgressSimulateRequest, EnsureValid,
    NetworkPolicyDefinition, NetworkPolicyMode, RequestId, TlsInspection, UpstreamProxyKind,
};

use super::crypto::pem_ca_fingerprints;
use super::model::{POLICY_MODES, RuleDraft, mode_description, mode_id, mode_label};
use super::policy_form_proxy::{UpstreamProxySection, format_bypass_hosts, parse_upstream_proxy};
use super::presets::{curated_presets, expand_preset_into_rules_with_host, is_self_hosted_preset};
use super::preview::PolicySimulator;
use super::rule_draft::EgressRuleDraft;
use super::rules::{EgressRuleBuilder, Rules};

#[component]
pub fn PolicyForm(
    client: Client,
    existing: Option<Versioned<NetworkPolicyDefinition>>,
    ondone: EventHandler<String>,
    oncancel: EventHandler<()>,
) -> Element {
    let initial = existing.as_ref().map_or_else(
        || NetworkPolicyDefinition {
            id: RequestId::new().to_string(),
            label: String::new(),
            enabled: true,
            mode: NetworkPolicyMode::DefaultDeny,
            allow: Vec::new(),
            deny: Vec::new(),
            tls: TlsInspection::Passthrough,
            rules: Vec::new(),
            placement: EgressPlacement::Auto,
            socks5_enabled: false,
            websocket_enabled: false,
            upstream_proxy: None,
            audit_mode: EgressAuditMode::Standard,
            upstream_ca_pems: Vec::new(),
        },
        |row| row.value.clone(),
    );
    let original = initial.clone();
    let mut value = use_signal(|| initial.clone());
    let mut egress_rules = use_signal(|| {
        initial
            .rules
            .iter()
            .map(EgressRuleDraft::from_rule)
            .collect::<Vec<_>>()
    });
    let allow = use_signal(|| {
        initial
            .allow
            .iter()
            .map(RuleDraft::from_rule)
            .collect::<Vec<_>>()
    });
    let deny = use_signal(|| {
        initial
            .deny
            .iter()
            .map(RuleDraft::from_rule)
            .collect::<Vec<_>>()
    });
    let proxy_enabled = use_signal(|| initial.upstream_proxy.is_some());
    let proxy_kind = use_signal(|| {
        initial
            .upstream_proxy
            .as_ref()
            .map_or(UpstreamProxyKind::Http, |p| p.kind)
    });
    let proxy_host = use_signal(|| {
        initial
            .upstream_proxy
            .as_ref()
            .map(|p| p.host.clone())
            .unwrap_or_default()
    });
    let proxy_port = use_signal(|| {
        initial
            .upstream_proxy
            .as_ref()
            .map_or_else(|| "8080".to_owned(), |p| p.port.to_string())
    });
    let proxy_slot = use_signal(|| {
        initial
            .upstream_proxy
            .as_ref()
            .and_then(|p| p.credential_slot.clone())
            .unwrap_or_default()
    });
    let proxy_bypass = use_signal(|| format_bypass_hosts(initial.upstream_proxy.as_ref()));
    let ca_pems_text = use_signal(|| initial.upstream_ca_pems.join("\n"));
    let mut sim_trigger = use_signal(|| None::<EgressSimulateRequest>);
    let mut pending_self_hosted = use_signal(|| None::<EgressPresetSummary>);
    let mut custom_preset_host = use_signal(String::new);
    let mut preset_notice = use_signal(String::new);
    let mut error = use_signal(String::new);
    let mut busy = use_signal(|| false);

    let creds_client = client.clone();
    let mut credentials_res = use_resource(move || {
        let api = creds_client.clone();
        async move { api.credentials().await.unwrap_or_default() }
    });
    let credentials = credentials_res.read().clone().unwrap_or_default();

    let profiles_client = client.clone();
    let mut profiles_res = use_resource(move || {
        let api = profiles_client.clone();
        async move {
            api.catalog_all::<Profile>("profiles")
                .await
                .unwrap_or_default()
        }
    });
    let profiles = profiles_res.read().clone().unwrap_or_default();

    let presets_client = client.clone();
    let remote_presets = use_resource(move || {
        let api = presets_client.clone();
        async move { api.network_presets().await.ok() }
    });
    let presets = remote_presets
        .read()
        .as_ref()
        .and_then(Clone::clone)
        .filter(|list| !list.is_empty())
        .unwrap_or_else(curated_presets);

    let auto_tls = egress_rules
        .read()
        .iter()
        .any(EgressRuleDraft::is_tls_interception_required);
    let effective_tls = if auto_tls {
        TlsInspection::Intercept
    } else {
        value().tls
    };
    let ca_fps = pem_ca_fingerprints(&ca_pems_text());
    let revision = existing.as_ref().map(|row| row.revision);

    let mut live_policy = value();
    live_policy.tls = effective_tls;
    let total_draft_rules = egress_rules.read().len();
    live_policy.rules = egress_rules
        .read()
        .iter()
        .filter_map(|draft| draft.to_rule().ok())
        .collect();
    let skipped_invalid_rules = total_draft_rules.saturating_sub(live_policy.rules.len());
    live_policy.allow = allow
        .read()
        .iter()
        .filter_map(|draft| draft.rule().ok())
        .collect();
    live_policy.deny = deny
        .read()
        .iter()
        .filter_map(|draft| draft.rule().ok())
        .collect();
    live_policy.upstream_proxy = if proxy_enabled() {
        parse_upstream_proxy(
            proxy_kind(),
            &proxy_host(),
            &proxy_port(),
            &proxy_slot(),
            &proxy_bypass(),
        )
        .ok()
    } else {
        None
    };
    live_policy.upstream_ca_pems = if ca_pems_text().trim().is_empty() {
        Vec::new()
    } else {
        vec![ca_pems_text().trim().to_owned()]
    };

    let proxy_fields_dirty = proxy_enabled() != original.upstream_proxy.is_some()
        || (proxy_enabled() && live_policy.upstream_proxy != original.upstream_proxy)
        || (proxy_enabled() && live_policy.upstream_proxy.is_none());
    let is_dirty = live_policy != original
        || skipped_invalid_rules > 0
        || proxy_fields_dirty
        || ca_pems_text().trim() != original.upstream_ca_pems.join("\n").trim();

    let mut insert_preset = move |preset: &EgressPresetSummary, host_override: Option<&str>| {
        let existing_ids: BTreeSet<String> =
            egress_rules.read().iter().map(|r| r.id.clone()).collect();
        let expanded = expand_preset_into_rules_with_host(&existing_ids, preset, host_override);
        let count = expanded.len();
        let mut guard = egress_rules.write();
        for rule in expanded {
            guard.push(EgressRuleDraft::from_rule(&rule));
        }
        preset_notice.set(format!(
            "Added '{}' ({count} rule{}). Click Edit on any rule to customize.",
            preset.label,
            if count == 1 { "" } else { "s" }
        ));
    };

    rsx! {
        h2 { if existing.is_some() { "Edit network policy" } else { "New network policy" } }
        form {
            class: "settings-form network-form",
            onsubmit: move |event| {
                event.prevent_default();
                if busy() { return; }
                let mut next = value();
                next.label = next.label.trim().into();
                if next.label.is_empty() {
                    error.set("Enter a policy name.".into());
                    return;
                }
                let parsed_rules = match egress_rules().iter().map(EgressRuleDraft::to_rule).collect::<Result<Vec<_>, _>>() {
                    Ok(list) => list,
                    Err(msg) => { error.set(msg); return; }
                };
                let parsed_allow = match allow().iter().map(RuleDraft::rule).collect::<Result<Vec<_>, _>>() {
                    Ok(list) => list,
                    Err(msg) => { error.set(msg); return; }
                };
                let parsed_deny = match deny().iter().map(RuleDraft::rule).collect::<Result<Vec<_>, _>>() {
                    Ok(list) => list,
                    Err(msg) => { error.set(msg); return; }
                };
                next.rules = parsed_rules;
                next.allow = parsed_allow;
                next.deny = parsed_deny;
                if auto_tls { next.tls = TlsInspection::Intercept; }
                next.upstream_proxy = if proxy_enabled() {
                    match parse_upstream_proxy(proxy_kind(), &proxy_host(), &proxy_port(), &proxy_slot(), &proxy_bypass()) {
                        Ok(cfg) => Some(cfg),
                        Err(msg) => { error.set(msg); return; }
                    }
                } else {
                    None
                };
                next.upstream_ca_pems = if ca_pems_text().trim().is_empty() {
                    Vec::new()
                } else {
                    vec![ca_pems_text().trim().to_owned()]
                };
                if let Err(failure) = next.resolve(1).ensure_valid() {
                    error.set(failure.to_string());
                    return;
                }
                let api = client.clone();
                busy.set(true);
                spawn(async move {
                    match api.put_network_policy(&Revision { expected_revision: revision, value: next }).await {
                        Ok(row) => ondone.call(row.value.id),
                        Err(failure) => error.set(failure.to_string()),
                    }
                    busy.set(false);
                });
            },
            fieldset { class: "full network-fields", disabled: busy(),
                div { class: "egress-policy-header-grid",
                    label { "Policy name"
                        input { aria_label: "Network policy name", value: value().label, maxlength: 128, required: true, oninput: move |ev| value.write().label = ev.value() }
                    }
                    label { "Egress placement"
                        select {
                            aria_label: "Egress placement",
                            value: match value().placement {
                                EgressPlacement::Auto => "auto",
                                EgressPlacement::Orchestrator => "orchestrator",
                                EgressPlacement::Gatehouse => "gatehouse",
                            },
                            onchange: move |ev| {
                                value.write().placement = match ev.value().as_str() {
                                    "orchestrator" => EgressPlacement::Orchestrator,
                                    "gatehouse" => EgressPlacement::Gatehouse,
                                    _ => EgressPlacement::Auto,
                                };
                            },
                            option { value: "auto", "Auto (Recommended)" }
                            option { value: "orchestrator", "Orchestrator (Tier 1)" }
                            option { value: "gatehouse", "Gatehouse (Zero-Secret Worker)" }
                        }
                    }
                    label { "Audit telemetry"
                        select {
                            aria_label: "Audit telemetry mode",
                            value: match value().audit_mode {
                                EgressAuditMode::Standard => "standard",
                                EgressAuditMode::Verbose => "verbose",
                                EgressAuditMode::DeniedOnly => "denied_only",
                            },
                            onchange: move |ev| {
                                value.write().audit_mode = match ev.value().as_str() {
                                    "verbose" => EgressAuditMode::Verbose,
                                    "denied_only" => EgressAuditMode::DeniedOnly,
                                    _ => EgressAuditMode::Standard,
                                };
                            },
                            option { value: "standard", "Standard" }
                            option { value: "verbose", "Verbose" }
                            option { value: "denied_only", "Denied only" }
                        }
                    }
                }
                div { class: "egress-toggles-bar",
                    label { class: "check",
                        input { r#type: "checkbox", checked: effective_tls == TlsInspection::Intercept, disabled: auto_tls, onchange: move |ev| value.write().tls = if ev.checked() { TlsInspection::Intercept } else { TlsInspection::Passthrough } }
                        if auto_tls { "TLS inspection (auto-enabled for L7 / injection rules)" } else { "TLS inspection (MITM)" }
                    }
                    label { class: "check",
                        input { r#type: "checkbox", checked: value().socks5_enabled, onchange: move |ev| value.write().socks5_enabled = ev.checked() }
                        "SOCKS5 proxy"
                    }
                    label { class: "check",
                        input { r#type: "checkbox", checked: value().websocket_enabled, onchange: move |ev| value.write().websocket_enabled = ev.checked() }
                        "WebSockets"
                    }
                    label { class: "check",
                        input { r#type: "checkbox", checked: value().enabled, onchange: move |ev| value.write().enabled = ev.checked() }
                        "Enabled"
                    }
                }
                fieldset { class: "full network-mode-fieldset",
                    legend { "Default behavior" }
                    for mode in POLICY_MODES {
                        label { key: "{mode_id(mode)}", class: "check network-mode-option",
                            input { r#type: "radio", name: "policy-mode", value: mode_id(mode), checked: value().mode == mode, onchange: move |_| value.write().mode = mode }
                            span { class: "network-mode-copy", strong { {mode_label(mode)} } small { class: "field-help", {mode_description(mode)} } }
                        }
                    }
                }
                fieldset { class: "full egress-presets-bar",
                    legend { "Curated Service Presets" }
                    div { class: "egress-preset-grid",
                        for preset in presets {
                            button {
                                key: "{preset.id}",
                                r#type: "button",
                                class: "egress-preset-btn",
                                title: "{preset.description}",
                                onclick: move |_| {
                                    if is_self_hosted_preset(&preset) {
                                        pending_self_hosted.set(Some(preset.clone()));
                                        preset_notice.set(String::new());
                                    } else {
                                        insert_preset(&preset, None);
                                    }
                                },
                                strong { "{preset.label}" }
                                small { "{preset.category}" }
                            }
                        }
                    }
                    if let Some(pending) = pending_self_hosted() {
                        div { class: "egress-self-hosted-prompt",
                            span { "Enter hostname for {pending.label}:" }
                            input {
                                aria_label: "Self-hosted preset hostname",
                                placeholder: "git.company.internal",
                                value: custom_preset_host(),
                                oninput: move |ev| custom_preset_host.set(ev.value()),
                                onkeydown: {
                                    let pending_key = pending.clone();
                                    move |ev: KeyboardEvent| {
                                        if ev.key() == Key::Enter {
                                            ev.prevent_default();
                                            let host = custom_preset_host().trim().to_owned();
                                            if !host.is_empty() {
                                                insert_preset(&pending_key, Some(&host));
                                                pending_self_hosted.set(None);
                                                custom_preset_host.set(String::new());
                                            }
                                        }
                                    }
                                },
                            }
                            button {
                                r#type: "button",
                                class: "primary",
                                disabled: custom_preset_host().trim().is_empty(),
                                onclick: {
                                    let pending_btn = pending.clone();
                                    move |_| {
                                        let host = custom_preset_host().trim().to_owned();
                                        if !host.is_empty() {
                                            insert_preset(&pending_btn, Some(&host));
                                            pending_self_hosted.set(None);
                                            custom_preset_host.set(String::new());
                                        }
                                    }
                                },
                                "Add preset rules"
                            }
                            button {
                                r#type: "button",
                                class: "subtle",
                                onclick: move |_| pending_self_hosted.set(None),
                                "Cancel"
                            }
                        }
                    }
                    if !preset_notice().is_empty() {
                        p { class: "egress-preset-confirm", role: "status", "{preset_notice}" }
                    }
                }
                EgressRuleBuilder {
                    client: client.clone(),
                    rules: egress_rules,
                    credentials,
                    profiles,
                    on_test_ssh: move |req: EgressSimulateRequest| sim_trigger.set(Some(req)),
                    on_credential_created: move |()| {
                        credentials_res.restart();
                        profiles_res.restart();
                    },
                }
                UpstreamProxySection {
                    proxy_enabled,
                    proxy_kind,
                    proxy_host,
                    proxy_port,
                    proxy_slot,
                    proxy_bypass,
                    ca_pems_text,
                    ca_fps,
                }
                details { class: "workspace-section full",
                    summary { "Legacy L4 allow / deny rules ({allow().len()} allow, {deny().len()} deny)" }
                    Rules { rules: allow, label: "Allow" }
                    Rules { rules: deny, label: "Deny" }
                }
            }
            PolicySimulator {
                client: client.clone(),
                policy: live_policy,
                is_saved: false,
                skipped_invalid_rules,
                probe_trigger: Some(sim_trigger),
            }
            mochiba_webui_settings_core::shared::Notice { message: error() }
            p { class: "full settings-notice",
                "Enforced on Tier 1 host orchestrators or relayed through Gatehouse (Tier 2 zero-secret workers). Sessions fail closed if required capabilities are unavailable."
            }
            div { class: "settings-actions full",
                mochiba_webui_settings_core::shared::CancelEdit { dirty: is_dirty, disabled: busy(), oncancel }
                button { r#type: "submit", class: "primary", disabled: busy(), if busy() { "Saving…" } else { "Save policy" } }
            }
        }
    }
}
