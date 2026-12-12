//! Inline credential-slot picker and inline secret creation drawer for the egress rule builder.

use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{
    Client, CredentialMetadata, CredentialRecord, Delivery, Document, Profile, PutCredential,
    Revision,
};
use gatehouse_wire::{
    CredentialDeliveryMode, CredentialOwner, CredentialPurpose, HarnessKind, PlaceholderFormat,
    ProfileId, ProfileSecretBinding, RequestId, is_valid_credential_slot,
};

/// Formats a `PlaceholderFormat` for display.
pub const fn placeholder_format_label(format: PlaceholderFormat) -> &'static str {
    match format {
        PlaceholderFormat::Opaque => "Opaque (mochiba_ph_...)",
        PlaceholderFormat::AnthropicApiKey => "Anthropic (sk-ant-mochiba-...)",
        PlaceholderFormat::OpenAiApiKey => "OpenAI (sk-proj-mochiba-...)",
        PlaceholderFormat::BearerToken => "Bearer (mochiba_tok_...)",
        PlaceholderFormat::AwsAccessKey => "AWS Access Key (AKIAMOCHIBA...)",
    }
}

pub const ALL_PLACEHOLDER_FORMATS: [PlaceholderFormat; 5] = [
    PlaceholderFormat::Opaque,
    PlaceholderFormat::AnthropicApiKey,
    PlaceholderFormat::OpenAiApiKey,
    PlaceholderFormat::BearerToken,
    PlaceholderFormat::AwsAccessKey,
];

