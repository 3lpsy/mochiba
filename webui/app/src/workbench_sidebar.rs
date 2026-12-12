//! Collapsible sessions sidebar with search, archive switch, settings entry, and logout.

use std::cell::Cell;
use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, SessionEndStatus, SessionSummary};
use gatehouse_wire::{ActorId, SessionId};
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_provider_workbench::{
    clear_user_persistence, effective_end_status, is_phone, navigation, session_label,
};

#[component]
#[allow(clippy::too_many_arguments)]
pub(crate) fn SessionSidebar(
    client: Client,
    actor_id: ActorId,
    signed_out: Rc<Cell<bool>>,
    owner: crate::auth_owner::AuthOwner,
    generation: u64,
    sessions: Signal<Vec<Document<SessionSummary>>>,
    endings: Signal<std::collections::BTreeMap<SessionId, SessionEndStatus>>,
    mut selected: Signal<Option<SessionId>>,
    mut left: Signal<bool>,
    mut settings: Signal<bool>,
    mut editing: Signal<bool>,
    mut error: Signal<String>,
    on_logout: EventHandler<()>,
) -> Element {
    let mut search = use_signal(String::new);
    let mut archived = use_signal(|| false);

    let needle = search().to_lowercase();
    let mut rows: Vec<_> = sessions
        .read()
        .iter()
        .filter(|row| {
            row.value.archived == archived()
                && (needle.is_empty()
                    || row.value.title.to_lowercase().contains(&needle)
                    || row.value.project.to_lowercase().contains(&needle)
                    || row
                        .value
                        .workspace_label
                        .as_ref()
                        .is_some_and(|label| label.to_lowercase().contains(&needle))
                    || row.value.workspace.to_lowercase().contains(&needle))
        })
        .cloned()
        .collect();
    rows.sort_by_key(|row| (row.value.section, row.value.project.to_lowercase()));
    let mut previous = None;
    let grouped: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let group = (row.value.section, row.value.project.clone());
            let heading = (previous.as_ref() != Some(&group)).then(|| {
                if group.1.is_empty() {
                    group.0.label().to_owned()
                } else {
                    format!("{} · {}", group.0.label(), group.1)
                }
            });
            previous = Some(group);
            (heading, row)
        })
        .collect();
    let no_rows = grouped.is_empty();
    let logout_client = client.clone();

    rsx! {
        aside { id: "sessions-panel", class: "session-sidebar", aria_label: "Sessions",
            mochiba_webui_component_panel_resize::ResizeHandle { axis: mochiba_webui_component_panel_resize::Axis::Left }
            div { class: "session-browser",
                label { class: "session-search", Icon { kind: Glyph::Search }
                    input { r#type: "search", placeholder: "Search sessions", aria_label: "Search sessions", value: search, oninput: move |e| search.set(e.value()) }
                }
                button {
                    class: "icon-control archive-switch",
                    aria_pressed: archived(),
                    title: if archived() { "Show active sessions" } else { "Show archived sessions" },
                    aria_label: if archived() { "Show active sessions" } else { "Show archived sessions" },
                    onclick: move |_| archived.toggle(),
                    Icon { kind: Glyph::Archive }
                }
            }
            nav {
                for (heading, row) in grouped {
                    div { key: "{row.id}",
                        if let Some(heading) = heading {
                            h3 { class: "thread-group", if archived() { "Archived · " } "{heading}" }
                        }
                        button {
                            class: match (selected() == Some(row.value.id), row.value.parent_session_id.is_some()) {
                                (true, true) => "session-link active is-child",
                                (true, false) => "session-link active",
                                (false, true) => "session-link is-child",
                                (false, false) => "session-link",
                            },
                            title: row.value.parent_session_id.map(|parent| format!("Spawned child (depth {}, parent {})", row.value.spawn_depth, parent)),
                            onclick: move |_| {
                                selected.set(Some(row.value.id));
                                settings.set(false);
                                editing.set(false);
                                if let Err(failure) = navigation::push_session(Some(row.value.id)) {
                                    error.set(failure);
                                }
                                if is_phone() { left.set(false); }
                            },
                            strong { {session_label(&row.value)} }
                            small {
                                "{row.value.harness} · "
                                {match effective_end_status(row.value.end_status, endings.read().get(&row.value.id).copied()) {
                                    Some(SessionEndStatus::Ending) => "ending",
                                    Some(SessionEndStatus::Ended) => "ended",
                                    Some(SessionEndStatus::RetryRequired) => "cleanup retry needed",
                                    None => row.value.status.as_str(),
                                }}
                                if row.value.parent_session_id.is_some() {
                                    if row.value.spawned_by_agent { " · agent child d{row.value.spawn_depth}" }
                                    else { " · child d{row.value.spawn_depth}" }
                                }
                            }
                        }
                    }
                }
                if no_rows {
                    p { class: "empty-small",
                        if !search().is_empty() { "No matching sessions." }
                        else if archived() { "No archived sessions." }
                        else { "No sessions yet." }
                    }
                }
            }
            footer {
                button {
                    class: "settings-entry",
                    onclick: move |_| {
                        if let Err(failure) = gatehouse_webui_settings::open_settings() { error.set(failure); }
                        settings.set(true);
                        if is_phone() { left.set(false); }
                    },
                    Icon { kind: Glyph::Settings } "Settings"
                }
                button {
                    class: "icon-control",
                    aria_label: "Sign out",
                    title: "Sign out",
                    onclick: move |_| {
                        let Some(logout) = owner.begin_logout(generation) else { return; };
                        let client = logout_client.clone();
                        let signed_out = Rc::clone(&signed_out);
                        spawn(async move {
                            crate::pwa::cleanup_push_on_sign_out(&client, actor_id).await;
                            match client.logout().await {
                                Ok(_) | Err(gatehouse_webui_api::ApiError::Unauthenticated) => {
                                    if logout.ensure_completed() {
                                        signed_out.set(true);
                                        clear_user_persistence(actor_id);
                                        on_logout.call(());
                                    }
                                }
                                Err(e) => error.set(e.to_string()),
                            }
                        });
                    },
                    Icon { kind: Glyph::SignOut }
                }
            }
        }
    }
}
