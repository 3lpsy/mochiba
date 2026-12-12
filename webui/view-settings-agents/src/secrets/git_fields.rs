use super::scope::SecretDraft;
use dioxus::prelude::*;
use gatehouse_wire::{GitCredentialKind, GitCredentialValue};

pub(super) fn encode(
    kind: GitCredentialKind,
    username: String,
    value: String,
) -> Result<String, String> {
    let payload = match kind {
        GitCredentialKind::HttpsToken => GitCredentialValue::HttpsToken {
            username,
            token: value,
        },
        GitCredentialKind::SshKey => GitCredentialValue::SshKey { private_key: value },
    };
    payload.ensure_kind(kind).map_err(str::to_owned)?;
    serde_json::to_string(&payload).map_err(|_| "Could not prepare the Git credential.".into())
}

#[component]
pub(super) fn GitFields(
    mut value: Signal<SecretDraft>,
    mut secret: Signal<String>,
    mut username: Signal<String>,
    existing: bool,
    external: bool,
) -> Element {
    let is_ssh = value.read().git_kind == GitCredentialKind::SshKey;
    rsx! {
        label { class: "full", "Repository URL"
            input {
                aria_label: "Git secret repository URL",
                required: true,
                r#type: "url",
                value: value.read().repository.clone(),
                placeholder: if is_ssh { "ssh://git@git.example.com/team/project.git" } else { "https://git.example.com/team/project.git" },
                oninput: move |e| value.write().repository = e.value(),
            }
        }
        mochiba_webui_component_ui::FormTabs {
            id: "git-auth-kind",
            label: "Git authentication",
            tabs: vec![("https".into(), "HTTPS token".into()), ("ssh".into(), "SSH key".into())],
            selected: if is_ssh { "ssh" } else { "https" },
            disabled: existing,
            onchange: move |kind| {
                let next_ssh = kind == "ssh";
                value.write().git_kind = if next_ssh { GitCredentialKind::SshKey } else { GitCredentialKind::HttpsToken };
                if !next_ssh {
                    value.write().git_ssh_proxy_enabled = false;
                }
                secret.set(String::new());
            },
        }
        if !external && is_ssh {
            label { class: "full", if existing { "Replacement private key (optional)" } else { "Private key" }
                textarea {
                    aria_label: "Git private key",
                    rows: 7,
                    required: !existing,
                    autocomplete: "off",
                    spellcheck: false,
                    value: secret(),
                    oninput: move |e| secret.set(e.value()),
                }
            }
            small { class: "full", "Use an unencrypted Ed25519 or ECDSA P-256 private key (RSA SHA-1 is rejected by the filtered SSH agent proxy)." }
        } else if !external {
            label { class: "full", "Git username"
                input {
                    aria_label: "Git username",
                    required: !existing || !secret().is_empty(),
                    autocomplete: "off",
                    value: username(),
                    placeholder: "git",
                    oninput: move |e| username.set(e.value()),
                }
                small { "Your Git service's token username, for example git or oauth2. Re-enter it when replacing a token." }
            }
            label { class: "full", if existing { "Replacement token (optional)" } else { "Access token" }
                input {
                    aria_label: "Git access token",
                    r#type: "password",
                    required: !existing,
                    autocomplete: "new-password",
                    value: secret(),
                    oninput: move |e| secret.set(e.value()),
                }
            }
        }
        if is_ssh {
            label { class: "check full",
                input {
                    r#type: "checkbox",
                    checked: value.read().git_ssh_proxy_enabled,
                    onchange: move |e| value.write().git_ssh_proxy_enabled = e.checked(),
                }
                "Enable in-session Git SSH Proxy (filtered SSH_AUTH_SOCK; private key never enters sandboxes)"
            }
            if value.read().git_ssh_proxy_enabled {
                label { class: "full", "Git SSH Proxy credential slot"
                    input {
                        aria_label: "Git SSH proxy slot",
                        required: true,
                        placeholder: "github_ssh",
                        value: value.read().git_ssh_slot.clone(),
                        oninput: move |e| value.write().git_ssh_slot = e.value(),
                    }
                    small { "Requires an Ed25519 or ECDSA P-256 key. Bind this slot in an egress policy Git SSH rule." }
                }
            }
        }
        p { class: "full field-help", "Scoped to this repository URL. Acquisition services and the filtered Git SSH proxy use the key without exposing private bytes to sandboxes." }
    }
}
