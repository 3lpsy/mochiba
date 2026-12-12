use dioxus::prelude::*;
use gatehouse_webui_api::{Client, CredentialRecord, Revision};
use gatehouse_wire::{AssetKind, AssetPlacement};

use super::draft::SkillDraft;
use super::form_fields::{RemotePolicyFields, SourceFields};
use super::status::{
    asset_fetch_recipients, asset_kind_from_value, asset_kind_name, asset_kind_value,
};

const ALL_ASSET_KINDS: [AssetKind; 7] = [
    AssetKind::Skill,
    AssetKind::Instruction,
    AssetKind::Command,
    AssetKind::Agent,
    AssetKind::Configuration,
    AssetKind::Mcp,
    AssetKind::Plugin,
];

#[component]
pub(super) fn SkillForm(
    client: Client,
    draft: SkillDraft,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let original = use_signal(|| draft.clone());
    let mut value = use_signal(|| draft);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);

    let cred_api = client.clone();
    let credentials = use_resource(move || {
        let api = cred_api.clone();
        async move { api.credentials().await.unwrap_or_default() }
    });

    let current = value.read().clone();
    let loaded_creds: Vec<CredentialRecord> =
        credentials.read_unchecked().clone().unwrap_or_default();
    let eligible_creds: Vec<(CredentialRecord, Vec<String>)> = loaded_creds
        .iter()
        .filter_map(|record| {
            let recipients = asset_fetch_recipients(record);
            if recipients.is_empty()
                || (!record.metadata.is_active && current.credential_id != record.metadata.id)
            {
                return None;
            }
            let owned = recipients.into_iter().map(str::to_owned).collect();
            Some((record.clone(), owned))
        })
        .collect();
    let mismatch = current.credential_mismatch(&loaded_creds);
    let submit_creds = loaded_creds.clone();

    rsx! {
        form {
            class: "settings-form",
            onsubmit: move |event| {
                event.prevent_default();
                if busy() {
                    return;
                }
                let draft = value();
                let definition = match draft.build_definition(&submit_creds) {
                    Ok(def) => def,
                    Err(message) => {
                        error.set(message);
                        return;
                    }
                };
                let request = Revision {
                    expected_revision: draft.expected,
                    value: definition,
                };
                let api = client.clone();
                busy.set(true);
                error.set(String::new());
                spawn(async move {
                    match api.put_skill(&request).await {
                        Ok(_) => ondone.call(()),
                        Err(err) => error.set(err.to_string()),
                    }
                    busy.set(false);
                });
            },
            fieldset { class: "management-fields full", disabled: busy(),
                label { "Name"
                    input {
                        required: true,
                        maxlength: 128,
                        value: current.name.clone(),
                        oninput: move |e| value.write().set_name(e.value()),
                    }
                }
                label { "Asset ID"
                    input {
                        aria_label: "Asset ID",
                        required: true,
                        disabled: current.is_editing(),
                        placeholder: "org-coding-standards",
                        value: current.id.clone(),
                        oninput: move |e| value.write().set_id(e.value()),
                    }
                }
                label { "Asset kind"
                    select {
                        aria_label: "Asset kind",
                        value: asset_kind_value(current.asset_kind),
                        onchange: move |e| value.write().set_asset_kind(asset_kind_from_value(&e.value())),
                        for kind in ALL_ASSET_KINDS {
                            option {
                                value: asset_kind_value(kind),
                                selected: current.asset_kind == kind,
                                "{asset_kind_name(kind)}"
                            }
                        }
                    }
                }
                if current.asset_kind != AssetKind::Skill {
                    label { "Destination root"
                        select {
                            aria_label: "Destination root",
                            value: if current.placement == AssetPlacement::Workspace { "workspace" } else { "home" },
                            onchange: move |e| {
                                value.write().placement = if e.value() == "workspace" {
                                    AssetPlacement::Workspace
                                } else {
                                    AssetPlacement::Home
                                };
                            },
                            option { value: "home", selected: current.placement != AssetPlacement::Workspace, "Harness home" }
                            option { value: "workspace", selected: current.placement == AssetPlacement::Workspace, "Workspace" }
                        }
                    }
                    label { class: "full", "Relative destination path"
                        input {
                            aria_label: "Destination path",
                            required: true,
                            value: current.target.clone(),
                            placeholder: destination_placeholder(current.asset_kind),
                            oninput: move |e| value.write().target = e.value(),
                        }
                    }
                }
                mochiba_webui_component_ui::FormTabs {
                    id: "skill-source",
                    label: "Skill source",
                    tabs: vec![
                        ("inline".into(), "Static".into()),
                        ("url".into(), "Remote URL".into()),
                        ("git".into(), "Git repository".into()),
                        ("archive".into(), "Archive".into()),
                        ("oci".into(), "OCI".into()),
                    ],
                    selected: current.source_kind.clone(),
                    disabled: busy(),
                    onchange: move |kind| value.write().source_kind = kind,
                }
                SourceFields { value }
                if current.is_remote() {
                    RemotePolicyFields {
                        value,
                        loaded_creds,
                        eligible_creds,
                        mismatch: mismatch.clone(),
                    }
                }
                if current.asset_kind == AssetKind::Plugin {
                    label { class: "check full",
                        input {
                            r#type: "checkbox",
                            checked: current.is_approved,
                            onchange: move |e| value.write().is_approved = e.checked(),
                        }
                        "Approve executable plugin content"
                    }
                }
                label { class: "check full",
                    input {
                        r#type: "checkbox",
                        checked: current.enabled,
                        onchange: move |e| value.write().enabled = e.checked(),
                    }
                    "Available to profiles"
                }
            }
            p { "Gatehouse caches and verifies remote assets before orchestrators materialize them." }
            div { class: "settings-actions",
                button {
                    r#type: "submit",
                    class: "primary",
                    disabled: busy() || mismatch.is_some(),
                    if busy() { "Saving…" } else { "Save skill" }
                }
                mochiba_webui_settings_core::shared::CancelEdit {
                    dirty: value() != original(),
                    disabled: busy(),
                    oncancel,
                }
            }
            if !error().is_empty() {
                p { role: "alert", class: "settings-notice settings-error", "{error()}" }
            }
        }
    }
}

fn destination_placeholder(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Instruction => "AGENTS.md",
        AssetKind::Command => "commands/review.md",
        AssetKind::Agent => "agents/reviewer.md",
        AssetKind::Plugin => "plugins/review.js",
        AssetKind::Mcp => "mcp/servers.json",
        AssetKind::Configuration | AssetKind::Skill => "config/settings.json",
    }
}
