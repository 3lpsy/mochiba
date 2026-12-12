//! Profile secret slot-binding table supporting Credentialless Egress Injection, Git SSH Proxy, and Direct Env (Legacy).

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CredentialRecord, Profile};
use gatehouse_wire::{CredentialDeliveryMode, HarnessKind};

use super::egress_fields::{PLACEHOLDER_FORMATS, format_id, parse_format_id};
use super::profile_binding::{
    allowed_delivery_modes, default_binding_for_record, delivery_mode_id, is_available,
    transition_binding_mode,
};

#[component]
pub(crate) fn ProfileSecrets(client: Client, mut value: Signal<Profile>) -> Element {
    let mut records = use_resource(move || {
        let api = client.clone();
        async move { api.credentials().await }
    });
    rsx! {
        section { class: "full",
            h3 { "Secrets & Credential Slots" }
            p { "Bind Vault secrets to egress policy credential slots or legacy environment variables. New bindings default to credentialless delivery." }
            match &*records.read_unchecked() {
                None => rsx! { p { "Loading secrets…" } },
                Some(Err(error)) => rsx! {
                    p { role: "alert", "{error}" }
                    button { r#type: "button", onclick: move |_| records.restart(), "Retry" }
                },
                Some(Ok(rows)) => rsx! {
                    if !rows.iter().any(|record| is_available(record, &value())) {
                        p { class: "settings-empty", "No egress, Git SSH, or environment secrets are allowed for this profile. Configure their allowed profiles in Secrets first." }
                    }
                    for record in rows.iter().filter(|record| {
                        is_available(record, &value())
                            || value.read().secret_bindings.iter().any(|b| b.credential_id == record.metadata.id)
                    }) {
                        BindingRow { key: "{record.metadata.id}", record: record.clone(), value }
                    }
                    for binding in value.read().secret_bindings.iter().filter(|b| !rows.iter().any(|r| r.metadata.id == b.credential_id)).cloned().collect::<Vec<_>>() {
                        div { class: "settings-row",
                            span { "Unavailable secret · {binding.credential_slot.as_deref().unwrap_or(&binding.environment_name)}" }
                            button { r#type: "button", onclick: move |_| value.write().secret_bindings.retain(|item| item.credential_id != binding.credential_id), "Remove" }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn BindingRow(record: CredentialRecord, mut value: Signal<Profile>) -> Element {
    let id = record.metadata.id.clone();
    let index = value
        .read()
        .secret_bindings
        .iter()
        .position(|binding| binding.credential_id == id);
    let is_allowed = is_available(&record, &value());
    let (allows_egress, allows_ssh, allows_env) = allowed_delivery_modes(&record);
    let toggle_id = id.clone();
    let toggle_record = record.clone();

    rsx! {
        div { class: "secret-binding",
            label { class: "check choice-row",
                input {
                    r#type: "checkbox",
                    checked: index.is_some(),
                    disabled: !is_allowed && index.is_none(),
                    onchange: move |event| {
                        if event.checked() {
                            let binding = default_binding_for_record(&toggle_record, &value.read());
                            value.write().secret_bindings.push(binding);
                        } else {
                            value.write().secret_bindings.retain(|b| b.credential_id != toggle_id);
                        }
                    },
                }
                strong { "{record.metadata.label}" }
            }
            if let Some(index) = index {
                {
                    let binding = value.read().secret_bindings[index].clone();
                    let mode_id = delivery_mode_id(binding.delivery);
                    let is_legacy_direct = matches!(
                        binding.delivery,
                        CredentialDeliveryMode::DirectEnv | CredentialDeliveryMode::DirectAuthFile
                    );
                    let placeholder_fmt = match binding.delivery {
                        CredentialDeliveryMode::EgressInjected { placeholder_format } => Some(placeholder_format),
                        _ => None,
                    };
                    let mode_record = record.clone();
                    rsx! {
                        div { class: "management-fields full",
                            label { "Delivery mode"
                                select {
                                    aria_label: "Secret delivery mode",
                                    value: mode_id,
                                    onchange: move |e| {
                                        transition_binding_mode(
                                            &mut value.write().secret_bindings[index],
                                            &mode_record,
                                            &e.value(),
                                        );
                                    },
                                    if allows_egress || mode_id == "egress_injected" {
                                        option { value: "egress_injected", selected: mode_id == "egress_injected", "Credentialless (Egress Injected)" }
                                    }
                                    if allows_ssh || mode_id == "ssh_proxy" {
                                        option { value: "ssh_proxy", selected: mode_id == "ssh_proxy", "Git SSH Proxy (Filtered Agent)" }
                                    }
                                    if allows_env || mode_id == "direct_env" {
                                        option { value: "direct_env", selected: mode_id == "direct_env", "Direct Env (Legacy)" }
                                    }
                                }
                            }
                            if is_legacy_direct {
                                p { class: "field-help legacy-secret-warning", role: "alert",
                                    "Legacy Direct Env: raw secret bytes are placed directly inside the sandbox environment. Prefer Credentialless (Egress Injected) for zero-secret sandboxes."
                                }
                            }
                            if !is_legacy_direct {
                                label { "Credential slot"
                                    input {
                                        aria_label: "Bound credential slot",
                                        placeholder: "anthropic_api",
                                        value: binding.credential_slot.clone().unwrap_or_default(),
                                        oninput: move |e| {
                                            let v = e.value().trim().to_ascii_lowercase();
                                            value.write().secret_bindings[index].credential_slot = (!v.is_empty()).then_some(v);
                                        },
                                    }
                                }
                            }
                            if let Some(fmt) = placeholder_fmt {
                                label { "Placeholder format"
                                    select {
                                        aria_label: "Binding placeholder format",
                                        value: format_id(fmt),
                                        onchange: move |e| {
                                            value.write().secret_bindings[index].delivery =
                                                CredentialDeliveryMode::EgressInjected {
                                                    placeholder_format: parse_format_id(&e.value()),
                                                };
                                        },
                                        for (candidate, label) in PLACEHOLDER_FORMATS {
                                            option { value: format_id(candidate), selected: fmt == candidate, "{label}" }
                                        }
                                    }
                                }
                            }
                            if mode_id != "ssh_proxy" {
                                label {
                                    if is_legacy_direct { "Environment variable" } else { "Placeholder env var (optional)" }
                                    if !record.metadata.allowed_environment_names.is_empty() && is_legacy_direct {
                                        select {
                                            value: binding.environment_name.clone(),
                                            onchange: move |e| value.write().secret_bindings[index].environment_name = e.value(),
                                            for name in &record.metadata.allowed_environment_names {
                                                option { value: name.clone(), selected: binding.environment_name == *name, "{name}" }
                                            }
                                        }
                                    } else {
                                        input {
                                            placeholder: "OPTIONAL_PLACEHOLDER_VAR",
                                            value: binding.environment_name.clone(),
                                            oninput: move |e| value.write().secret_bindings[index].environment_name = e.value(),
                                        }
                                    }
                                }
                            }
                            div { class: "full choice-list",
                                for harness in HarnessKind::ALL {
                                    label { class: "check choice-row",
                                        input {
                                            r#type: "checkbox",
                                            checked: binding.harnesses.contains(&harness),
                                            disabled: (!value.read().harnesses.contains(&harness)
                                                || (!record.metadata.allowed_harnesses.is_empty()
                                                    && !record.metadata.allowed_harnesses.contains(&harness)))
                                                && !binding.harnesses.contains(&harness),
                                            onchange: move |e| {
                                                if e.checked() {
                                                    value.write().secret_bindings[index].harnesses.insert(harness);
                                                } else {
                                                    value.write().secret_bindings[index].harnesses.remove(&harness);
                                                }
                                            },
                                        }
                                        "{harness}"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
