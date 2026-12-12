use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::Principal;
use gatehouse_wire::{
    ActorId, ForgeKind, ForgePermission, GitConnectionInput, GitConnectionRecord, ProfileId,
};

use super::form_fields::FormState;
use super::model::ensure_draft;

pub(super) fn use_connection_form_state(
    existing: Option<&GitConnectionRecord>,
    principal: &Principal,
) -> FormState {
    FormState {
        id: use_signal(|| existing.map_or_else(String::new, |r| r.id.clone())),
        label: use_signal(|| existing.map_or_else(String::new, |r| r.label.clone())),
        kind: use_signal(|| existing.map_or(ForgeKind::Github, |r| r.kind)),
        repository: use_signal(|| existing.map_or_else(String::new, |r| r.repository.clone())),
        api_url: use_signal(|| existing.and_then(|r| r.api.clone()).unwrap_or_default()),
        profile: use_signal(|| existing.map(|r| r.profile.to_string()).unwrap_or_default()),
        actor: use_signal(|| existing.map_or(principal.actor_id, |r| r.actor).to_string()),
        permissions: use_signal(|| {
            existing.map_or_else(
                || {
                    BTreeSet::from([
                        ForgePermission::Read,
                        ForgePermission::Open,
                        ForgePermission::Push,
                        ForgePermission::Review,
                    ])
                },
                |r| r.permissions.clone(),
            )
        }),
        api_cred: use_signal(|| {
            existing
                .and_then(|r| r.api_credential_id.clone())
                .unwrap_or_default()
        }),
        push_cred: use_signal(|| {
            existing
                .and_then(|r| r.push_credential_id.clone())
                .unwrap_or_default()
        }),
        push_username: use_signal(|| {
            existing
                .and_then(|r| r.push_username.clone())
                .unwrap_or_default()
        }),
        api_username: use_signal(|| {
            existing
                .and_then(|r| r.api_username.clone())
                .unwrap_or_default()
        }),
        reviewer_id: use_signal(|| {
            existing
                .and_then(|r| r.reviewer_id)
                .map(|u| u.to_string())
                .unwrap_or_default()
        }),
        enabled: use_signal(|| existing.is_none_or(|r| r.enabled)),
    }
}

pub(super) fn build_connection_input(
    state: &FormState,
    principal: &Principal,
) -> Result<GitConnectionInput, String> {
    let profile_id = (state.profile)()
        .parse::<ProfileId>()
        .map_err(|_| "Choose a profile.".to_owned())?;
    let actor_id = if principal.is_admin {
        (state.actor)()
            .parse::<ActorId>()
            .map_err(|_| "Choose a valid actor.".to_owned())?
    } else {
        principal.actor_id
    };
    let reviewer = if (state.reviewer_id)().trim().is_empty() {
        None
    } else {
        Some(
            (state.reviewer_id)()
                .trim()
                .parse::<uuid::Uuid>()
                .map_err(|_| "Reviewer ID must be a valid UUID.".to_owned())?,
        )
    };
    let opt_trim = |s: String| {
        let trimmed = s.trim().to_owned();
        (!trimmed.is_empty()).then_some(trimmed)
    };
    let current_kind = (state.kind)();
    let input = GitConnectionInput {
        id: (state.id)().trim().to_owned(),
        label: (state.label)().trim().to_owned(),
        kind: current_kind,
        repository: (state.repository)().trim().to_owned(),
        api: (current_kind != ForgeKind::Git)
            .then(|| opt_trim((state.api_url)()))
            .flatten(),
        actor: actor_id,
        profile: profile_id,
        permissions: (state.permissions)(),
        api_credential_id: (current_kind != ForgeKind::Git)
            .then(|| opt_trim((state.api_cred)()))
            .flatten(),
        push_credential_id: opt_trim((state.push_cred)()),
        push_username: opt_trim((state.push_username)()),
        api_username: (current_kind == ForgeKind::Bitbucket)
            .then(|| opt_trim((state.api_username)()))
            .flatten(),
        reviewer_id: (current_kind == ForgeKind::Azure)
            .then_some(reviewer)
            .flatten(),
        enabled: (state.enabled)(),
    };
    ensure_draft(&input)?;
    Ok(input)
}
