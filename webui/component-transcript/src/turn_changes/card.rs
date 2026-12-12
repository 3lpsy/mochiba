use dioxus::prelude::*;
use gatehouse_wire::SessionId;
use mochiba_webui_component_icons::{Glyph, Icon};

use super::summary::TurnDiffState;

struct ChipItem {
    full_path: String,
    base: String,
    stat: Option<(u32, u32, bool)>,
}

#[component]
pub(crate) fn TurnChangesCard(
    session: SessionId,
    sequence: u64,
    has_workspace_changeset: bool,
    state: Option<TurnDiffState>,
    is_forbidden: bool,
    is_auto_queued: bool,
    onrequestload: EventHandler<u64>,
) -> Element {
    let mut workspaces = use_context::<Signal<mochiba_webui_provider_workbench::Workspaces>>();

    if is_forbidden || !has_workspace_changeset || matches!(state, Some(TurnDiffState::Empty)) {
        return rsx! {};
    }

    match state {
        None if is_auto_queued => rsx! {},
        None => rsx! {
            div { class: "turn-changes-card is-deferred",
                button {
                    r#type: "button",
                    class: "turn-changes-load",
                    onclick: move |_| onrequestload.call(sequence),
                    Icon { kind: Glyph::Branch }
                    "Load changed files"
                }
            }
        },
        Some(TurnDiffState::Unavailable) => rsx! {
            div { class: "turn-changes-card is-deferred",
                button {
                    r#type: "button",
                    class: "turn-changes-load",
                    onclick: move |_| onrequestload.call(sequence),
                    Icon { kind: Glyph::Refresh }
                    "Changed files unavailable · Retry"
                }
            }
        },
        Some(TurnDiffState::Loaded(summary)) => {
            let file_count = summary.paths.len();
            let count_label = if file_count == 1 {
                "1 file".to_owned()
            } else {
                format!("{file_count} files")
            };
            let (top_paths, overflow) = summary.top_paths();
            let top_items: Vec<ChipItem> = top_paths
                .into_iter()
                .map(|path| {
                    let base = path.rsplit('/').next().unwrap_or(path).to_owned();
                    let stat = summary
                        .stat_for(path)
                        .map(|s| (s.added, s.removed, s.is_binary));
                    ChipItem {
                        full_path: path.to_owned(),
                        base,
                        stat,
                    }
                })
                .collect();
            let first_path = summary.paths.first().cloned();
            let has_stats = !summary.stats.is_empty();

            rsx! {
                div { class: "turn-changes-card", role: "region", aria_label: "Changed files in turn {sequence}",
                    div { class: "turn-changes-meta",
                        span { class: "turn-changes-count",
                            Icon { kind: Glyph::Branch }
                            "{count_label}"
                        }
                        if has_stats {
                            span { class: "turn-changes-totals",
                                span { class: "added-count", "+{summary.total_added}" }
                                span { class: "removed-count", "−{summary.total_removed}" }
                            }
                        }
                        if summary.is_stats_partial {
                            span {
                                class: "turn-changes-partial",
                                title: "Line counts were capped for large changesets. Open diff for full file details.",
                                "partial"
                            }
                        }
                    }
                    div { class: "turn-changes-chips",
                        for ChipItem { full_path, base, stat } in top_items {
                            button {
                                key: "{full_path}",
                                r#type: "button",
                                class: "turn-change-chip",
                                title: "{full_path}",
                                onclick: move |_| {
                                    workspaces
                                        .write()
                                        .0
                                        .entry(session)
                                        .or_default()
                                        .request_open_diff(Some(sequence), Some(full_path.clone()));
                                },
                                span { class: "turn-change-chip-name", "{base}" }
                                if let Some((added, removed, is_binary)) = stat {
                                    if is_binary {
                                        span { class: "turn-change-chip-stat muted", "bin" }
                                    } else {
                                        span { class: "turn-change-chip-stat",
                                            span { class: "added-count", "+{added}" }
                                            span { class: "removed-count", "−{removed}" }
                                        }
                                    }
                                }
                            }
                        }
                        if overflow > 0 {
                            button {
                                r#type: "button",
                                class: "turn-change-chip is-more",
                                onclick: {
                                    let first = first_path.clone();
                                    move |_| {
                                        workspaces
                                            .write()
                                            .0
                                            .entry(session)
                                            .or_default()
                                            .request_open_diff(Some(sequence), first.clone());
                                    }
                                },
                                "+{overflow} more"
                            }
                        }
                    }
                    button {
                        r#type: "button",
                        class: "turn-changes-open",
                        onclick: move |_| {
                            workspaces
                                .write()
                                .0
                                .entry(session)
                                .or_default()
                                .request_open_diff(Some(sequence), first_path.clone());
                        },
                        "Open diff"
                    }
                }
            }
        }
        Some(TurnDiffState::Empty) => rsx! {},
    }
}
