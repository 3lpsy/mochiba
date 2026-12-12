//! First-class turn-scoped diff view launched directly from per-turn diff cards.

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, GitFileStat, GitResult, SessionId};
use mochiba_webui_component_icons::{Glyph, Icon};
use mochiba_webui_provider_workbench::Document;

use crate::{file, patch};

#[component]
pub(crate) fn TurnDiffView(
    client: Client,
    actor: ActorId,
    session: SessionId,
    sequence: u64,
    initial_path: Option<String>,
    onback: EventHandler<()>,
    onopen: EventHandler<Document>,
    oncontext: EventHandler<String>,
) -> Element {
    let mut workspaces = use_context::<Signal<mochiba_webui_provider_workbench::Workspaces>>();
    let mut selected_path = use_signal(move || initial_path.unwrap_or_default());
    let mut open_error = use_signal(String::new);
    let mut is_opening = use_signal(|| false);

    let list_client = client.clone();
    let files_resource = use_resource(move || {
        let api = list_client.clone();
        async move {
            match api.checkpoint_changes(session, sequence, None).await {
                Ok(GitResult::Files {
                    paths,
                    is_truncated,
                    stats,
                }) => Ok((paths, is_truncated, stats)),
                Ok(_) => Err("Unexpected checkpoint files response.".to_owned()),
                Err(err) => Err(err.to_string()),
            }
        }
    });

    let files_snapshot = files_resource.read();
    let active_path = {
        let chosen = selected_path();
        files_snapshot
            .as_ref()
            .and_then(|res| res.as_ref().ok())
            .and_then(|(paths, _, _)| {
                if !chosen.is_empty() && paths.iter().any(|p| p == &chosen) {
                    Some(chosen)
                } else {
                    paths.first().cloned()
                }
            })
    };

    let patch_client = client.clone();
    let patch_resource = use_resource(move || {
        let api = patch_client.clone();
        let chosen = selected_path();
        let path = files_resource
            .read()
            .as_ref()
            .and_then(|res| res.as_ref().ok())
            .and_then(|(paths, _, _)| {
                if !chosen.is_empty() && paths.iter().any(|p| p == &chosen) {
                    Some(chosen)
                } else {
                    paths.first().cloned()
                }
            });
        async move {
            let Some(path) = path else {
                return Ok((String::new(), false));
            };
            match api.checkpoint_changes(session, sequence, Some(&path)).await {
                Ok(GitResult::Patch {
                    patch,
                    is_truncated,
                }) => Ok((patch, is_truncated)),
                Ok(_) => Err("Unexpected checkpoint patch response.".to_owned()),
                Err(err) => Err(err.to_string()),
            }
        }
    });

    let scope_label = format!("Turn checkpoint #{sequence}");

    rsx! {
        section { class: "turn-scope", aria_label: "Turn checkpoint diff",
            div { class: "review-toolbar turn-scope-toolbar",
                span { class: "turn-scope-badge",
                    Icon { kind: Glyph::Branch }
                    "Turn checkpoint #{sequence}"
                }
                div { class: "review-toolbar-end",
                    button {
                        r#type: "button",
                        class: "turn-scope-back",
                        onclick: move |_| onback.call(()),
                        "Back to working tree"
                    }
                }
            }
            match files_snapshot.as_ref() {
                None => rsx! { p { role: "status", "Loading turn changes…" } },
                Some(Err(err)) => rsx! { p { role: "alert", class: "error", "{err}" } },
                Some(Ok((paths, is_truncated, stats))) if paths.is_empty() => rsx! {
                    p { "No file changes recorded for turn checkpoint #{sequence}." }
                },
                Some(Ok((paths, is_truncated, stats))) => rsx! {
                    div { class: "turn-scope-files", role: "listbox", aria_label: "Turn changed files",
                        for path in paths {
                            {
                                let is_active = active_path.as_deref() == Some(path.as_str());
                                let stat = stat_for(stats, path);
                                let next_path = path.clone();
                                rsx! {
                                    button {
                                        key: "{path}",
                                        r#type: "button",
                                        class: if is_active { "turn-scope-file is-active" } else { "turn-scope-file" },
                                        aria_selected: is_active,
                                        title: "{path}",
                                        onclick: move |_| {
                                            open_error.set(String::new());
                                            selected_path.set(next_path.clone());
                                        },
                                        span { class: "change-path", "{path}" }
                                        if let Some(s) = stat {
                                            if s.is_binary {
                                                span { class: "patch-counts muted", "bin" }
                                            } else {
                                                span { class: "patch-counts",
                                                    span { class: "added-count", "+{s.added}" }
                                                    span { class: "removed-count", "−{s.removed}" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if *is_truncated {
                        p { role: "status", class: "turn-scope-notice", "Showing a limited set of changed files for this turn." }
                    }
                },
            }
            if let Some(path) = active_path {
                div { class: "file-change",
                    match patch_resource.read().as_ref() {
                        None => rsx! { p { role: "status", "Loading patch…" } },
                        Some(Err(err)) => rsx! { p { role: "alert", class: "error", "{err}" } },
                        Some(Ok((diff, is_truncated))) if !diff.is_empty() => rsx! {
                            patch::PatchReview {
                                key: "turn-{sequence}-{path}",
                                path: path.clone(),
                                scope: scope_label.clone(),
                                patch: diff.clone(),
                                oncontext,
                                onopenline: {
                                    let jump_path = path.clone();
                                    Some(EventHandler::new(move |line| {
                                        workspaces
                                            .write()
                                            .0
                                            .entry(session)
                                            .or_default()
                                            .request_open_file(jump_path.clone(), Some(line));
                                    }))
                                },
                            }
                            if *is_truncated {
                                p { role: "status", "Diff limited to 64 KiB." }
                            }
                        },
                        Some(Ok(_)) => rsx! {
                            patch::FileHeading { path: path.clone(), scope: scope_label.clone(), children: rsx! {} }
                            p { "No text diff is available for this file." }
                        },
                    }
                    div { class: "file-actions",
                        span { class: "file-status", "{scope_label}" }
                        button {
                            r#type: "button",
                            disabled: is_opening(),
                            onclick: {
                                let open_client = client.clone();
                                let open_path = path.clone();
                                move |_| {
                                    if is_opening() {
                                        return;
                                    }
                                    is_opening.set(true);
                                    open_error.set(String::new());
                                    let api = open_client.clone();
                                    let target = open_path.clone();
                                    spawn(async move {
                                        match file::open_file(&api, actor, session, target).await {
                                            Ok(document) => onopen.call(document),
                                            Err(err) => open_error.set(err),
                                        }
                                        is_opening.set(false);
                                    });
                                }
                            },
                            if is_opening() { "Opening…" } else { "Open file" }
                        }
                    }
                    if !open_error().is_empty() {
                        p { class: "error", role: "alert", "{open_error}" }
                    }
                }
            }
        }
    }
}

fn stat_for<'a>(stats: &'a [GitFileStat], path: &str) -> Option<&'a GitFileStat> {
    stats.iter().find(|s| s.path == path)
}
