use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{Document, Principal};
use gatehouse_wire::{
    ActorId, NotificationAuthMode, NotificationDestinationInput, NotificationDestinationKind,
};
use mochiba_webui_settings_core::shared::UserSummary;

use super::model::{build_auth_mode, parse_headers, validate_destination_id};

pub(super) struct DraftInput {
    pub id: String,
    pub label: String,
    pub kind: NotificationDestinationKind,
    pub url: String,
    pub auth_kind: String,
    pub auth_header: String,
    pub credential_id: String,
    pub default_headers: String,
    pub enabled: bool,
    pub shared: bool,
    pub users: BTreeSet<ActorId>,
}

pub(super) fn build_destination_input(
    draft: DraftInput,
    principal: &Principal,
) -> Result<NotificationDestinationInput, String> {
    let id_val = validate_destination_id(&draft.id)?;
    if !draft.url.trim().starts_with("https://") {
        return Err("Destination URL must start with https://.".into());
    }
    let auth_mode = build_auth_mode(&draft.auth_kind, &draft.auth_header)?;
    let headers = parse_headers(&draft.default_headers)?;
    // Clear any stale credential binding when auth mode is None.
    let cred = if auth_mode == NotificationAuthMode::None {
        None
    } else {
        let trimmed = draft.credential_id.trim().to_owned();
        (!trimmed.is_empty()).then_some(trimmed)
    };
    if auth_mode != NotificationAuthMode::None && cred.is_none() {
        return Err("Select a Vault Notification credential for this auth mode.".into());
    }
    Ok(NotificationDestinationInput {
        id: id_val,
        label: draft.label.trim().to_owned(),
        kind: draft.kind,
        url: draft.url.trim().to_owned(),
        shared: principal.is_admin && draft.shared,
        users: if principal.is_admin {
            draft.users
        } else {
            BTreeSet::new()
        },
        enabled: draft.enabled,
        credential_id: cred,
        auth_mode,
        default_headers: headers,
    })
}

#[component]
pub(super) fn DestinationAccessFields(
    mut shared: Signal<bool>,
    mut users: Signal<BTreeSet<ActorId>>,
    all_users: Vec<Document<UserSummary>>,
) -> Element {
    rsx! {
        label { class: "check choice-row full",
            input { r#type: "checkbox", checked: shared(), onchange: move |e| shared.set(e.checked()) }
            "Shared across all users (requires Server-owned Vault secret if authenticated)"
        }
        if !all_users.is_empty() {
            div { class: "full",
                h4 { "Allowed users (optional)" }
                div { class: "choice-list",
                    for u in all_users.iter().filter(|u| u.value.enabled) {
                        label { key: "{u.id}", class: "check choice-row",
                            input {
                                r#type: "checkbox",
                                checked: users.read().contains(&u.value.principal.actor_id),
                                onchange: {
                                    let uid: ActorId = u.value.principal.actor_id;
                                    move |e| {
                                        if e.checked() {
                                            users.write().insert(uid);
                                        } else {
                                            users.write().remove(&uid);
                                        }
                                    }
                                },
                            }
                            "{u.value.username}"
                        }
                    }
                }
            }
        }
    }
}