/// Inline credential-slot selector with "+ New secret" drawer that keeps unsaved policy state intact.
#[component]
pub(super) fn SlotPicker(
    client: Client,
    rule_id: String,
    slot: String,
    is_git_ssh: bool,
    placeholder_format: PlaceholderFormat,
    credentials: Vec<CredentialRecord>,
    profiles: Vec<Document<Profile>>,
    on_select: EventHandler<String>,
    on_created: EventHandler<String>,
) -> Element {
    let mut drawer_open = use_signal(|| false);
    let mut secret_label = use_signal(String::new);
    let mut new_slot = use_signal(|| slot.clone());
    let mut secret_value = use_signal(String::new);
    let mut selected_profiles = use_signal(BTreeSet::<ProfileId>::new);
    let mut bind_to_profiles = use_signal(|| true);
    let mut status = use_signal(String::new);
    let mut busy = use_signal(|| false);

    let known_slots: Vec<String> = credentials
        .iter()
        .flat_map(|rec| {
            rec.metadata
                .allowed_deliveries
                .iter()
                .filter(|d| {
                    if is_git_ssh {
                        d.purpose == CredentialPurpose::GitSshProxy
                    } else {
                        d.purpose == CredentialPurpose::EgressInjection
                    }
                })
                .filter_map(|d| {
                    let raw = d
                        .recipient
                        .strip_prefix(if is_git_ssh { "git-ssh:" } else { "egress:" })
                        .or_else(|| d.recipient.strip_prefix("slot:"))
                        .unwrap_or(&d.recipient);
                    (raw != "*" && !raw.starts_with("forge:")).then(|| raw.to_owned())
                })
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let datalist_id = format!("egress-slots-{rule_id}");

    let save_secret = {
        let client = client.clone();
        let profiles_for_bind = profiles.clone();
        move || {
            if busy() {
                return;
            }
            let label = secret_label().trim().to_owned();
            let slot_val = new_slot().trim().to_ascii_lowercase();
            let raw_secret = secret_value();
            let profile_ids: Vec<ProfileId> = selected_profiles.read().iter().copied().collect();
            if label.is_empty()
                || !is_valid_credential_slot(&slot_val)
                || raw_secret.trim().is_empty()
            {
                status.set("Enter a name, valid slot [a-z0-9_-], and secret value.".into());
                return;
            }
            if profile_ids.is_empty() {
                status.set("Select at least one allowed profile for this secret.".into());
                return;
            }
            let should_bind = bind_to_profiles();
            let api = client.clone();
            let profile_docs: Vec<Document<Profile>> = profiles_for_bind
                .iter()
                .filter(|doc| profile_ids.contains(&doc.value.id))
                .cloned()
                .collect();
            busy.set(true);
            spawn(async move {
                let cred_id = RequestId::new().to_string();
                let (purpose, recipient) = if is_git_ssh {
                    (
                        CredentialPurpose::GitSshProxy,
                        format!("git-ssh:{slot_val}"),
                    )
                } else {
                    (
                        CredentialPurpose::EgressInjection,
                        format!("egress:{slot_val}"),
                    )
                };
                let metadata = CredentialMetadata {
                    git: None,
                    ai: None,
                    id: cred_id.clone(),
                    label,
                    owner: CredentialOwner::Server,
                    is_active: true,
                    allowed_profiles: profile_ids,
                    allowed_harnesses: HarnessKind::ALL.to_vec(),
                    allowed_environment_names: Vec::new(),
                    allowed_deliveries: vec![Delivery { purpose, recipient }],
                };
                let res = api
                    .put_credential(&PutCredential {
                        source: None,
                        expected_revision: None,
                        metadata,
                        value: raw_secret,
                    })
                    .await;
                match res {
                    Ok(_) => {
                        let mut bind_errors = Vec::new();
                        if should_bind {
                            let delivery = if is_git_ssh {
                                CredentialDeliveryMode::SshProxy
                            } else {
                                CredentialDeliveryMode::EgressInjected { placeholder_format }
                            };
                            for doc in profile_docs {
                                let mut updated = doc.value.clone();
                                if !updated
                                    .secret_bindings
                                    .iter()
                                    .any(|b| b.credential_id == cred_id)
                                {
                                    updated.secret_bindings.push(ProfileSecretBinding {
                                        credential_id: cred_id.clone(),
                                        environment_name: String::new(),
                                        harnesses: updated.harnesses.clone(),
                                        delivery,
                                        credential_slot: Some(slot_val.clone()),
                                    });
                                    if let Err(err) = api
                                        .put_profile(&Revision {
                                            expected_revision: Some(doc.revision),
                                            value: updated,
                                        })
                                        .await
                                    {
                                        bind_errors.push(format!("{}: {err}", doc.value.name));
                                    }
                                }
                            }
                        }
                        busy.set(false);
                        secret_value.set(String::new());
                        if bind_errors.is_empty() {
                            drawer_open.set(false);
                            status.set(String::new());
                        } else {
                            status.set(format!(
                                "Secret saved, but binding failed for: {}",
                                bind_errors.join(", ")
                            ));
                        }
                        on_created.call(slot_val);
                    }
                    Err(err) => {
                        busy.set(false);
                        status.set(err.to_string());
                    }
                }
            });
        }
    };

    let make_enter_handler = || {
        let mut save = save_secret.clone();
        move |ev: KeyboardEvent| {
            if ev.key() == Key::Enter {
                ev.prevent_default();
                save();
            }
        }
    };

    rsx! {
        div { class: "slot-picker",
            div { class: "slot-picker-row",
                label { "Credential slot"
                    input {
                        aria_label: "Credential slot name",
                        value: slot.clone(),
                        placeholder: if is_git_ssh { "github_ssh" } else { "anthropic_api" },
                        list: "{datalist_id}",
                        oninput: move |ev| on_select.call(ev.value()),
                    }
                }
                datalist { id: "{datalist_id}",
                    for candidate in known_slots {
                        option { value: "{candidate}" }
                    }
                }
                button {
                    r#type: "button",
                    class: "subtle",
                    aria_expanded: drawer_open(),
                    onclick: move |_| {
                        if !drawer_open() && new_slot().is_empty() {
                            new_slot.set(slot.clone());
                        }
                        drawer_open.toggle();
                    },
                    if drawer_open() { "Close secret drawer" } else { "+ New secret" }
                }
            }
            if drawer_open() {
                div { class: "slot-create-drawer",
                    strong {
                        if is_git_ssh {
                            "Create Git SSH Proxy secret inline"
                        } else {
                            "Create Egress Proxy secret inline"
                        }
                    }
                    p { class: "field-help",
                        if is_git_ssh {
                            "Paste an unencrypted Ed25519 or ECDSA P-256 private key. Stored encrypted in Vault; private key bytes never enter sandboxes."
                        } else {
                            "Stored encrypted in Vault and injected only on matching outbound rules. Draft policy edits are preserved."
                        }
                    }
                    div { class: "fields-grid",
                        label { "Secret name"
                            input {
                                aria_label: "Inline secret name",
                                value: secret_label(),
                                placeholder: if is_git_ssh { "GitHub deploy key" } else { "Anthropic production key" },
                                oninput: move |ev| secret_label.set(ev.value()),
                                onkeydown: make_enter_handler(),
                            }
                        }
                        label { "Slot identifier"
                            input {
                                aria_label: "Inline slot identifier",
                                value: new_slot(),
                                placeholder: if is_git_ssh { "github_ssh" } else { "anthropic_api" },
                                oninput: move |ev| new_slot.set(ev.value()),
                                onkeydown: make_enter_handler(),
                            }
                        }
                    }
                    if is_git_ssh {
                        label { "Private key (Ed25519 or ECDSA P-256)"
                            textarea {
                                aria_label: "Inline SSH private key",
                                rows: 4,
                                value: secret_value(),
                                oninput: move |ev| secret_value.set(ev.value()),
                            }
                        }
                    } else {
                        label { "Secret value"
                            input {
                                aria_label: "Inline secret value",
                                r#type: "password",
                                autocomplete: "new-password",
                                value: secret_value(),
                                oninput: move |ev| secret_value.set(ev.value()),
                                onkeydown: make_enter_handler(),
                            }
                        }
                    }
                    if !profiles.is_empty() {
                        fieldset { class: "slot-profiles",
                            legend { "Allowed profiles" }
                            for doc in profiles.iter() {
                                {
                                    let pid = doc.value.id;
                                    let checked = selected_profiles.read().contains(&pid);
                                    let name = doc.value.name.clone();
                                    rsx! {
                                        label { key: "{pid}", class: "check",
                                            input {
                                                r#type: "checkbox",
                                                checked,
                                                onchange: move |ev| {
                                                    let mut set = selected_profiles.write();
                                                    if ev.checked() {
                                                        set.insert(pid);
                                                    } else {
                                                        set.remove(&pid);
                                                    }
                                                },
                                            }
                                            "{name}"
                                        }
                                    }
                                }
                            }
                        }
                        label { class: "check",
                            input {
                                r#type: "checkbox",
                                checked: bind_to_profiles(),
                                onchange: move |ev| bind_to_profiles.set(ev.checked()),
                            }
                            "Also bind slot to selected profiles (zero extra setup)"
                        }
                    }
                    if !status().is_empty() {
                        p { class: "field-help", role: "alert", "{status}" }
                    }
                    div { class: "slot-picker-row",
                        button {
                            r#type: "button",
                            class: "primary",
                            disabled: busy(),
                            onclick: {
                                let mut save = save_secret;
                                move |_| save()
                            },
                            if busy() { "Saving secret…" } else { "Save & bind slot" }
                        }
                    }
                }
            }
        }
    }
}
