use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{
    Client, CreateCrossSessionGrant, CrossSessionAccessGrant, SessionSummary,
};
use gatehouse_wire::{CrossSessionPermission, SessionId};

use super::format::{
    format_unix_time, parse_grant_ttl_seconds, permission_label, short_session_id,
};

#[component]
pub(super) fn GrantsSection(
    client: Client,
    session: SessionId,
    grants: Vec<CrossSessionAccessGrant>,
    allow_explicit_grants: bool,
    is_runtime_available: bool,
    onupdated: EventHandler<()>,
) -> Element {
    let mut target_id = use_signal(String::new);
    let mut read_transcript = use_signal(|| true);
    let mut read_files = use_signal(|| false);
    let mut send_message = use_signal(|| false);
    let mut ttl_minutes = use_signal(|| "60".to_owned());
    let mut busy = use_signal(|| false);
    let mut revoking = use_signal(|| Option::<SessionId>::None);
    let mut error = use_signal(String::new);

    let catalog_api = client.clone();
    let owned_sessions = use_resource(move || {
        let api = catalog_api.clone();
        async move {
            api.catalog_all::<SessionSummary>("sessions")
                .await
                .map(|rows| {
                    let summaries: Vec<SessionSummary> =
                        rows.into_iter().map(|doc| doc.value).collect();
                    let source_owner = summaries
                        .iter()
                        .find(|row| row.id == session)
                        .map(|row| row.owner_id);
                    summaries
                        .into_iter()
                        .filter(|row| {
                            row.id != session
                                && !row.archived
                                && source_owner.is_none_or(|owner| row.owner_id == owner)
                        })
                        .collect::<Vec<_>>()
                })
        }
    });

    let revoke_api = client.clone();
    let revoke = move |target: SessionId| {
        if revoking().is_some() {
            return;
        }
        revoking.set(Some(target));
        error.set(String::new());
        let api = revoke_api.clone();
        spawn(async move {
            match api.revoke_cross_session_access(session, target).await {
                Ok(()) => onupdated.call(()),
                Err(err) => error.set(err.to_string()),
            }
            revoking.set(None);
        });
    };

    let grant_api = client;
    rsx! {
        section { class: "at-section", aria_label: "Cross-session grants",
            div { class: "at-section-head",
                h3 { "Cross-session grants ({grants.len()})" }
            }

            if grants.is_empty() {
                p { class: "at-muted", "No active explicit cross-session grants." }
            } else {
                ul { class: "at-list",
                    for grant in &grants {
                        {
                            let target = grant.target_session_id;
                            let perms = grant
                                .permissions
                                .iter()
                                .map(|p| permission_label(*p))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let expiry = grant
                                .expires_at_unix_seconds
                                .map_or_else(|| "Session lifetime".to_owned(), format_unix_time);
                            let is_revoking = revoking() == Some(target);
                            let mut do_revoke = revoke.clone();
                            rsx! {
                                li { key: "{target}",
                                    div { class: "at-list-main",
                                        a { href: "/sessions/{target}", title: "{target}", "{short_session_id(target)}" }
                                        small { "{perms} · expires {expiry}" }
                                    }
                                    button {
                                        r#type: "button",
                                        disabled: is_revoking,
                                        onclick: move |_| do_revoke(target),
                                        if is_revoking { "Revoking..." } else { "Revoke" }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if allow_explicit_grants && is_runtime_available {
                form {
                    class: "at-grant-form",
                    onsubmit: move |event| {
                        event.prevent_default();
                        if busy() {
                            return;
                        }
                        let Ok(target) = target_id().parse::<SessionId>() else {
                            error.set("Select a target session owned by you.".to_owned());
                            return;
                        };
                        let mut permissions = BTreeSet::new();
                        if read_transcript() {
                            permissions.insert(CrossSessionPermission::ReadTranscript);
                        }
                        if read_files() {
                            permissions.insert(CrossSessionPermission::ReadFiles);
                        }
                        if send_message() {
                            permissions.insert(CrossSessionPermission::SendMessage);
                        }
                        if permissions.is_empty() {
                            error.set("Select at least one permission.".to_owned());
                            return;
                        }
                        let expires_in_seconds = match parse_grant_ttl_seconds(&ttl_minutes()) {
                            Ok(value) => value,
                            Err(msg) => {
                                error.set(msg.to_owned());
                                return;
                            }
                        };
                        let request = CreateCrossSessionGrant {
                            target_session_id: target,
                            permissions,
                            expires_in_seconds,
                        };
                        busy.set(true);
                        error.set(String::new());
                        let api = grant_api.clone();
                        spawn(async move {
                            match api.grant_cross_session_access(session, &request).await {
                                Ok(_) => {
                                    target_id.set(String::new());
                                    onupdated.call(());
                                }
                                Err(err) => error.set(err.to_string()),
                            }
                            busy.set(false);
                        });
                    },
                    select {
                        aria_label: "Target session",
                        value: target_id(),
                        onchange: move |e| target_id.set(e.value()),
                        option { value: "", "Grant access to your session..." }
                        if let Some(Ok(rows)) = &*owned_sessions.read_unchecked() {
                            for row in rows {
                                option {
                                    key: "{row.id}",
                                    value: "{row.id}",
                                    if row.title.trim().is_empty() {
                                        "{short_session_id(row.id)} ({row.harness})"
                                    } else {
                                        "{row.title} ({short_session_id(row.id)})"
                                    }
                                }
                            }
                        }
                    }
                    div { class: "at-perm-row",
                        label {
                            input { r#type: "checkbox", checked: read_transcript(), onchange: move |e| read_transcript.set(e.checked()) }
                            "Transcript"
                        }
                        label {
                            input { r#type: "checkbox", checked: read_files(), onchange: move |e| read_files.set(e.checked()) }
                            "Files"
                        }
                        label {
                            input { r#type: "checkbox", checked: send_message(), onchange: move |e| send_message.set(e.checked()) }
                            "Message"
                        }
                    }
                    div { class: "at-inline-controls",
                        input {
                            aria_label: "Grant expiry minutes",
                            r#type: "number",
                            min: 1,
                            max: 10_080,
                            value: ttl_minutes(),
                            oninput: move |e| ttl_minutes.set(e.value()),
                            placeholder: "TTL min",
                        }
                        button { r#type: "submit", disabled: busy() || target_id().is_empty(), "Grant access" }
                    }
                }
            } else if !allow_explicit_grants {
                p { class: "at-muted", "Live explicit grants are disabled by policy." }
            }

            if !error().is_empty() {
                p { class: "at-error", role: "alert", "{error}" }
            }
        }
    }
}
