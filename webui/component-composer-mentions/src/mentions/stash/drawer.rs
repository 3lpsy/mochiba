//! Searchable keyboard-accessible Stash Manager drawer/popover.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use gatehouse_webui_api::{Document, SessionSummary};
use gatehouse_webui_model::DraftAttachment;
use gatehouse_wire::SessionId;
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_provider_workbench::persistence::now_ms;

use super::store::{
    MAX_STASH_ENTRIES, Stash, format_stash_age, merge_recalled_attachments, merge_recalled_text,
    recall_notice,
};

#[component]
#[allow(clippy::too_many_lines)]
pub fn StashDrawer(
    session: Option<SessionId>,
    sessions: Signal<Vec<Document<SessionSummary>>>,
    mut text: Signal<String>,
    mut drafts: Signal<BTreeMap<Option<SessionId>, String>>,
    mut attachments: Signal<Vec<DraftAttachment>>,
    mut on_reconcile: EventHandler<()>,
    mut on_notice: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let mut stash = use_context::<Signal<Stash>>();
    let mut query = use_signal(String::new);
    let mut confirm_clear = use_signal(|| false);

    let snapshot = stash.read();
    let total = snapshot.len();
    let now = now_ms();
    let matches: Vec<_> = snapshot.search(&query()).into_iter().cloned().collect();
    drop(snapshot);

    let session_titles: BTreeMap<SessionId, String> = sessions
        .read()
        .iter()
        .map(|row| {
            let label = if row.value.title.trim().is_empty() {
                "Untitled session".to_owned()
            } else {
                row.value.title.clone()
            };
            (row.value.id, label)
        })
        .collect();

    rsx! {
        div {
            class: "stash-drawer-backdrop",
            onclick: move |_| on_close.call(()),
            div {
                id: "stash-manager-drawer",
                class: "stash-drawer",
                role: "dialog",
                aria_modal: "true",
                aria_label: "Saved stashes",
                onclick: move |evt| evt.stop_propagation(),
                onkeydown: move |evt| {
                    if evt.key() == Key::Escape {
                        evt.prevent_default();
                        on_close.call(());
                    }
                },
                div { class: "stash-drawer-header",
                    div { class: "stash-drawer-title",
                        Icon { kind: Glyph::Archive, size: 15 }
                        h3 { "Stashes" }
                        span { class: "stash-count-badge", "{total} / {MAX_STASH_ENTRIES}" }
                    }
                    div { class: "stash-drawer-header-actions",
                        if total > 0 && !confirm_clear() {
                            button {
                                r#type: "button",
                                class: "stash-clear-btn",
                                onclick: move |_| confirm_clear.set(true),
                                "Clear all"
                            }
                        }
                        if confirm_clear() {
                            button {
                                r#type: "button",
                                class: "danger",
                                onclick: move |_| {
                                    stash.write().clear();
                                    confirm_clear.set(false);
                                },
                                "Confirm clear"
                            }
                            button {
                                r#type: "button",
                                onclick: move |_| confirm_clear.set(false),
                                "Cancel"
                            }
                        }
                        button {
                            r#type: "button",
                            class: "icon-control",
                            aria_label: "Close stashes",
                            title: "Close",
                            onclick: move |_| on_close.call(()),
                            Icon { kind: Glyph::Close, size: 15 }
                        }
                    }
                }
                label { class: "stash-search",
                    Icon { kind: Glyph::Search, size: 14 }
                    input {
                        r#type: "search",
                        placeholder: "Search stashes or attachment names",
                        aria_label: "Search stashes",
                        autofocus: true,
                        value: query,
                        oninput: move |evt| query.set(evt.value()),
                    }
                }
                if matches.is_empty() {
                    p { class: "empty-small stash-empty",
                        if total == 0 {
                            "No stashed drafts yet. Type /stash in the composer to save a draft."
                        } else {
                            "No stashes match \"{query}\"."
                        }
                    }
                } else {
                    ul { class: "stash-list",
                        for entry in matches {
                            {
                                let entry_id = entry.id;
                                let scope_label = match entry.session_id {
                                    sid if sid == session => "Current thread".to_owned(),
                                    None => "New session".to_owned(),
                                    Some(sid) => session_titles
                                        .get(&sid)
                                        .cloned()
                                        .unwrap_or_else(|| "Other session".to_owned()),
                                };
                                let age = format_stash_age(entry.created_at_ms, now);
                                let preview = if entry.text.trim().is_empty() {
                                    "(Attachments only)".to_owned()
                                } else {
                                    entry.text.clone()
                                };
                                let att_names: Vec<String> = entry
                                    .attachments
                                    .iter()
                                    .take(3)
                                    .map(|a| a.filename.clone())
                                    .collect();
                                let att_count = entry.attachments.len();
                                rsx! {
                                    li { key: "{entry_id}", class: "stash-item",
                                        div { class: "stash-item-meta",
                                            span { class: "stash-scope-badge", "{scope_label}" }
                                            span { class: "stash-age", "{age}" }
                                            if att_count > 0 {
                                                span { class: "stash-att-badge",
                                                    Icon { kind: Glyph::Attach, size: 12 }
                                                    "{att_count}"
                                                }
                                            }
                                        }
                                        p { class: "stash-preview", "{preview}" }
                                        if !att_names.is_empty() {
                                            div { class: "stash-att-names",
                                                for name in &att_names {
                                                    span { class: "stash-att-chip", title: "{name}", "{name}" }
                                                }
                                                if att_count > att_names.len() {
                                                    span { class: "stash-att-more", "+{att_count - att_names.len()} more" }
                                                }
                                            }
                                        }
                                        div { class: "stash-item-actions",
                                            button {
                                                r#type: "button",
                                                class: "primary",
                                                onclick: move |_| {
                                                    let Some(saved) = stash.write().take_by_id(entry_id) else {
                                                        return;
                                                    };
                                                    let next_text = merge_recalled_text(&text(), &saved.text);
                                                    text.set(next_text.clone());
                                                    drafts.write().insert(session, next_text);
                                                    let (restored, skipped) = merge_recalled_attachments(
                                                        &mut attachments.write(),
                                                        &saved.attachments,
                                                        session,
                                                    );
                                                    if restored > 0 && session.is_some() {
                                                        on_reconcile.call(());
                                                    }
                                                    let msg = recall_notice(restored, skipped);
                                                    if !msg.is_empty() {
                                                        on_notice.call(msg);
                                                    }
                                                    on_close.call(());
                                                },
                                                "Restore"
                                            }
                                            button {
                                                r#type: "button",
                                                onclick: move |_| {
                                                    stash.write().delete_by_id(entry_id);
                                                },
                                                "Delete"
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
