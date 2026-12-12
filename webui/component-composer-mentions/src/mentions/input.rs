use super::{
    caret,
    choices::{Commands, choices, directory},
    sources,
    stash::{
        Stash, merge_recalled_attachments, merge_recalled_text, ready_attachments_for_stash,
        recall_notice,
    },
};
use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, SessionSummary};
use gatehouse_webui_model::{AttachmentUploadState, DraftAttachment, Mention, MentionKind};
use gatehouse_wire::{ActorId, SessionId};
use mochiba_webui_component_attachments::reconcile_session_attachments;
use mochiba_webui_provider_workbench::persistence::now_ms;

#[component]
#[allow(clippy::too_many_lines)]
pub fn ComposerInput(
    client: Client,
    actor: ActorId,
    session: Option<SessionId>,
    text: Signal<String>,
    mut attachments: Signal<Vec<DraftAttachment>>,
    skills: Vec<String>,
    models: Signal<Vec<String>>,
    threads: Signal<Vec<Document<SessionSummary>>>,
    on_change: EventHandler<String>,
    on_send: EventHandler<()>,
    on_open_stashes: EventHandler<()>,
) -> Element {
    let mut cursor = use_signal(|| None::<usize>);
    let mut selected = use_signal(|| 0usize);
    let mut stash = use_context::<Signal<Stash>>();
    let mut notice = use_signal(String::new);
    let token = use_memo(move || cursor().and_then(|pos| Mention::at(&text(), pos)));
    let dir = use_memo(move || token().as_ref().and_then(directory).map(str::to_owned));
    let mut page = use_signal(|| None::<(String, String)>);
    let file_client = client.clone();
    let files = use_resource(move || {
        let dir = dir();
        let after = page()
            .filter(|(path, _)| Some(path) == dir.as_ref())
            .map(|(_, key)| key);
        let client = file_client.clone();
        async move {
            match (session, dir) {
                (Some(id), Some(path)) => {
                    sources::list_files(&client, actor, id, path, after).await
                }
                _ => Ok((Vec::new(), None)),
            }
        }
    });
    let pr = use_memo(move || token().is_some_and(|m| m.kind == MentionKind::PullRequest));
    let lookup_client = client.clone();
    let numeric = use_memo(move || {
        token()
            .and_then(|m| {
                (m.kind == MentionKind::PullRequest)
                    .then(|| m.query.parse::<u64>().ok())
                    .flatten()
            })
            .filter(|n| *n > 0)
    });
    let exact = use_resource(move || {
        let n = numeric();
        let client = lookup_client.clone();
        async move {
            match (session, n) {
                (Some(id), Some(n)) => client
                    .forge_pull(id, n)
                    .await
                    .ok()
                    .filter(|r| r.number == n),
                _ => None,
            }
        }
    });
    let recall_client = client.clone();
    let repo = use_resource(move || {
        let active = pr();
        let client = client.clone();
        async move {
            if active && let Some(session) = session {
                client
                    .forge_pulls(session, 1)
                    .await
                    .map(|list| list.items)
                    .unwrap_or_default()
            } else {
                Vec::new()
            }
        }
    });
    let files_ready = *files.state().read() == UseResourceState::Ready;
    let page_data = files.read();
    let result = files_ready.then_some(page_data.as_ref()).flatten();
    let entries = result.and_then(|r| r.as_ref().ok());
    let items = token().map_or_else(Vec::new, |m| {
        let mut pulls = repo.read().as_ref().cloned().unwrap_or_default();
        if let Some(pr) = exact.read().as_ref().and_then(Option::as_ref)
            && Some(pr.number) == numeric()
            && !pulls.iter().any(|row| row.number == pr.number)
        {
            pulls.insert(0, pr.clone());
        }
        choices(
            &m,
            entries.map_or(&[][..], |v| &v.0[..]),
            &skills,
            &models.read(),
            &threads.read(),
            Commands {
                has_stash: stash.read().is_session_stashed(session),
                has_session: session.is_some(),
            },
            &pulls,
        )
    });
    let count = items.len();
    let active = selected().min(count.saturating_sub(1));
    let selection = use_callback(move |index: usize| {
        selected.set(index);
        if let Some(option) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|doc| doc.get_element_by_id(&format!("mention-{index}")))
        {
            let options = web_sys::ScrollIntoViewOptions::new();
            options.set_block(web_sys::ScrollLogicalPosition::Nearest);
            option.scroll_into_view_with_scroll_into_view_options(&options);
        }
    });
    let list = items.clone();
    let pick = move |idx: usize| {
        let Some(choice) = list.get(idx) else {
            return;
        };
        let Some(mention) = token() else {
            return;
        };
        let original = text();
        let (next, position) = if mention.kind == MentionKind::Command {
            let remaining = mention.replace(&original, "").0.trim().to_owned();
            match choice.insert.as_str() {
                "goal" => {
                    if let Err(reason) = super::open_goal(&remaining) {
                        notice.set(reason.into());
                        return;
                    }
                    (String::new(), 0)
                }
                "stash" => {
                    let ready = ready_attachments_for_stash(&attachments.read());
                    if let Err(err) = stash
                        .write()
                        .save_entry(session, remaining, ready, now_ms())
                    {
                        notice.set(err.into());
                        return;
                    }
                    // Keep server-side uploaded attachments intact while clearing them from the composer.
                    attachments
                        .write()
                        .retain(|item| !matches!(item.state, AttachmentUploadState::Ready { .. }));
                    notice.set("Draft stashed. Use /recall or /stashes to restore it.".into());
                    (String::new(), 0)
                }
                "stashes" => {
                    on_open_stashes.call(());
                    let pos = remaining.len();
                    (remaining, pos)
                }
                "recall" => {
                    let Some(saved) = stash.write().recall(session) else {
                        return;
                    };
                    let next = merge_recalled_text(&remaining, &saved.text);
                    let (restored, skipped) = merge_recalled_attachments(
                        &mut attachments.write(),
                        &saved.attachments,
                        session,
                    );
                    if restored > 0
                        && let Some(sid) = session
                    {
                        let api = recall_client.clone();
                        spawn(async move {
                            reconcile_session_attachments(&api, sid, attachments).await;
                        });
                    }
                    let msg = recall_notice(restored, skipped);
                    if !msg.is_empty() {
                        notice.set(msg);
                    }
                    let position = next.len();
                    (next, position)
                }
                _ => return,
            }
        } else {
            let mut insert = choice.insert.clone();
            if !choice.is_directory && !mention.has_following_separator(&original) {
                insert.push(' ');
            }
            mention.replace(&original, &insert)
        };
        on_change.call(next.clone());
        caret::place(&next, position);
        cursor.set(choice.is_directory.then_some(position));
        selected.set(0);
    };
    let mut key_pick = pick.clone();
    let show = token().is_some_and(|t| {
        !matches!(t.kind, MentionKind::Command | MentionKind::PullRequest)
            || count > 0
            || t.query.is_empty() && t.kind == MentionKind::Command
    });
    let file_search = dir().is_some() && session.is_some();
    let more = entries.and_then(|v| v.1.clone());
    let style = if show {
        caret::menu_style()
    } else {
        String::new()
    };
    rsx! {
        textarea {
            id: "composer-message",
            aria_label: "Message the agent",
            aria_autocomplete: "list",
            aria_describedby: "composer-input-help",
            aria_keyshortcuts: "Control+Enter Meta+Enter",
            aria_controls: show.then_some("composer-mentions"),
            aria_activedescendant: (show && count > 0).then(|| format!("mention-{active}")),
            placeholder: if session.is_some() {"Use @ for files or / for commands"} else {"Start a session… / for commands"},
            value: text,
            rows: 2,
            oninput: move |event| {
                let value = event.value();
                cursor.set(caret::position(&value));
                selected.set(0);
                on_change.call(value);
                notice.set(String::new());
            },
            onclick: move |_| {
                cursor.set(caret::position(&text()));
            },
            onblur: move |_| cursor.set(None),
            onkeydown: move |event| {
                if event.key() == Key::Enter
                    && (event.modifiers().ctrl() || event.modifiers().meta())
                {
                    event.prevent_default();
                    cursor.set(None);
                    on_send.call(());
                    return;
                }
                if show {
                    match event.key() {
                        Key::Escape => {
                            event.prevent_default();
                            cursor.set(None);
                            return;
                        }
                        Key::ArrowDown if count > 0 => {
                            event.prevent_default();
                            selection.call((active + 1) % count);
                            return;
                        }
                        Key::ArrowUp if count > 0 => {
                            event.prevent_default();
                            selection.call((active + count - 1) % count);
                            return;
                        }
                        Key::Enter | Key::Tab if count > 0 && !event.modifiers().shift() => {
                            event.prevent_default();
                            key_pick(active);
                            return;
                        }
                        _ => {}
                    }
                }
                if matches!(
                    event.key(),
                    Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End
                ) {
                    cursor.set(None);
                }
            },
        }
        span {id:"composer-input-help",class:"visually-hidden",
            if session.is_some() {"Type @ to find workspace files, models or threads, $ for skills, # for pull requests and / for commands. "}
            else {"Type @ for models or threads, $ for skills and / for draft commands. "}
            "Use the arrow keys to browse suggestions and Enter or Tab to select one. Escape closes suggestions. Control or Command with Enter sends the message."
        }
        if show {
            div {
                id: "composer-mentions",
                class: "composer-mentions",
                style,
                role: "listbox",
                aria_label: "Composer suggestions",
                onpointerdown: move |evt| evt.prevent_default(),
                for (i, item) in items.into_iter().enumerate() {
                    button {
                        key: "{item.kind}-{item.insert}",
                        id: "mention-{i}",
                        r#type: "button",
                        role: "option",
                        aria_selected: i == active,
                        tabindex: -1,
                        onclick: {
                            let mut pick = pick.clone();
                            move |_| pick(i)
                        },
                        span { "{item.label}" }
                        small { "{item.kind}" }
                    }
                }
                if file_search && !files_ready {
                    p { role: "status", "Loading files…" }
                } else if file_search && result.is_some_and(Result::is_err) {
                    p { role: "status", "Workspace files are unavailable." }
                } else if count == 0 {
                    p { role: "status", "No matching suggestions" }
                }
                if let (Some(path), Some(next)) = (dir(), more) {
                    button {
                        r#type: "button",
                        onclick: move |_| {
                            page.set(Some((path.clone(), next.clone())));
                            selected.set(0);
                        },
                        "More files"
                    }
                }
            }
        }
        if !notice.read().is_empty() {
            p { class: "control-status", role: "status", "{notice}" }
        }
    }
}
