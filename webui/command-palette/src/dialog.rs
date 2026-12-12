//! Spotlight-style command palette dialog uniting commands, threads, and full-text message search.

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Document, SessionSummary};
use gatehouse_wire::{SessionId, ThreadSearchPage};
use wasm_bindgen::JsCast;

use crate::registry::{Action, CommandId, CommandRegistry};
use crate::shortcuts::Keybindings;

#[component]
pub(super) fn PaletteDialog(
    client: Client,
    sessions: ReadSignal<Vec<Document<SessionSummary>>>,
    keys: Keybindings,
    onclose: EventHandler<()>,
    onaction: EventHandler<Action>,
) -> Element {
    let mut query = use_signal(String::new);
    let mut cursor = use_signal(|| None::<String>);
    let mut selected = use_signal(|| 0usize);
    let results = use_resource(move || {
        let client = client.clone();
        let q = query().trim().to_owned();
        let after = cursor();
        async move {
            if q.chars().count() < 2 {
                return Ok(None);
            }
            gloo_timers::future::TimeoutFuture::new(200).await;
            client
                .search_threads(&q, after.as_deref())
                .await
                .map(|r| Some((q, r)))
        }
    });

    let filter = query().trim().to_lowercase();
    let mut items: Vec<(String, String, Option<String>, Action)> = CommandRegistry::search(&filter)
        .into_iter()
        .filter(|spec| spec.id != CommandId::OpenPalette)
        .map(|spec| {
            let shortcut = keys.chord(spec.id).map(crate::KeyChord::label);
            (
                spec.label.to_owned(),
                spec.category.label().to_owned(),
                shortcut,
                Action::Command(spec.id),
            )
        })
        .collect();
    items.extend(
        [
            ("Git connections", Action::SettingsPage("git-connections")),
            ("Clone repository", Action::SettingsPage("git-connections")),
            ("Notifications", Action::Notifications),
            ("Workflows", Action::SettingsPage("workflows")),
        ]
        .into_iter()
        .filter(|(label, _)| label.to_lowercase().contains(&filter))
        .map(|(label, action)| (label.to_owned(), "Navigation".to_owned(), None, action)),
    );
    let title = |id: SessionId| {
        sessions
            .read()
            .iter()
            .find(|s| s.value.id == id)
            .map_or_else(|| "Conversation".into(), |r| thread_title(&r.value))
    };

    items.extend(
        sessions
            .read()
            .iter()
            .rev()
            .filter_map(|r| {
                let t = thread_title(&r.value);
                (t.to_lowercase().contains(&filter)
                    || r.value.project.to_lowercase().contains(&filter))
                .then(|| {
                    (
                        t,
                        r.value.project.clone(),
                        None,
                        Action::Session(r.value.id),
                    )
                })
            })
            .take(16),
    );

    let response = results.read();
    let page = response
        .as_ref()
        .and_then(|r| r.as_ref().ok())
        .and_then(Option::as_ref)
        .filter(|(q, _)| q == query().trim())
        .map(|(_, page)| page);
    if let Some(ThreadSearchPage { hits, .. }) = page {
        items.extend(hits.iter().map(|hit| {
            (
                hit.snippet.clone(),
                title(hit.session_id),
                None,
                Action::Session(hit.session_id),
            )
        }));
    }

    let size = items.len();
    let active = selected().min(size.saturating_sub(1));
    let selection = use_callback(move |index: usize| {
        selected.set(index);
        if let Some(option) = web_sys::window()
            .and_then(|window| window.document())
            .and_then(|doc| doc.get_element_by_id(&format!("command-match-{index}")))
        {
            let options = web_sys::ScrollIntoViewOptions::new();
            options.set_block(web_sys::ScrollLogicalPosition::Nearest);
            option.scroll_into_view_with_scroll_into_view_options(&options);
        }
    });
    let actions: Vec<_> = items.iter().map(|(_, _, _, a)| *a).collect();
    let next = page.and_then(|p| p.next.clone());
    let failed = response.as_ref().is_some_and(Result::is_err);

    rsx! {
        dialog {
            id: "command-palette",
            class: "command-palette",
            aria_label: "Command palette",
            oncancel: move |_| onclose.call(()),
            onmounted: move |_| {
                if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                    if let Some(dialog) = doc
                        .get_element_by_id("command-palette")
                        .and_then(|e| e.dyn_into::<web_sys::HtmlDialogElement>().ok())
                    {
                        let _ = dialog.show_modal();
                    }
                    if let Some(input) = doc
                        .get_element_by_id("command-query")
                        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
                    {
                        let _ = input.focus();
                    }
                }
            },
            header {
                h2 { "Search and commands" }
                button { r#type: "button", aria_label: "Close command palette", onclick: move |_| onclose.call(()), "Close" }
            }
            input {
                id: "command-query",
                role: "combobox",
                aria_controls: "command-matches",
                aria_expanded: true,
                aria_autocomplete: "list",
                aria_activedescendant: (size > 0).then(|| format!("command-match-{active}")),
                aria_label: "Search commands, threads and messages",
                placeholder: "Search commands, threads and messages",
                maxlength: 128,
                value: query(),
                oninput: move |e| {
                    query.set(e.value());
                    cursor.set(None);
                    selected.set(0);
                },
                onkeydown: move |e| match e.key() {
                    Key::ArrowDown if size > 0 => {
                        e.prevent_default();
                        selection.call((active + 1) % size);
                    }
                    Key::ArrowUp if size > 0 => {
                        e.prevent_default();
                        selection.call((active + size - 1) % size);
                    }
                    Key::Enter => {
                        if let Some(a) = actions.get(active) {
                            e.prevent_default();
                            onaction.call(*a);
                        }
                    }
                    _ => {}
                },
            }
            div { id: "command-matches", class: "palette-matches", role: "listbox", aria_label: "Matches",
                for (i, (label, detail, shortcut, action)) in items.into_iter().enumerate() {
                    button {
                        id: "command-match-{i}",
                        role: "option",
                        aria_selected: i == active,
                        tabindex: -1,
                        class: if i == active { "chosen" } else { "" },
                        onclick: move |_| onaction.call(action),
                        span { "{label}" }
                        div { class: "palette-match-meta",
                            if !detail.is_empty() { small { "{detail}" } }
                            if let Some(chord) = shortcut { kbd { class: "palette-kbd", "{chord}" } }
                        }
                    }
                }
            }
            if size == 0 && !failed {
                p { role: "status", if query().trim().chars().count() >= 2 && page.is_none() { "Searching…" } else { "No matches" } }
            }
            if failed {
                p { role: "alert", "Message search unavailable. Edit the search to retry." }
            }
            if let Some(next) = next {
                button { onclick: move |_| { cursor.set(Some(next.clone())); selected.set(0); }, "More messages" }
            }
            footer { class: "palette-footer",
                button {
                    r#type: "button",
                    class: "palette-keybindings-link",
                    onclick: move |_| onaction.call(Action::Command(CommandId::OpenKeybindings)),
                    "Customize keybindings…"
                }
            }
        }
    }
}

fn thread_title(session: &SessionSummary) -> String {
    if session.title.is_empty() {
        session.workspace_label.clone().unwrap_or_else(|| {
            session
                .workspace
                .rsplit('/')
                .find(|s| !s.is_empty())
                .unwrap_or("Session")
                .into()
        })
    } else {
        session.title.clone()
    }
}
