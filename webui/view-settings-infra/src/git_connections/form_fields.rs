use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{CredentialRecord, Document, Principal, Profile};
use gatehouse_wire::{ForgeKind, ForgePermission};
use mochiba_webui_settings_core::shared::UserSummary;

use super::model::{ALL_KINDS, ALL_PERMISSIONS, kind_id, parse_kind};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct FormState {
    pub id: Signal<String>,
    pub label: Signal<String>,
    pub kind: Signal<ForgeKind>,
    pub repository: Signal<String>,
    pub api_url: Signal<String>,
    pub profile: Signal<String>,
    pub actor: Signal<String>,
    pub permissions: Signal<BTreeSet<ForgePermission>>,
    pub api_cred: Signal<String>,
    pub push_cred: Signal<String>,
    pub push_username: Signal<String>,
    pub api_username: Signal<String>,
    pub reviewer_id: Signal<String>,
    pub enabled: Signal<bool>,
}

#[component]
pub(super) fn GitConnectionFields(
    mut state: FormState,
    principal: Principal,
    is_existing: bool,
    busy: bool,
    profiles: Vec<Document<Profile>>,
    users: Vec<Document<UserSummary>>,
    git_creds: Vec<CredentialRecord>,
    on_kind_or_repo: EventHandler<(ForgeKind, String)>,
) -> Element {
    let current_kind = (state.kind)();
    rsx! {
        fieldset { class: "management-fields full", disabled: busy,
            label { "Connection ID"
                input { required: true, disabled: is_existing, maxlength: 128, placeholder: "github-main", value: (state.id)(), oninput: move |e| state.id.set(e.value()) }
            }
            label { "Label"
                input { required: true, maxlength: 128, placeholder: "Mochiba main repo", value: (state.label)(), oninput: move |e| state.label.set(e.value()) }
            }
            label { "Host kind"
                select {
                    value: kind_id(current_kind),
                    onchange: move |e| {
                        let next = parse_kind(&e.value());
                        state.kind.set(next);
                        on_kind_or_repo.call((next, (state.repository)()));
                    },
                    for (k, text) in ALL_KINDS {
                        option { value: kind_id(k), "{text}" }
                    }
                }
            }
            label { "Profile"
                select { required: true, value: (state.profile)(), onchange: move |e| state.profile.set(e.value()),
                    option { value: "", "Choose a profile" }
                    for row in profiles.iter().filter(|r| r.value.enabled || r.value.id.to_string() == (state.profile)()) {
                        option { key: "{row.id}", value: "{row.value.id}", "{row.value.name}" }
                    }
                }
            }
            label { class: "full", "Repository HTTPS URL"
                input {
                    required: true,
                    placeholder: "https://github.com/org/repo.git",
                    value: (state.repository)(),
                    oninput: move |e| {
                        let v = e.value();
                        state.repository.set(v.clone());
                        on_kind_or_repo.call(((state.kind)(), v));
                    },
                }
            }
            if current_kind != ForgeKind::Git {
                label { class: "full", "Forge API URL"
                    input { required: true, placeholder: "https://api.github.com/repos/org/repo", value: (state.api_url)(), oninput: move |e| state.api_url.set(e.value()) }
                }
            }
            if principal.is_admin {
                label { class: "full", "Owner actor"
                    select { value: (state.actor)(), onchange: move |e| state.actor.set(e.value()),
                        option { value: "{principal.actor_id}", "Your account ({principal.actor_id})" }
                        for u in users.iter().filter(|u| u.value.enabled && u.value.principal.actor_id != principal.actor_id) {
                            option { key: "{u.id}", value: "{u.value.principal.actor_id}", "{u.value.username}" }
                        }
                    }
                }
            }
            div { class: "full",
                h3 { "Permissions" }
                div { class: "choice-list",
                    for (perm, text) in ALL_PERMISSIONS {
                        if current_kind != ForgeKind::Git || perm == ForgePermission::Push {
                            label { class: "check choice-row",
                                input {
                                    r#type: "checkbox",
                                    checked: state.permissions.read().contains(&perm),
                                    onchange: move |e| {
                                        if e.checked() {
                                            state.permissions.write().insert(perm);
                                        } else {
                                            state.permissions.write().remove(&perm);
                                        }
                                    },
                                }
                                "{text}"
                            }
                        }
                    }
                }
            }
            if current_kind != ForgeKind::Git {
                label { "API Vault credential"
                    select { required: true, value: (state.api_cred)(), onchange: move |e| state.api_cred.set(e.value()),
                        option { value: "", "Choose a Git hosting or HTTPS Git secret" }
                        for cred in &git_creds {
                            option { key: "{cred.metadata.id}", value: "{cred.metadata.id}", "{cred.metadata.label} ({cred.metadata.id})" }
                        }
                    }
                }
            }
            label { if current_kind == ForgeKind::Git { "Push Vault credential" } else { "Push Vault credential (optional override)" }
                select { required: current_kind == ForgeKind::Git, value: (state.push_cred)(), onchange: move |e| state.push_cred.set(e.value()),
                    option { value: "", if current_kind == ForgeKind::Git { "Choose a Git secret" } else { "Reuse API credential" } }
                    for cred in &git_creds {
                        option { key: "push-{cred.metadata.id}", value: "{cred.metadata.id}", "{cred.metadata.label} ({cred.metadata.id})" }
                    }
                }
            }
            label { "Push username (optional)"
                input { maxlength: 256, placeholder: "git", value: (state.push_username)(), oninput: move |e| state.push_username.set(e.value()) }
            }
            if current_kind == ForgeKind::Bitbucket {
                label { "Bitbucket API username"
                    input { maxlength: 256, value: (state.api_username)(), oninput: move |e| state.api_username.set(e.value()) }
                }
            }
            if current_kind == ForgeKind::Azure && state.permissions.read().contains(&ForgePermission::Review) {
                label { class: "full", "Azure Reviewer UUID"
                    input { required: true, placeholder: "00000000-0000-0000-0000-000000000000", value: (state.reviewer_id)(), oninput: move |e| state.reviewer_id.set(e.value()) }
                }
            }
            label { class: "check choice-row full",
                input { r#type: "checkbox", checked: (state.enabled)(), onchange: move |e| state.enabled.set(e.checked()) }
                "Enabled"
            }
        }
    }
}
