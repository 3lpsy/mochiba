use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal, Profile, Revision};
use gatehouse_wire::{ForgeKind, ForgePermission, GitConnectionRecord};
use mochiba_webui_settings_core::{
    navigation::Route,
    shared::{Notice, UserSummary, catalog},
};

use super::form_fields::GitConnectionFields;
use super::form_state::{build_connection_input, use_connection_form_state};
use super::model::{is_git_credential, suggest_api_url};

#[component]
pub(super) fn GitConnectionForm(
    client: Client,
    principal: Principal,
    existing: Option<GitConnectionRecord>,
    onnavigate: EventHandler<Route>,
    ondone: EventHandler<()>,
    oncancel: EventHandler<()>,
) -> Element {
    let is_existing = existing.is_some();
    let expected_revision = existing.as_ref().and_then(|r| r.revision);
    let mut state = use_connection_form_state(existing.as_ref(), &principal);
    let mut last_suggested = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);

    let api_profiles = client.clone();
    let profiles = use_resource(move || {
        let api = api_profiles.clone();
        async move { api.catalog_all::<Profile>("profiles").await }
    });
    let api_creds = client.clone();
    let credentials = use_resource(move || {
        let api = api_creds.clone();
        async move { api.credentials().await }
    });
    let api_users = client.clone();
    let is_admin = principal.is_admin;
    let users = use_resource(move || {
        let api = api_users.clone();
        async move {
            if is_admin {
                catalog::<UserSummary>(&api, "users").await
            } else {
                Ok(vec![])
            }
        }
    });

    use_effect(move || {
        if (state.profile)().is_empty()
            && let Some(Ok(rows)) = profiles.read().as_ref()
            && let Some(first) = rows.iter().find(|r| r.value.enabled)
        {
            state.profile.set(first.value.id.to_string());
        }
    });

    let submit_client = client.clone();
    let submit_principal = principal.clone();
    let on_submit = move |event: FormEvent| {
        event.prevent_default();
        if busy() {
            return;
        }
        error.set(String::new());
        let input = match build_connection_input(&state, &submit_principal) {
            Ok(v) => v,
            Err(msg) => {
                error.set(msg);
                return;
            }
        };
        let api = submit_client.clone();
        busy.set(true);
        spawn(async move {
            match api
                .put_git_connection(&Revision {
                    expected_revision,
                    value: input,
                })
                .await
            {
                Ok(_) => ondone.call(()),
                Err(failure) => error.set(failure.to_string()),
            }
            busy.set(false);
        });
    };

    let git_creds: Vec<_> = credentials
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .map(|items| {
            items
                .iter()
                .filter(|c| is_git_credential(c))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let profile_rows = profiles
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .cloned()
        .unwrap_or_default();
    let user_rows = users
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .cloned()
        .unwrap_or_default();

    rsx! {
        div { class: "settings-heading",
            h2 { if is_existing { "Edit Git connection" } else { "New Git connection" } }
            button { r#type: "button", onclick: move |_| onnavigate.call(Route::Record { page: "secrets".into(), id: "new".into() }), "New Vault secret" }
        }
        form { class: "settings-form git-conn-form", onsubmit: on_submit,
            GitConnectionFields {
                state,
                principal,
                is_existing,
                busy: busy(),
                profiles: profile_rows,
                users: user_rows,
                git_creds,
                on_kind_or_repo: move |(next_kind, next_repo): (ForgeKind, String)| {
                    if next_kind == ForgeKind::Git {
                        state.api_url.set(String::new());
                        last_suggested.set(String::new());
                        state.permissions.set(BTreeSet::from([ForgePermission::Push]));
                    } else if let Some(suggested) = suggest_api_url(next_kind, &next_repo)
                        && ((state.api_url)().trim().is_empty() || (state.api_url)() == last_suggested())
                    {
                        state.api_url.set(suggested.clone());
                        last_suggested.set(suggested);
                    }
                },
            }
            div { class: "full settings-actions",
                button { r#type: "submit", class: "primary", disabled: busy(), "Save connection" }
                button { r#type: "button", disabled: busy(), onclick: move |_| oncancel.call(()), "Cancel" }
            }
            Notice { message: error() }
        }
    }
}
