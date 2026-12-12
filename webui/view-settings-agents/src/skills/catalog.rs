use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document};
use gatehouse_wire::CachedSkill;
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_settings_core::navigation::Route;

use super::detail::SkillDetail;
use super::draft::SkillDraft;
use super::form::SkillForm;
use super::status::{
    asset_kind_tag, fetch_status_summary, format_bytes, format_timestamp_utc, refresh_policy_tag,
    short_sha256, source_label, total_cached_bytes,
};

/// Semantic list row for a skill or remote catalog asset with optional inline refetch action.
#[component]
pub(crate) fn CatalogRow(
    row: Document<CachedSkill>,
    is_admin: bool,
    is_refetching: bool,
    onnavigate: EventHandler<Route>,
    onrefetch: EventHandler<(String, String, u64)>,
) -> Element {
    let def = &row.value.definition;
    let is_remote = def.source.is_remote();
    let kind = asset_kind_tag(def.kind);
    let src = source_label(&def.source);
    let (is_ok, status_text) = fetch_status_summary(&row.value.last_fetch_status);
    let digest = short_sha256(&row.value.sha256);
    let fetched = format_timestamp_utc(row.value.fetched_at);
    let size = format_bytes(total_cached_bytes(&row.value));
    let row_id = row.id.clone();
    let refetch_id = row.id.clone();
    let refetch_name = def.name.clone();
    let revision = row.revision;
    let row_class = if is_admin && is_remote {
        "settings-row record-row settings-row-with-action"
    } else {
        "settings-row record-row"
    };

    rsx! {
        li { class: row_class,
            button {
                r#type: "button",
                class: "record-link",
                onclick: move |_| onnavigate.call(Route::Record {
                    page: "skills".to_owned(),
                    id: row_id.clone(),
                }),
                span {
                    strong { "{def.name}" }
                    small { class: "asset-meta-line",
                        span { "{kind} · {src}" }
                        if is_remote {
                            span { class: "asset-mode-tag", "{refresh_policy_tag(def.refresh_policy)}" }
                            span { class: "asset-digest", "{digest}" }
                            span { "{fetched}" }
                            span {
                                class: if is_ok { "asset-status-ok" } else { "asset-status-error" },
                                "{status_text}"
                            }
                        } else {
                            span { "{size}" }
                            span { class: "asset-digest", "{digest}" }
                        }
                        if !def.enabled {
                            span { "Disabled" }
                        }
                    }
                }
                span { class: "record-chevron", aria_hidden: "true", "›" }
            }
            if is_admin && is_remote {
                button {
                    r#type: "button",
                    class: "icon-btn-refetch",
                    aria_label: "Refetch {def.name}",
                    title: "Refetch remote asset",
                    disabled: is_refetching,
                    onclick: move |_| onrefetch.call((refetch_id.clone(), refetch_name.clone(), revision)),
                    Icon {
                        kind: Glyph::Refresh,
                        size: 15,
                        class: is_refetching.then_some("is-spinning"),
                    }
                }
            }
        }
    }
}

#[component]
pub fn Skills(
    client: Client,
    is_admin: bool,
    route: Route,
    onnavigate: EventHandler<Route>,
) -> Element {
    let api = client.clone();
    let mut rows = use_resource(move || {
        let api = api.clone();
        async move { api.skills().await }
    });
    let mut refetching_id = use_signal(|| Option::<String>::None);
    let mut feedback = use_signal(|| Option::<(bool, String)>::None);
    let refetch_client = client.clone();
    let onrefetch = use_callback(move |(id, name, revision): (String, String, u64)| {
        if refetching_id.read().is_some() {
            return;
        }
        let api = refetch_client.clone();
        refetching_id.set(Some(id.clone()));
        feedback.set(None);
        spawn(async move {
            match api.refetch_skill(&id, revision, false).await {
                Ok(resp) => {
                    feedback.set(Some((
                        true,
                        format!(
                            "Refetched {name} ({}). New sessions use this version.",
                            short_sha256(&resp.skill.sha256)
                        ),
                    )));
                    rows.restart();
                }
                Err(error) => {
                    feedback.set(Some((
                        false,
                        format!("Refetch failed for {name}. Previous cache is unchanged. {error}"),
                    )));
                    rows.restart();
                }
            }
            refetching_id.set(None);
        });
    });

    if let Some(id) = mochiba_webui_settings_core::record_page::selected_id(&route) {
        let row = rows
            .read_unchecked()
            .as_ref()
            .and_then(|v| v.as_ref().ok())
            .and_then(|v| v.iter().find(|r| r.id == id))
            .cloned();
        if id != "new" && row.is_none() {
            return rsx! {
                p { role: "status",
                    if let Some(Err(error)) = rows.read_unchecked().as_ref() {
                        "{error}"
                    } else if rows.read_unchecked().is_none() {
                        "Loading skill…"
                    } else {
                        "Skill unavailable."
                    }
                }
            };
        }
        if mochiba_webui_settings_core::record_page::is_editing(&route) {
            if !is_admin {
                return rsx! {
                    p { role: "alert", "Administrator access is required to manage skills." }
                };
            }
            return rsx! {
                div { key: "{id}",
                    h2 { if id == "new" { "New skill" } else { "Edit skill" } }
                    SkillForm {
                        client,
                        draft: row.as_ref().map_or_else(SkillDraft::default, SkillDraft::from_record),
                        ondone: move |()| {
                            rows.restart();
                            onnavigate.call(Route::Page("skills".to_owned()));
                        },
                        oncancel: move |()| onnavigate.call(Route::Page("skills".to_owned())),
                    }
                }
            };
        }
        if let Some(row) = row {
            return rsx! {
                SkillDetail {
                    key: "{row.id}",
                    client,
                    row,
                    is_admin,
                    onnavigate,
                    onchanged: move |()| rows.restart(),
                }
            };
        }
    }

    rsx! {
        div { class: "settings-heading",
            h2 { "Skills" }
            if is_admin {
                button {
                    r#type: "button",
                    class: "primary",
                    onclick: move |_| onnavigate.call(Route::Record {
                        page: "skills".to_owned(),
                        id: "new".to_owned(),
                    }),
                    "Add skill"
                }
            }
        }
        p { "Manage reusable skills and remote catalog assets, then enable them in a profile." }
        if let Some((is_ok, message)) = feedback() {
            p {
                role: if is_ok { "status" } else { "alert" },
                class: if is_ok { "settings-notice" } else { "settings-notice settings-error" },
                "{message}"
            }
        }
        match &*rows.read_unchecked() {
            None => rsx! { p { "Loading skills…" } },
            Some(Err(error)) => rsx! {
                mochiba_webui_settings_core::shared::Notice { message: error.to_string() }
                button { r#type: "button", onclick: move |_| rows.restart(), "Retry" }
            },
            Some(Ok(items)) => rsx! {
                if items.is_empty() {
                    p { class: "settings-empty", "No skills yet." }
                }
                ul { class: "settings-list",
                    for row in items {
                        CatalogRow {
                            key: "{row.id}",
                            row: row.clone(),
                            is_admin,
                            is_refetching: refetching_id.read().as_deref() == Some(row.id.as_str()),
                            onnavigate,
                            onrefetch,
                        }
                    }
                }
            },
        }
    }
}
