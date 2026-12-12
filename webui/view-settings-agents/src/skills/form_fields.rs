use dioxus::prelude::*;
use gatehouse_webui_api::CredentialRecord;
use gatehouse_wire::{AssetKind, AssetRefreshPolicy};

use super::draft::SkillDraft;

/// Source-specific input fields for static and remote catalog assets.
#[component]
pub(super) fn SourceFields(mut value: Signal<SkillDraft>) -> Element {
    let current = value.read().clone();
    if !current.is_remote() {
        return rsx! {
            label { class: "full",
                if current.asset_kind == AssetKind::Skill { "SKILL.md" } else { "Content" }
                textarea {
                    required: true,
                    rows: 12,
                    value: current.content.clone(),
                    oninput: move |e| value.write().content = e.value(),
                }
            }
        };
    }
    match current.source_kind.as_str() {
        "git" => rsx! {
            label { class: "full", "Repository URL"
                input {
                    r#type: "url",
                    required: true,
                    value: current.url.clone(),
                    oninput: move |e| value.write().url = e.value(),
                }
            }
            label { "Revision"
                input {
                    required: true,
                    value: current.revision.clone(),
                    oninput: move |e| value.write().revision = e.value(),
                }
            }
            label { "Skill directory or SKILL.md path"
                input {
                    required: current.asset_kind == AssetKind::Skill,
                    placeholder: "skills/review",
                    value: current.path.clone(),
                    oninput: move |e| value.write().path = e.value(),
                }
            }
            p { class: "full", "GitHub, GitLab, and allowlisted Git hosts are supported. Include a branch, tag, or commit." }
        },
        "archive" => rsx! {
            label { class: "full", "Archive HTTPS URL"
                input {
                    r#type: "url",
                    required: true,
                    placeholder: "https://assets.example.com/bundle.tar.gz",
                    value: current.url.clone(),
                    oninput: move |e| value.write().url = e.value(),
                }
            }
            label { class: "full", "Archive subpath (optional)"
                input {
                    placeholder: "skills/review",
                    value: current.path.clone(),
                    oninput: move |e| value.write().path = e.value(),
                }
            }
        },
        "oci" => rsx! {
            label { class: "full", "OCI digest-pinned reference"
                input {
                    required: true,
                    placeholder: "registry.example.com/org/skill@sha256:...",
                    value: current.url.clone(),
                    oninput: move |e| value.write().url = e.value(),
                }
            }
            label { class: "full", "Artifact subpath (optional)"
                input {
                    placeholder: "skills/review",
                    value: current.path.clone(),
                    oninput: move |e| value.write().path = e.value(),
                }
            }
        },
        _ => rsx! {
            label { class: "full", "HTTPS URL"
                input {
                    r#type: "url",
                    required: true,
                    value: current.url.clone(),
                    oninput: move |e| value.write().url = e.value(),
                }
            }
        },
    }
}

/// Remote refresh mode, Vault `AssetFetch` credential picker, and SHA-256 pin fields.
#[component]
pub(super) fn RemotePolicyFields(
    mut value: Signal<SkillDraft>,
    loaded_creds: Vec<CredentialRecord>,
    eligible_creds: Vec<(CredentialRecord, Vec<String>)>,
    mismatch: Option<String>,
) -> Element {
    let current = value.read().clone();
    let is_sha256_required = current.is_sha256_required();
    rsx! {
        fieldset { class: "full asset-refresh-fieldset",
            legend { "Refresh mode" }
            label { class: "check choice-row",
                input {
                    r#type: "radio",
                    name: "asset-refresh-policy",
                    value: "manual",
                    checked: current.refresh_policy == AssetRefreshPolicy::Manual,
                    onchange: move |_| value.write().refresh_policy = AssetRefreshPolicy::Manual,
                }
                span {
                    "Manual"
                    small { "Fetch on save and pin SHA-256; refetch on demand" }
                }
            }
            label { class: "check choice-row",
                input {
                    r#type: "radio",
                    name: "asset-refresh-policy",
                    value: "on_attach",
                    checked: current.refresh_policy == AssetRefreshPolicy::OnAttach,
                    onchange: move |_| value.write().refresh_policy = AssetRefreshPolicy::OnAttach,
                }
                span {
                    "Refetch on attach"
                    small { "Fetch a fresh verified copy automatically when starting a session" }
                }
            }
        }
        label { class: "full", "Credential reference"
            select {
                aria_label: "Asset credential",
                value: current.credential_id.clone(),
                onchange: move |e| value.write().set_credential(e.value(), &loaded_creds),
                option { value: "", selected: current.credential_id.is_empty(), "None (public)" }
                for (record, recipients) in &eligible_creds {
                    option {
                        value: record.metadata.id.clone(),
                        selected: current.credential_id == record.metadata.id,
                        {credential_option_text(record, recipients, &current.id)}
                    }
                }
            }
            small {
                "Only Asset download secrets are listed. "
                mochiba_webui_settings_core::shared::SetupLink {
                    page: "secrets".to_owned(),
                    label: "Manage secrets".to_owned(),
                }
            }
        }
        if let Some(warning) = mismatch {
            p { role: "alert", class: "full settings-notice settings-error", "{warning}" }
        }
        label { class: "full",
            if is_sha256_required {
                "Expected SHA-256 (required for on-attach plugins)"
            } else {
                "Expected SHA-256 (optional)"
            }
            input {
                aria_label: "Expected SHA-256",
                required: is_sha256_required,
                placeholder: "64-character lowercase hex digest",
                value: current.expected_sha256.clone(),
                oninput: move |e| value.write().expected_sha256 = e.value(),
            }
        }
    }
}

fn credential_option_text(
    record: &CredentialRecord,
    recipients: &[String],
    asset_id: &str,
) -> String {
    let trimmed = asset_id.trim();
    let status = if !record.metadata.is_active {
        " · inactive"
    } else if recipients.iter().any(|recipient| recipient == trimmed) {
        " · matches Asset ID"
    } else {
        ""
    };
    format!(
        "{} (source: {}{status})",
        record.metadata.label,
        recipients.join(", ")
    )
}
